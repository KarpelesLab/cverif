//! Generic specializations are derived from source calls. Symbol matching
//! must independently agree with all type and const arguments.
use cverif::image::Image;
use cverif::verify::{Status, verify};
use std::{fs, path::Path, process::Command};

fn check(src: &str, code: &[u8]) -> Status {
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &image, &Default::default()).funcs.remove(0).status
}

#[test]
fn generic_callees_use_declaring_scope_and_concrete_types() {
    let src = r#"
        mod ops {
            const BASE:u32=3;
            pub fn increment<const N:u32>(x:u32)->u32 { x.wrapping_add(N + BASE) }
            pub fn sum<T>(x:T,y:T)->T where T: core::ops::Add<Output=T> { x + y }
        }
        use crate::ops::{increment as add, sum};
        const BASE:u32=4;
        #[no_mangle] pub extern "C" fn f(x:u32)->u32 {
            let a=add::<1>(x);
            let b=add::<{BASE+1}>(a);
            sum::<u32>(b, 1)
        }
    "#;
    // x + (1 + 3) + ((4+1) + 3) + 1
    assert_eq!(check(src, &[13, 0x30, 0x70, 0x47]), Status::Proved);
    assert!(matches!(check(src, &[15, 0x30, 0x70, 0x47]), Status::Mismatch(_)));
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    for name in [
        "app::ops::sum::<u32>",
        "app::ops::increment::<1u32>",
        "app::ops::increment::<5u32>",
    ] {
        assert!(p.funcs.iter().any(|f| &*f.name == name), "{name}");
    }
}

#[test]
fn typed_instances_are_distinct_and_reused() {
    let src = r#"
        fn combine<T: core::ops::BitXor<Output=T>>(a:T,b:T)->T { a ^ b }
        #[no_mangle] pub extern "C" fn f(x:u32,y:u32)->u32 {
            let a=combine(x,y);
            combine::<u32>(a,x)
        }
        #[no_mangle] pub extern "C" fn g(x:usize,y:usize)->usize { combine(x,y) }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    for name in ["app::combine::<u32>", "app::combine::<usize>"] {
        assert_eq!(p.funcs.iter().filter(|f| &*f.name == name).count(), 1);
    }
    let code = [0x48, 0x40, 0x70, 0x47];
    for (ty, other) in [('m', "usize"), ('j', "u32")] {
        let symbol = format!("00001000 T _RINvC3app7combine{ty}EB2_\n");
        let img = Image::from_raw(&code, 0x1000, &symbol).unwrap();
        let result = verify(&p, &img, &Default::default());
        assert_eq!(result.funcs.len(), 1, "{symbol}");
        assert!(!result.funcs[0].name.contains(other));
        assert_eq!(result.funcs[0].status, Status::Proved);
    }
}

#[test]
fn word_aliases_keep_their_rust_identity() {
    let src = r#"
        mod words {
            pub type Offset=Index;
            pub type Index=usize;
            pub type Word=u32;
        }
        use crate::words::Offset as Count;
        fn id<T>(x:T)->T{x}
        #[no_mangle] pub fn f(x: Count)->Count{id(x)}
        #[no_mangle] pub fn g(x:crate::words::Word)->u32{id(x)}
        #[no_mangle] pub fn h(x:usize)->usize{id::<crate::words::Index>(x)}
        #[no_mangle] pub fn i(x:u32)->u32{id::<words::Word>(x)}
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    for name in ["app::id::<usize>", "app::id::<u32>"] {
        assert_eq!(p.funcs.iter().filter(|f| &*f.name == name).count(), 1, "{name}");
    }
    assert_eq!(p.funcs.len(), 6);
    assert!(p.funcs.iter().all(|f| f.unsupported.is_none()));
}

#[test]
fn as_ref_forwarding_preserves_slice_and_element_spelling() {
    let source = r#"
        fn size<T>(x:&[T])->usize { x.len() }
        fn view<T:AsRef<[usize]>>(x:T)->usize { size(x.as_ref()) }
        fn words<T:AsRef<[u32]>>(x:T)->usize {
            let bytes=x.as_ref();
            let alias=bytes;
            size(alias)
        }
        #[no_mangle] pub fn f(x:&mut [usize])->usize { view(x) }
        #[no_mangle] pub fn g(x:&[u32;4])->usize { words(x) }
    "#;
    let p = cverif::rust::parse_text("app.rs", source).unwrap();
    for f in &p.funcs {
        assert!(f.unsupported.is_none(), "{}: {:?}", f.name, f.unsupported);
    }
    for name in ["app::size::<usize>", "app::size::<u32>"] {
        assert_eq!(p.funcs.iter().filter(|f| &*f.name == name).count(), 1, "{name}");
    }
    // mov r0, r1 for a slice, movs r0, #4 for the fixed array.
    let image = Image::from_raw(
        &[8, 0x46, 0x70, 0x47, 4, 0x20, 0x70, 0x47],
        0x1000,
        "00001000 T f\n00001004 T g\n",
    )
    .unwrap();
    let verify_both = |source: &str| {
        let p = cverif::rust::parse_text("app.rs", source).unwrap();
        let report = verify(&p, &image, &Default::default());
        assert_eq!(report.funcs.len(), 2);
        report.funcs
    };
    for f in verify_both(source) {
        assert_eq!(f.status, Status::Proved, "{f:?}");
    }
    for f in verify_both(&source.replace("x.len()", "x.len() ^ 1")) {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
    // The word width alone cannot satisfy either mismatched bound.
    let wrong = source
        .replace("AsRef<[usize]>", "AsRef<[i32]>")
        .replace("AsRef<[u32]>", "AsRef<[usize]>");
    for f in verify_both(&wrong) {
        assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
    }
}

#[test]
fn borrowed_ranges_preserve_mutability_in_generic_calls() {
    let source = r#"
        fn encode<T:AsRef<[u8]>>(x:T,o:&mut [u8])->usize { x.as_ref().len() }
        #[no_mangle] pub fn f(x:&[u8;2],o:&mut [u8;4])->usize {
            encode(&x[..],o)
        }
        #[no_mangle] pub fn g(x:&mut [u8;4],o:&mut [u8;4])->usize {
            let part=&mut x[1..];
            encode(part,o)
        }
    "#;
    let p = cverif::rust::parse_text("app.rs", source).unwrap();
    for f in &p.funcs {
        assert!(f.unsupported.is_none(), "{}: {:?}", f.name, f.unsupported);
    }
    for name in ["app::encode::<&[u8]>", "app::encode::<&mut [u8]>"] {
        assert_eq!(p.funcs.iter().filter(|f| &*f.name == name).count(), 1, "{name}");
    }
    let image = Image::from_raw(
        &[2, 0x20, 0x70, 0x47, 3, 0x20, 0x70, 0x47],
        0x1000,
        "00001000 T f\n00001004 T g\n",
    )
    .unwrap();
    let report = verify(&p, &image, &Default::default());
    assert_eq!(report.funcs.len(), 2);
    for f in report.funcs {
        assert_eq!(f.status, Status::Proved, "{f:?}");
    }
    let wrong =
        cverif::rust::parse_text("app.rs", &source.replace("x.as_ref().len()", "x.as_ref().len() ^ 1")).unwrap();
    for f in verify(&wrong, &image, &Default::default()).funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn nested_instances_propagate_the_type_and_const_arguments() {
    let src = r#"
        fn sum<T:core::ops::Add<Output=T>>(x:T,y:T)->T{x+y}
        fn twice<T:Copy+core::ops::Add<Output=T>>(x:T)->T{sum::<T>(x,x)}
        fn triple<T:Copy+core::ops::Add<Output=T>>(x:T)->T{sum(x,twice(x))}
        fn add<const K:u32>(x:usize)->usize{x + K as usize}
        fn outer<const N:u32>(x:usize)->usize{add::<N>(triple(x))}
        #[no_mangle] pub extern "C" fn f(x:usize)->usize{outer::<4>(x)}
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    for name in [
        "app::outer::<4u32>",
        "app::add::<4u32>",
        "app::twice::<usize>",
        "app::triple::<usize>",
        "app::sum::<usize>",
    ] {
        assert_eq!(
            p.funcs
                .iter()
                .filter(|f| &*f.name == name && f.unsupported.is_none())
                .count(),
            1,
            "{name}"
        );
    }
    assert!(!p.funcs.iter().any(|f| f.name.contains('|')));
    // lsls r1,r0,#1; adds r0,r1,r0; adds r0,#4; bx lr
    assert_eq!(check(src, &[0x41, 0, 0x08, 0x18, 4, 0x30, 0x70, 0x47]), Status::Proved);
}

#[test]
fn generic_parameters_follow_the_nested_type_in_the_callers_module() {
    let src = r#"
        mod model { #[repr(C)] pub struct Block<T,const N:usize>(pub [T;N]); }
        mod ops {
            use crate::model::Block as Data;
            pub fn block<T:Copy,const N:usize,U>(b:&Data<T,N>, x:U)->U { x }
            pub fn pair<A,B,C>(p:(A,B),x:C)->C { x }
            pub fn choice<A,B>(p:Result<A,B>)->Result<A,B> { p }
            pub fn opt<A>(v:Option<A>)->Option<A> { v }
            pub fn read<T:Copy>(p:*const T)->T { unsafe { *p } }
        }
        use model::Block;
        type Index=usize;
        #[no_mangle] pub fn f(b:&Block<Index,3>, x:u32)->u32 { ops::block(b,x) }
        #[no_mangle] pub fn g(p:(Index,u32),x:isize)->isize { ops::pair(p,x) }
        #[no_mangle] pub fn h(p:Result<u32,Index>)->Result<u32,Index> { ops::choice(p) }
        #[no_mangle] pub fn i(p:Option<Index>)->Option<Index> { ops::opt(p) }
        #[no_mangle] pub fn j(p:*const Index)->Index { ops::read(p) }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    for name in [
        "app::ops::block::<usize,3usize,u32>",
        "app::ops::pair::<usize,u32,isize>",
        "app::ops::choice::<u32,usize>",
        "app::ops::opt::<usize>",
        "app::ops::read::<usize>",
    ] {
        assert!(p.funcs.iter().any(|f| &*f.name == name), "{name}");
    }
    for f in &p.funcs {
        assert!(f.unsupported.is_none(), "{} {:?}", f.name, f.unsupported);
    }
}

#[test]
fn repeated_parameters_must_agree_even_for_equal_width_arguments() {
    let src = r#"
        #[repr(C)] struct Block<T,const N:usize>([T;N]);
        #[repr(C)] struct Other<T,const N:usize>([T;N]);
        fn first<T:Copy,const N:usize>(a:&Block<T,N>,b:&Block<T,N>)->T { a.0[0] }
        #[no_mangle] pub fn f(a:&Block<usize,3>,b:&Block<usize,3>)->usize { first(a,b) }
    "#;
    let code = &[0, 0x68, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    for ty in ["Block<u32,3>", "Block<usize,4>", "Other<usize,3>"] {
        let bad = src.replace("b:&Block<usize,3>", &format!("b:&{ty}"));
        let p = cverif::rust::parse_text("app.rs", &bad).unwrap();
        assert!(
            p.funcs.iter().any(|f| &*f.name == "f" && f.unsupported.is_some()),
            "{bad}"
        );
        assert!(!p.funcs.iter().any(|f| f.name.contains("first::<")), "{bad}");
    }
}

#[test]
fn compound_arguments_survive_nested_calls_and_reject_unknown_mutability() {
    let src = r#"
        fn id<T>(x:T)->T { x }
        fn forward<U>(x:U)->U { id(x) }
        type Index = usize;
        #[no_mangle] pub fn f(x:&[Index;3])->&[Index;3] { forward(x) }
        #[no_mangle] pub fn g(x:*const u32)->*const u32 { forward::<*const u32>(x) }
        #[no_mangle] pub fn h(x:(u32,Index))->(u32,Index) { forward::<(u32,Index)>(x) }
        #[no_mangle] pub fn i(x:&str)->&str { forward(x) }
        #[no_mangle] pub fn j(x:&mut str)->&mut str { forward(x) }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    for name in ["forward", "id"] {
        for ty in ["&[usize;3]", "*const u32", "(u32,usize)", "&str", "&mut str"] {
            let path = format!("app::{name}::<{ty}>");
            assert!(
                p.funcs.iter().any(|f| *f.name == path && f.unsupported.is_none()),
                "{path}"
            );
        }
    }
    for bad in [
        src.replace("forward(x)", "let y=x; forward(y)"),
        src.replace("fn forward", "extern \"C\" fn forward"),
        src.replace("forward::<(u32,Index)>", "forward::<(u32,Index)>>"),
    ] {
        let p = cverif::rust::parse_text("app.rs", &bad).unwrap();
        assert!(p.funcs.iter().any(|f| f.unsupported.is_some()), "{bad}");
    }
}

#[test]
fn nested_type_argument_can_supply_the_only_record_layout() {
    let src = r#"
        #[repr(C)] struct Buffer<T,const N:usize>([T;N]);
        fn bytes<T>()->usize { core::mem::size_of::<T>() }
        #[no_mangle] pub extern "C" fn f()->usize { bytes::<Buffer<u16,4>>() }
    "#;
    let code = &[8, 0x20, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    assert_eq!(check(&src.replace(">>", "> >"), code), Status::Proved);
    assert!(matches!(check(&src.replace("u16", "u32"), code), Status::Mismatch(_)));
    assert!(matches!(
        check(&src.replace("4>>", "N>>"), code),
        Status::Unsupported(_)
    ));
    assert!(matches!(
        check(&src.replace("#[repr(C)]", ""), code),
        Status::Unsupported(_)
    ));
}

#[test]
fn generic_specialization_does_not_expose_private_record_layouts() {
    for ty in ["Option<u32>", "Result<u32,u32>", "(usize,u32)"] {
        let src = format!(
            r#"
            fn bytes<T>()->usize {{ core::mem::size_of::<T>() }}
            #[no_mangle] pub fn f()->usize {{ bytes::<{ty}>() }}
        "#
        );
        assert!(
            matches!(check(&src, &[8, 0x20, 0x70, 0x47]), Status::Unsupported(_)),
            "{ty}"
        );
        let src = format!(
            r#"
            fn read<T:Copy>(x:&T)->T {{ *x }}
            #[no_mangle] pub fn f(x:{ty})->{ty} {{ read(&x) }}
        "#
        );
        let p = cverif::rust::parse_text("app.rs", &src).unwrap();
        assert!(
            p.funcs.iter().any(|f| &*f.name == "f" && f.unsupported.is_some()),
            "{ty}"
        );
    }
}

#[test]
fn lifetimes_alone_do_not_require_instantiation() {
    let src = r#"
        pub fn read<'a, 'b>(x:&'a u32, y:&'b u32)->u32 where 'a: 'b { *x ^ *y }
        #[no_mangle] extern "C" fn f<'a>(p:&'a u32)->u32 { *p }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    assert!(
        p.funcs
            .iter()
            .any(|f| &*f.name == "app::read" && f.unsupported.is_none())
    );
    assert_eq!(check(src, &[0, 0x68, 0x70, 0x47]), Status::Proved);
}

#[test]
fn unresolved_types_and_trait_calls_are_not_guessed() {
    for (definition, call) in [
        ("fn pick<T>(x:T)->T{x}", "pick::<u32,u32>(7)"),
        ("fn pick<T: Custom>(x:T)->T{x.swap_bytes()}", "pick::<u32>(x)"),
        (
            "fn pick<const N:u32>(x:u32)->u32{x.wrapping_add(N)}",
            "pick::<UNKNOWN>(x)",
        ),
        ("fn pick<T: Copy>(x:&T)->T{*x}", "pick(7)"),
    ] {
        let src = format!(r#"{definition} #[no_mangle] pub extern "C" fn f(x:u32)->u32 {{ {call} }}"#);
        assert!(matches!(check(&src, &[0x70, 0x47]), Status::Unsupported(_)), "{src}");
    }
}

#[test]
fn runtime_slice_lengths_do_not_infer_consts_or_change_rust_types() {
    for (definition, ty) in [
        ("fn count<T, const N: usize>(x:&[T;N])->usize { N }", "&[u8]"),
        ("fn count<T>(x:&[T])->usize { x.len() }", "&str"),
        ("fn count<T>(x:&T)->usize { 4 }", "&[u16]"),
    ] {
        let src = format!("#[no_mangle] pub fn f(x:{ty})->usize {{ count(x) }} {definition}");
        let p = cverif::rust::parse_text("app.rs", &src).unwrap();
        assert!(
            p.funcs.iter().any(|f| &*f.name == "f" && f.unsupported.is_some()),
            "{src}"
        );
        assert!(!p.funcs.iter().any(|f| f.name.contains("count::<")), "{src}");
    }
    let src = r#"
        trait Length { fn len(&self) -> usize; }
        impl<T> Length for &[T] { fn len(&self) -> usize { 99 } }
        fn count<T>(x:&[T]) -> usize { x.len() }
        #[no_mangle] pub fn f(x:&[u8])->usize { count(x) }
    "#;
    // A competing trait can change method lookup. Returning the second
    // incoming word must not prove this generic body.
    assert!(!matches!(check(src, &[8, 0x46, 0x70, 0x47]), Status::Proved));
}

#[test]
fn rustc_v0_instantiations_and_changed_source() {
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        eprintln!("skipping rustc generics: install the {target} target");
        return;
    }
    let src = r#"#![no_std]
        mod data {
            #[repr(C)] pub struct Word(pub u32);
            #[repr(C)] pub struct Cell<T>(pub T);
            pub trait Read {
                type Value;
                const K:u32=5;
                fn fetch(&self)->Self::Value;
            }
            impl Read for Word {
                type Value = u32;
                const K:u32=7;
                fn fetch(&self)->u32 { self.0.wrapping_add(1) }
            }
            impl Word {
                pub const K:u32=10;
                pub fn fetch(&self)->u32 { self.0.wrapping_add(2) }
            }
            impl<T:Copy> Read for Cell<T> {
                type Value=T;
                fn fetch(&self)->Self::Value { self.0 }
            }
        }
        mod ops {
            use crate::data::Read as Access;
            #[inline(never)] pub fn read<T:Access>(x:&T)->T::Value { x.fetch() }
            #[inline(never)] pub fn extra<T>(x:&T)->u32 where T: Access<Value=u32> {
                T::fetch(x).wrapping_add(T::K)
            }
            #[inline(never)] pub fn invert<T:Access<Value=u32>>(x:&T)->u32 { !Access::fetch(x) }
            #[inline(never)] pub fn blend(x:&impl Access<Value=u32>,y:&impl Access<Value=u32>)->u32 {
                x.fetch().wrapping_add(y.fetch())
            }
            #[inline(never)] pub fn bit<T:Access<Value=u32>>(x:&T)->u32 {
                <T as Access>::fetch(x) ^ T::K
            }
        }
        use data::{Cell, Word};
        #[unsafe(no_mangle)] pub extern "C" fn get(x:&Word)->u32 { ops::read(x) }
        #[unsafe(no_mangle)] pub extern "C" fn invert(x:&Word)->u32 { ops::invert(x) }
        #[unsafe(no_mangle)] pub extern "C" fn more(x:&Word)->u32 { ops::extra::<Word>(x) }
        #[unsafe(no_mangle)] pub extern "C" fn cell(x:&Cell<u32>)->u32 { ops::bit(x) }
        #[unsafe(no_mangle)] pub extern "C" fn blend(x:&Word,y:&Cell<u32>)->u32 { ops::blend(x,y) }
        pub mod lib {
            #[inline(never)] pub fn combine<T: core::ops::Add<Output=T>>(x:T,y:T)->T { x+y }
            #[inline(never)] pub fn increment<const K: u32>(x:u32)->u32 { x.wrapping_add(K) }
            #[inline(never)] pub fn first<T: Copy, const N: usize>(x:&[T;N])->T { x[0] }
            #[inline(never)] pub fn head_or<T:Copy>(x:&[T], d:T)->T { if x.is_empty() { d } else { x[0] } }
            #[inline(never)] pub fn mask<T:core::ops::BitXor<Output=T>>(a:T,b:T)->T { a ^ b }
            #[inline(never)] pub fn untouched<T:Copy+core::ops::BitXor<Output=T>>(
                a:&[T], b:&mut [T], k:T
            )->T {
                if a.is_empty() || b.is_empty() { return k; }
                let old = a[0];
                b[0] = k;
                old ^ a[0]
            }
            #[inline(never)] pub fn replace<T>(x:&mut [T], k:T)->usize {
                if x.len() > 1 { x[1] = k; }
                x.len()
            }
            #[inline(never)] pub fn read<'a>(x:&'a u32)->u32 { (*x).rotate_left(3) }
            #[inline(never)] pub fn signed<const K:i32>(x:i32)->i32 { x.wrapping_add(K) }
            #[repr(C)] pub struct Pair<T> { pub n:T, pub spare:T }
            impl<U: Copy> Pair<U> {
                #[inline(never)] pub fn read(&self) -> U { self.n }
                #[inline(never)] pub fn identity(x:U) -> U { x }
            }
            impl Pair<u32> {
                #[inline(never)] pub fn increase(&self, x:u32) -> u32 { self.n.wrapping_add(x) }
            }
        }
        #[unsafe(no_mangle)] pub extern "C" fn add(x:u32,y:u32)->u32{ lib::combine(x,y) }
        #[unsafe(no_mangle)] pub extern "C" fn incr(x:u32)->u32{ lib::increment::<5>(x) }
        #[unsafe(no_mangle)] pub extern "C" fn array(x:&[u32;4])->u32{ lib::first(x) }
        #[unsafe(no_mangle)] pub fn head_or(x:&[usize], d:usize)->usize { lib::head_or(x,d) }
        #[unsafe(no_mangle)] pub fn set(x:&mut [u32], k:u32)->usize { lib::replace(x,k) }
        #[unsafe(no_mangle)] pub fn mask_pair(x:u128,y:u128)->u128 { lib::mask(x,y) }
        #[unsafe(no_mangle)] pub fn wide_head(x:&[i128],d:i128)->i128 { lib::head_or::<i128>(x,d) }
        #[unsafe(no_mangle)] pub fn change(x:&[u32],y:&mut [u32],k:u32)->u32 { lib::untouched(x,y,k) }
        #[unsafe(no_mangle)] pub extern "C" fn read_ptr(x:&u32)->u32{ lib::read(x) }
        #[unsafe(no_mangle)] pub extern "C" fn neg(x:i32)->i32{ lib::signed::<-4>(x) }
        use crate::lib::Pair as Words;
        #[unsafe(no_mangle)] pub extern "C" fn wide(x:&Words<u32>, y:u32)->u32 {
            x.read().wrapping_add(x.increase(y))
        }
        #[unsafe(no_mangle)] pub extern "C" fn size(x:&Words<usize>)->usize { x.read() }
        #[unsafe(no_mangle)] pub extern "C" fn typed(y:u32)->u32 { Words::<u32>::identity(y) }

        #[repr(C)] pub struct Buffer<const N:usize> { pub bytes:[u8;N] }
        impl<const WIDTH:usize> Buffer<WIDTH> {
            #[inline(never)] pub fn last(&self)->u32 { self.bytes[WIDTH - 1] as u32 }
        }
        #[repr(C)] pub struct Array<T,const N:usize>(pub [T;N]);
        impl<T:Copy,const M:usize> Array<T,M> {
            #[inline(never)] pub fn first(&self)->T { self.0[0] }
        }
        #[inline(never)] fn block_last<T:Copy,const N:usize>(b:&Array<T,N>)->T { b.0[N-1] }
        #[inline(never)] fn flip<T,U>(x:(T,U))->(U,T) { (x.1,x.0) }
        #[inline(never)] fn fallback<T>(x:Option<T>,d:T)->T { match x { Some(v)=>v, None=>d } }
        #[inline(never)] unsafe fn raw<T:Copy>(p:*const T)->T { unsafe { *p } }
        #[unsafe(no_mangle)] pub fn block(x:&Array<usize,3>)->usize { block_last(x) }
        #[unsafe(no_mangle)] pub fn pair(x:(u32,usize))->(usize,u32) { flip(x) }
        #[unsafe(no_mangle)] pub fn choose(x:Option<u32>,d:u32)->u32 { fallback(x,d) }
        #[unsafe(no_mangle)] pub unsafe fn load(p:*const usize)->usize { unsafe { raw(p) } }
        #[inline(never)] fn pass<T>(x:T,y:T,f:bool)->T { if f {x} else {y} }
        #[unsafe(no_mangle)] pub fn arrays(x:[u8;4],y:[u8;4],z:bool)->[u8;4] { pass::<[u8;4]>(x,y,z) }
        #[unsafe(no_mangle)] pub fn tuples(x:(u32,usize),y:(u32,usize),z:bool)->(u32,usize) { pass(x,y,z) }
        #[unsafe(no_mangle)] pub fn refs<'a>(x:&'a u32,y:&'a u32,z:bool)->&'a u32 { pass(x,y,z) }
        #[unsafe(no_mangle)] pub fn views<'a>(x:&'a mut [u8],y:&'a mut [u8],z:bool)->&'a mut [u8] { pass(x,y,z) }
        #[unsafe(no_mangle)] pub fn pointers(x:*mut u32,y:*mut u32,z:bool)->*mut u32 { pass(x,y,z) }
        #[unsafe(no_mangle)] pub fn blocks<'a>(x:&'a Array<u16,4>,y:&'a Array<u16,4>,z:bool)->&'a Array<u16,4> {
            pass::<&Array<u16,4>>(x,y,z)
        }
        #[unsafe(no_mangle)] pub fn options(x:Option<usize>,y:Option<usize>,z:bool)->Option<usize> {
            pass::<Option<usize>>(x,y,z)
        }
        #[unsafe(no_mangle)] pub fn results(x:Result<u32,usize>,y:Result<u32,usize>,z:bool)->Result<u32,usize> {
            pass(x,y,z)
        }
        pub const LEN:usize = 4;
        #[unsafe(no_mangle)] pub extern "C" fn last4(x:&Buffer<LEN>)->u32 { x.last() }
        #[unsafe(no_mangle)] pub extern "C" fn last8(x:&Buffer<8>)->u32 { x.last() }
        #[unsafe(no_mangle)] pub extern "C" fn head(x:&Array<u32,2>)->u32 { x.first() }
        #[unsafe(no_mangle)] pub extern "C" fn local(x:u32)->u32 {
            let data:Buffer<4> = Buffer { bytes: [0,1,2,x as u8] };
            data.last()
        }
    "#;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rustc-generics");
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
    let run = |expected| {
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
        stdout
    };
    let stdout = run(0);
    let compound = [
        "basic::pass::<[u8;4]>",
        "basic::pass::<(u32,usize)>",
        "basic::pass::<&u32>",
        "basic::pass::<&mut [u8]>",
        "basic::pass::<*mut u32>",
        "basic::pass::<&Array<u16,4usize>>",
        "basic::pass::<::core::option::Option<usize>>",
        "basic::pass::<::core::result::Result<u32,usize>>",
    ];
    for name in [
        "get",
        "more",
        "cell",
        "blend",
        "invert",
        "basic::ops::read::<data::Word>",
        "basic::ops::extra::<data::Word>",
        "basic::ops::invert::<data::Word>",
        "basic::ops::bit::<data::Cell<u32>>",
        "basic::ops::blend::<data::Word,data::Cell<u32>>",
        "add",
        "incr",
        "array",
        "read_ptr",
        "neg",
        "wide",
        "size",
        "typed",
        "last4",
        "last8",
        "head",
        "local",
        "block",
        "pair",
        "choose",
        "load",
        "arrays",
        "tuples",
        "refs",
        "views",
        "pointers",
        "blocks",
        "options",
        "results",
        "basic::flip::<u32,usize>",
        "basic::fallback::<u32>",
        "basic::Buffer<4usize>::last",
        "basic::Buffer<8usize>::last",
        "basic::Array<u32,2usize>::first",
        "basic::lib::Pair<u32>::read",
        "basic::lib::Pair<usize>::read",
        "basic::lib::Pair<u32>::identity",
        "basic::lib::Pair<u32>::increase",
        "basic::lib::read",
        "basic::lib::signed::<-4i32>",
        "basic::lib::combine::<u32>",
        "basic::lib::increment::<5u32>",
        "basic::lib::first::<u32,4usize>",
        "basic::lib::head_or::<usize>",
        "basic::lib::replace::<u32>",
        "basic::lib::mask::<u128>",
        "basic::lib::head_or::<i128>",
        "basic::lib::untouched::<u32>",
        "change",
        "mask_pair",
        "wide_head",
        "head_or",
        "set",
    ]
    .into_iter()
    .chain(compound)
    {
        assert!(
            stdout.lines().filter_map(|l| l.strip_prefix("PROVED")).any(|l| l
                .trim_start()
                .strip_prefix(name)
                .is_some_and(|tail| tail.starts_with(' '))),
            "{name}: {stdout}"
        );
    }
    fs::write(
        &path,
        src.replace("self.0.wrapping_add(1)", "self.0.wrapping_sub(1)")
            .replace("K:u32=5", "K:u32=6")
            .replace("wrapping_add(K)", "wrapping_sub(K)")
            .replace("{ self.n }", "{ self.spare }")
            .replace("if x.is_empty()", "if x.len() <= 1")
            .replace("x[1] = k", "x[0] = k")
            .replace("BitXor", "BitAnd")
            .replace("a ^ b", "a & b")
            .replace("old ^ a[0]", "old & a[0]")
            .replace("if f {x} else {y}", "if f {y} else {x}")
            .replace("b.0[N-1]", "b.0[0]")
            .replace("Some(v)=>v", "Some(v)=>d")
            .replace("self.bytes[WIDTH - 1]", "self.bytes[0]"),
    )
    .unwrap();
    let stdout = run(1);
    for owner in [
        "basic::ops::read::<data::Word>",
        "basic::ops::extra::<data::Word>",
        "basic::ops::invert::<data::Word>",
        "basic::ops::bit::<data::Cell<u32>>",
        "basic::ops::blend::<data::Word,data::Cell<u32>>",
        "Pair<usize>::read",
        "Pair<u32>::read",
        "block",
        "basic::fallback::<u32>",
        "Buffer<4usize>::last",
        "Buffer<8usize>::last",
        "basic::lib::head_or::<usize>",
        "basic::lib::replace::<u32>",
        "basic::lib::mask::<u128>",
        "basic::lib::head_or::<i128>",
        "basic::lib::untouched::<u32>",
    ]
    .into_iter()
    .chain(compound)
    {
        assert!(
            stdout.lines().any(|l| l.starts_with("MISMATCH") && l.contains(owner)),
            "{owner}: {stdout}"
        );
    }
    assert!(
        stdout
            .lines()
            .any(|l| l.starts_with("MISMATCH") && l.contains("basic::lib::increment::<5u32>")),
        "{stdout}"
    );
}

#[test]
fn concrete_owners_preserve_aliases_and_equal_width_types() {
    let src = r#"
        #[repr(C)] struct Counter<T>(T);
        impl Counter<u32> { fn bump(&self) -> u32 { self.0.wrapping_add(1) } }
        impl Counter<usize> { fn bump(&self) -> usize { self.0.wrapping_add(2) } }
        type Index = usize;
        type Active = Counter<Index>;
        #[no_mangle] pub extern "C" fn f(x:&Active)->usize { x.bump() }
    "#;
    let code = &[0, 0x68, 2, 0x30, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    let other = src.replace("x:&Active)->usize", "x:&Counter<u32>)->u32");
    assert!(matches!(check(&other, code), Status::Mismatch(_)));
    let unsupported = src.replace("Counter<Index>", "Counter<Unknown>");
    assert!(matches!(check(&unsupported, code), Status::Unsupported(_)));
    let unknown_layout = src.replace("#[repr(C)]", "");
    assert!(matches!(check(&unknown_layout, code), Status::Unsupported(_)));
}

#[test]
fn generic_record_bindings_are_scoped_and_keep_parameter_order() {
    let src = r#"
        pub mod data {
            #[repr(C)]
            pub struct Pair<A,B> { pub a:A, pub b:B }
        }
        use data::Pair;
        impl<X, Y: Copy> Pair<X,Y> {
            fn second(&self) -> Y { self.b }
        }
        impl<T: Copy> Pair<T, u32> {
            fn first(&self) -> T { self.a }
        }
        #[no_mangle] pub extern "C" fn f(x:u32) -> u32 {
            let pair = Pair::<i32, u32> { b:x, a:7 };
            let y = pair.first() as u32;
            pair.second().wrapping_add(y)
        }
    "#;
    let code = &[7, 0x30, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    assert!(matches!(check(&src.replace("a:7", "a:8"), code), Status::Mismatch(_)));
    let wrong = src.replace("Pair<T, u32>", "Pair<T, usize>");
    assert!(matches!(check(&wrong, code), Status::Unsupported(_)));
}

#[test]
fn local_trait_implementation_binds_the_generic_owner() {
    let src = r#"
        #[repr(C)] struct Value<T> { n:T, extra:u32 }
        trait Extra { fn extra(&self) -> u32; }
        impl<T> Extra for Value<T> { fn extra(&self) -> u32 { self.extra } }
        #[no_mangle] pub extern "C" fn f(x:&Value<u32>)->u32 { x.extra() }
    "#;
    let code = &[0x40, 0x68, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    let changed = src.replace("self.extra", "self.extra ^ 1");
    assert!(matches!(check(&changed, code), Status::Mismatch(_)));
    let competing = format!("{src} impl<T: Custom> Value<T> {{ fn extra(&self)->u32 {{ self.n.rotate_left(1) }} }}");
    assert!(matches!(check(&competing, code), Status::Unsupported(_)));
}

#[test]
fn annotations_and_parameters_determine_an_omitted_record_argument() {
    let src = r#"
        mod model { #[repr(C)] pub struct Item<T>(pub T); }
        use model::Item;
        impl<T> Item<T> { fn identity(n:T)->T { n } }
        impl Item<u32> { fn add(&self)->u32 { self.0.wrapping_add(1) } }
        impl Item<usize> { fn add(&self)->usize { self.0.wrapping_add(2) } }
        fn value(a:&Item<u32>)->u32 { a.add() }
        #[no_mangle] pub extern "C" fn f(x:u32)->u32 {
            let first: Item<usize> = model::Item(x as usize);
            let cb:fn(u32)->u32 = Item::<u32>::identity;
            value(&Item(cb(first.add() as u32)))
        }
    "#;
    let img = Image::from_raw(
        &[3, 0x30, 0x70, 0x47, 0x70, 0x47],
        0x1000,
        "00001000 T f\n00001004 T _RNvMC3appINtNtB2_5model4ItemmE8identityB2_\n",
    )
    .unwrap();
    let run = |source: &str| {
        let p = cverif::rust::parse_text("app.rs", source).unwrap();
        verify(&p, &img, &Default::default())
            .funcs
            .into_iter()
            .find(|f| f.name == "f")
            .unwrap()
            .status
    };
    assert_eq!(run(src), Status::Proved);
    let changed = src.replace("wrapping_add(2)", "wrapping_add(4)");
    let status = run(&changed);
    assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    let unknown = src.replace("let first: Item<usize>", "let first");
    assert!(matches!(run(&unknown), Status::Unsupported(_)));
}

#[test]
fn fixed_record_arrays_use_the_declared_length_and_count() {
    let src = r#"
        #[repr(C)] struct Bytes<const N: usize> { tag:u32, data:[u8;N] }
        impl<const LEN: usize> Bytes<LEN> {
            fn value(&self) -> u32 { self.data[LEN-1] as u32 + self.data.len() as u32 }
        }
        #[no_mangle] pub extern "C" fn f(b:&Bytes<0x4usize>)->u32 { b.value() }
    "#;
    // ldrb r0, [r0, #7]; adds r0, #4; bx lr
    let code = &[0xc0, 0x79, 4, 0x30, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    let changed = src.replace("0x4usize", "8");
    assert!(matches!(check(&changed, code), Status::Mismatch(_)));
    for bad in ["0", "UNKNOWN", "0x1_0000_0000"] {
        let source = src.replace("0x4usize", bad);
        assert!(matches!(check(&source, code), Status::Unsupported(_)), "{source}");
    }
    let out_of_bounds = src.replace("data[LEN-1]", "data[LEN]");
    assert!(matches!(check(&out_of_bounds, code), Status::Unsupported(_)));
}

#[test]
fn generic_dispatch_uses_the_parameter_bound_even_for_the_same_concrete_owner() {
    let src = r#"
        #[repr(C)] struct Word(u32);
        trait A { fn read(&self)->u32; }
        trait B { fn read(&self)->u32; }
        impl A for Word { fn read(&self)->u32 { self.0 + 1 } }
        impl B for Word { fn read(&self)->u32 { self.0 + 2 } }
        impl Word { fn read(&self)->u32 { self.0 + 4 } }
        fn add<T:A,U:B>(x:&T,y:&U) -> u32 { x.read() + y.read() }
        #[no_mangle] pub extern "C" fn f(x:&Word)->u32 { add(x,x) }
    "#;
    // ldr r0,[r0]; lsls r0,r0,#1; adds r0,#3; bx lr
    let code = &[0, 0x68, 0x40, 0, 3, 0x30, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    assert_eq!(check(&src.replace("self.0 + 4", "self.0 + 7"), code), Status::Proved);
    assert!(matches!(check(&src.replace("T:A", "T:B"), code), Status::Mismatch(_)));
    let by_name = src.replace("x.read() + y.read()", "T::read(x) + <U as B>::read(y)");
    assert_eq!(check(&by_name, code), Status::Proved);
    let alias = src.replace("x.read() + y.read()", "let z=x; z.read() + y.read()");
    assert_eq!(check(&alias, code), Status::Proved);
    for bad in [
        src.replace("T:A", "T:A+B"),
        src.replace("T:A", "T:Unknown"),
        src.replace("T:A", "T"),
        src.replace("impl A for Word", "#[cfg(maybe)] impl A for Word"),
        src.replace("x.read() + y.read()", "let z=if true {x} else {x}; z.read() + y.read()"),
    ] {
        assert!(matches!(check(&bad, code), Status::Unsupported(_)), "{bad}");
    }
}

#[test]
fn record_specializations_check_associated_constraints_and_propagate_bounds() {
    let src = r#"
        mod inner {
            #[repr(C)] pub struct Index(pub usize);
            pub trait Input { type Word; fn read(&self)->Self::Word; }
            impl Input for Index { type Word=usize; fn read(&self)->usize { self.0 } }
        }
        use inner::{Input as Reader, Index as Offset};
        fn apply<T:Reader<Word=usize>>(x:&T)->usize { x.read() }
        fn outer<U>(x:&U)->usize where U:Reader<Word=usize> { apply::<U>(x) }
        #[no_mangle] pub extern "C" fn f(x:&Offset)->usize { outer(x) }
    "#;
    let code = &[0, 0x68, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    let changed = src.replace("Reader<Word=usize>", "Reader<Word=u32>");
    assert!(matches!(check(&changed, code), Status::Unsupported(_)));
}

#[test]
fn borrowed_impl_trait_parameters_remain_distinct() {
    let src = r#"
        #[repr(C)] struct Value(u32);
        trait A { fn read(&self)->u32; }
        trait B { fn read(&self)->u32; }
        impl A for Value { fn read(&self)->u32 { self.0 + 1 } }
        impl B for Value { fn read(&self)->u32 { self.0 + 2 } }
        fn sum<'a>(x:&'a impl A,y:&'a impl B) -> u32 { x.read() + y.read() }
        #[no_mangle] pub extern "C" fn f(x:&Value)->u32 { sum(x,x) }
    "#;
    let code = &[0, 0x68, 0x40, 0, 3, 0x30, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    assert!(matches!(
        check(&src.replace("impl A,y", "impl B,y"), code),
        Status::Mismatch(_)
    ));
    let mixed = src
        .replace("sum<'a>", "sum<'a,T:B>")
        .replace("y:&'a impl B", "y:&'a T")
        .replace("sum(x,x)", "sum::<Value>(x,x)");
    assert_eq!(check(&mixed, code), Status::Proved);
    let missing = src.replace("impl B) ->", "impl Unknown) ->");
    assert!(matches!(check(&missing, code), Status::Unsupported(_)));
}

#[test]
fn mutable_impl_trait_parameter_uses_the_declared_receiver() {
    let src = r#"
        #[repr(C)] struct Word(u32);
        trait Update { fn step(&mut self); }
        impl Update for Word { fn step(&mut self) { self.0 = self.0.wrapping_add(1); } }
        impl Word { fn step(&mut self) { self.0 = self.0.wrapping_add(2); } }
        fn update(x:&mut impl Update) { x.step(); }
        #[no_mangle] pub extern "C" fn f(x:&mut Word) { update(x); }
    "#;
    // ldr r1,[r0]; adds r1,#1; str r1,[r0]; bx lr
    let code = &[1, 0x68, 1, 0x31, 1, 0x60, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    assert!(matches!(
        check(&src.replace("wrapping_add(1)", "wrapping_add(3)"), code),
        Status::Mismatch(_)
    ));
}

#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn declared_scalar_results_constrain_unsuffixed_arguments() {
    let src = r#"
        type Index = usize;
        fn pick<T>(v: T) -> T { v }
        #[no_mangle] pub fn f() -> u32 { pick(7) }
        #[no_mangle] pub fn g() -> Index { return pick(7); }
        #[no_mangle] pub fn h() -> i32 { let x: i32 = pick(7); x }
        #[no_mangle] pub fn i() -> isize { let x: isize = pick::<_>(7); x }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    assert!(p.funcs.iter().all(|f| f.unsupported.is_none()));
    for ty in ["u32", "usize", "i32", "isize"] {
        let name = format!("app::pick::<{ty}>");
        assert!(p.funcs.iter().any(|f| f.name.as_ref() == name), "{name}");
    }
    assert_eq!(check(src, &[7, 0x20, 0x70, 0x47]), Status::Proved);
    assert!(matches!(check(src, &[8, 0x20, 0x70, 0x47]), Status::Mismatch(_)));
}

#[test]
fn result_inference_stops_at_expression_boundaries_and_checks_conflicts() {
    for body in [
        "pick(7); x",
        "let f = || -> i32 { return pick(7); }; f() as u32",
        "pick(7) as u32",
        "pick(7) + x",
        "pick(7).wrapping_add(x)",
        "let a: u32 = pick(7) as u32; a",
        "let a: u32 = fill(7)[0]; a",
        "let a: [u8; 2] = fill(x); x",
        "let a: [usize; 2] = fill(x); x",
        "let a: [u32; 2] = fill::<_, 3>(x); x",
        "let a: [u32; 2] = fill::<u16, _>(7); x",
    ] {
        let src = format!(
            r#"
            fn pick<T>(x:T)->T {{ x }}
            fn fill<T:Copy,const N:usize>(x:T)->[T;N] {{ [x;N] }}
            #[no_mangle] pub fn f(x:u32)->u32 {{ {body} }}
            "#
        );
        let p = cverif::rust::parse_text("app.rs", &src).unwrap();
        assert!(
            p.funcs.iter().any(|f| &*f.name == "f" && f.unsupported.is_some()),
            "{body}"
        );
        assert!(!p.funcs.iter().any(|f| f.name.contains("::<")), "{body}");
    }
}

#[test]
fn rustc_generic_result_annotations_select_scalar_types_and_array_lengths() {
    let source = include_str!("corpus/rust_generic_results.rs");
    let parse = |src: &str| cverif::rust::parse_text("rust_generic_results.rs", src).unwrap();
    let p = parse(source);
    for name in [
        "choose::<usize>",
        "choose::<isize>",
        "fill::<u16,2usize>",
        "fill::<u32,4usize>",
        "table::<u32,4usize>",
    ] {
        assert_eq!(
            p.funcs
                .iter()
                .filter(|f| f.name.ends_with(name) && f.unsupported.is_none())
                .count(),
            1,
            "{name}"
        );
    }
    rust_source::check_fixture_with_flags(
        "rust_generic_results",
        6,
        &Default::default(),
        &["-Csymbol-mangling-version=v0"],
        |image| {
            for (from, to, changed) in [
                (
                    "if flag { x } else { y }",
                    "if flag { y } else { x }",
                    &["test_choose", "test_return"][..],
                ),
                ("fill(42)", "fill(43)", &["test_direct"][..]),
            ] {
                let mutant = parse(&source.replace(from, to));
                let results = verify(&mutant, image, &Default::default()).funcs;
                assert_eq!(results.len(), 6);
                for f in results {
                    if changed.contains(&f.name.as_str()) {
                        assert!(matches!(f.status, Status::Mismatch(_)), "{} {:?}", f.name, f.status);
                    } else {
                        assert_eq!(f.status, Status::Proved, "{}", f.name);
                    }
                }
            }
        },
    );
}

#[test]
fn ordinary_parameter_types_use_the_callee_scope_and_argument_position() {
    let src = r#"
        mod sink {
            type Item = isize;
            pub fn combine(left: Item, right: i32) -> i32 { left as i32 ^ right }
        }
        use crate::sink::combine as join;
        fn pick<T>(v: T) -> T { v }
        fn outer<Item>(v: Item) -> i32 { join(pick(4), pick(7)) }
        #[no_mangle] pub fn f() -> i32 { outer::<i32>(1) }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    assert!(p.funcs.iter().all(|f| f.unsupported.is_none()));
    for name in ["app::pick::<isize>", "app::pick::<i32>"] {
        assert_eq!(p.funcs.iter().filter(|f| &*f.name == name).count(), 1, "{name}");
    }
    assert_eq!(check(src, &[3, 0x20, 0x70, 0x47]), Status::Proved);
    assert!(matches!(check(src, &[4, 0x20, 0x70, 0x47]), Status::Mismatch(_)));
}

#[test]
fn ordinary_parameter_types_only_constrain_direct_matching_calls() {
    for call in [
        "consume(pick(7) as u32)",
        "consume(pick(7).wrapping_add(1))",
        "consume(pick(7) + 1)",
        "consume({ pick(7); 1 })",
        "consume(pick(x))",
        "array(fill::<usize, _>(7))",
        "array(fill::<_, 3>(7))",
        "array(fill(x))",
    ] {
        let src = format!(
            r#"
            fn pick<T>(x: T) -> T {{ x }}
            fn fill<T: Copy, const N: usize>(x: T) -> [T; N] {{ [x; N] }}
            fn consume(x: u32) -> u32 {{ x }}
            fn array(x: [u32; 4]) -> u32 {{ x[0] }}
            #[no_mangle] pub fn f(x: usize) -> u32 {{ {call} }}
            "#
        );
        let p = cverif::rust::parse_text("app.rs", &src).unwrap();
        assert!(
            p.funcs.iter().any(|f| &*f.name == "f" && f.unsupported.is_some()),
            "{call}"
        );
        assert!(!p.funcs.iter().any(|f| f.name.contains("::<")), "{call}");
    }
}

#[test]
fn ordinary_parameter_types_do_not_leak_through_a_link_name() {
    let src = r#"
        #[no_mangle] pub extern "C" fn consume(x: u32) -> u32 { x }
        unsafe extern "C" { #[link_name="consume"] fn imported(x: usize) -> usize; }
        fn pick<T>(v: T) -> T { v }
        #[no_mangle] pub unsafe fn f() -> usize { unsafe { imported(pick(7)) } }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    assert!(p.funcs.iter().any(|f| &*f.name == "f" && f.unsupported.is_some()));
    assert!(!p.funcs.iter().any(|f| f.name.contains("pick::<")));
    let explicit = src.replace("pick(7)", "pick::<usize>(7)");
    assert_eq!(check(&explicit, &[7, 0x20, 0x70, 0x47]), Status::Proved);
}

#[test]
fn rustc_generic_calls_in_ordinary_arguments_preserve_word_types_and_lengths() {
    let source = include_str!("corpus/rust_generic_parameters.rs");
    let parse = |src: &str| cverif::rust::parse_text("rust_generic_parameters.rs", src).unwrap();
    let p = parse(source);
    for name in [
        "choose::<usize>",
        "choose::<u32>",
        "repeat::<usize,4usize>",
        "make::<4usize>",
    ] {
        assert_eq!(
            p.funcs
                .iter()
                .filter(|f| f.name.ends_with(name) && f.unsupported.is_none())
                .count(),
            1,
            "{name}"
        );
    }
    rust_source::check_fixture_with_flags(
        "rust_generic_parameters",
        5,
        &Default::default(),
        &["-Csymbol-mangling-version=v0"],
        |image| {
            for (from, to, changed) in [
                ("choose(9, 4", "choose(8, 4", "nested_choice"),
                ("repeat(27)", "repeat(21)", "nested_repeat"),
                ("[13; N]", "[14; N]", "nested_make"),
            ] {
                let mutant = parse(&source.replace(from, to));
                let results = verify(&mutant, image, &Default::default()).funcs;
                assert_eq!(results.len(), 5);
                assert!(results.iter().any(|f| f.name.ends_with("::repeat::<usize,4usize>")));
                for f in results {
                    if f.name == changed {
                        assert!(matches!(f.status, Status::Mismatch(_)), "{} {:?}", f.name, f.status);
                    } else {
                        assert_eq!(f.status, Status::Proved, "{}", f.name);
                    }
                }
            }
        },
    );
}

#[test]
fn rustc_private_generic_helpers_are_checked_only_as_actually_called() {
    let source = include_str!("corpus/rust_private_generic.rs");
    let parse = |src: &str| cverif::rust::parse_text("rust_private_generic.rs", src).unwrap();
    let choose = "rust_private_generic::choose::<u32>";
    let repeat = "rust_private_generic::repeat::<u32,4usize>";
    rust_source::check_fixture_with_flags(
        "rust_private_generic",
        4,
        &Default::default(),
        &["-Csymbol-mangling-version=v0"],
        |image| {
            let program = parse(source);
            let result = verify(&program, image, &Default::default());
            for (name, caller) in [(choose, "pick"), (repeat, "read")] {
                let helper = result.funcs.iter().find(|f| f.name == name).unwrap();
                assert!(
                    helper
                        .given
                        .as_ref()
                        .is_some_and(|g| g.starts_with(&format!("as called from {caller}:")))
                );
                assert!(helper.modulo.iter().any(|(f, _)| f == caller));
                assert!(helper.unconditional);
                // Selecting the helper alone requests a standalone check.
                let mut opts = cverif::verify::Options::default();
                opts.only.push(name.into());
                let alone = verify(&program, image, &opts);
                assert_eq!(alone.funcs.len(), 1);
                assert!(matches!(alone.funcs[0].status, Status::Mismatch(_)));
            }

            for (from, to, helper, caller) in [
                ("repeat(27)", "repeat(28)", repeat, "read"),
                ("if flag { x } else { y }", "if flag { y } else { x }", choose, "pick"),
            ] {
                let wrong = verify(&parse(&source.replace(from, to)), image, &Default::default());
                for name in [helper, caller] {
                    let f = wrong.funcs.iter().find(|f| f.name == name).unwrap();
                    assert!(matches!(f.status, Status::Mismatch(_)), "{name}: {:?}", f.status);
                    assert!(f.given.is_none());
                }
            }

            let standalone = |src: &str, image: &Image| {
                let r = verify(&parse(src), image, &Default::default());
                let f = r.funcs.iter().find(|f| f.name == choose).unwrap();
                assert!(matches!(f.status, Status::Mismatch(_)), "{src}: {:?}", f.status);
                assert!(f.given.is_none());
            };
            // Even an uninstantiated template can take the helper's address or call it.
            for other in [
                source.replace("fn choose", "pub fn choose"),
                source.replace("fn choose", "pub(crate) fn choose"),
                format!("{source} fn address<U>() -> fn(u32,u32,bool)->u32 {{ choose::<u32> }}"),
                format!("{source} fn another<U>(b: bool) -> u32 {{ choose(7, 5, b) }}"),
                format!("{source} fn unread() -> u32 {{ missing() }}"),
                source.replace("choose(9, 4, b)", "choose((b as u32) + 8, (b as u32) + 4, b)"),
            ] {
                standalone(&other, image);
            }
            let addr = result.funcs.iter().find(|f| f.name == choose).unwrap().addr;
            let mut exposed = image.clone();
            let helper = exposed
                .symbols
                .iter_mut()
                .find(|s| s.addr == addr && s.name.contains("choose"))
                .unwrap();
            helper.global = true;
            standalone(source, &exposed);
            let mut alias = image.clone();
            let mut extra = alias
                .symbols
                .iter()
                .find(|s| s.addr == addr && s.name.contains("choose"))
                .unwrap()
                .clone();
            extra.name = "another_entry".into();
            alias.symbols.push(extra.clone());
            standalone(source, &alias);
            let mut unknown = image.clone();
            extra.addr = addr + 2;
            extra.size = 2;
            unknown.symbols.push(extra);
            standalone(source, &unknown);
            let mut linked = image.clone();
            linked.relocatable = false;
            standalone(source, &linked);

            // A caller that computes the answer without entering the
            // helper cannot establish anything about that helper's body.
            let mut folded = image.clone();
            let read = result.funcs.iter().find(|f| f.name == "read").unwrap();
            let code = folded.segments.iter_mut().find(|s| s.addr == read.addr).unwrap();
            // movs r1, #27; eors r0, r1; bx lr
            code.data[..6].copy_from_slice(&[27, 0x21, 0x48, 0x40, 0x70, 0x47]);
            let folded = verify(&program, &folded, &Default::default());
            let status = |name| &folded.funcs.iter().find(|f| f.name == name).unwrap().status;
            assert_eq!(status("read"), &Status::Proved);
            assert!(matches!(status(repeat), Status::Mismatch(_)));
        },
    );
}

#[test]
fn rustc_associated_type_inference_uses_the_selected_impl() {
    let source = include_str!("corpus/rust_associated_inference.rs");
    let parse = |src: &str| cverif::rust::parse_text("rust_associated_inference.rs", src).unwrap();
    let p = parse(source);
    for name in [
        "index::<usize,input::Word>",
        "keyed::<u32,input::Word,u32>",
        "anonymous::<u32,input::Word>",
    ] {
        assert!(
            p.funcs
                .iter()
                .any(|f| f.name.ends_with(name) && f.unsupported.is_none()),
            "{name}"
        );
    }
    rust_source::check_fixture_with_flags(
        "rust_associated_inference",
        5,
        &Default::default(),
        &["-Csymbol-mangling-version=v0"],
        |image| {
            // The two trait implementations and the inherent method have
            // the same receiver and return values with identical layouts.
            // Each change must affect only callers of that implementation.
            for from in ["^ 19", "^ 23", "^ 29"] {
                let mutant = parse(&source.replace(from, "^ 31"));
                let results = verify(&mutant, image, &Default::default()).funcs;
                assert_eq!(results.len(), 5);
                for f in results {
                    let selected = match f.name.as_str() {
                        "by_index" | "rust_associated_inference::operations::index::<usize,input::Word>" => "^ 19",
                        "by_key" | "by_argument" => "^ 23",
                        "concrete" => "^ 29",
                        _ => panic!("unexpected Rust symbol {}", f.name),
                    };
                    if from == selected {
                        assert!(matches!(f.status, Status::Mismatch(_)), "{} {:?}", f.name, f.status);
                    } else {
                        assert_eq!(f.status, Status::Proved, "{}", f.name);
                    }
                }
            }
        },
    );
}

#[test]
fn associated_type_inference_requires_consistent_direct_equalities() {
    let source = r#"
        #[repr(C)] struct Value(usize);
        trait Input { type Word; type Unit; fn read(&self) -> Self::Word; }
        trait Check { type Output; }
        impl Input for Value {
            type Word = usize;
            type Unit = u32;
            fn read(&self) -> usize { self.0 }
        }
        impl Check for Value { type Output = usize; }
        fn infer<T, U, R: Input<Word=T, Unit=U>>(x: &R) -> T where R: Check<Output=T> {
            x.read()
        }
        #[no_mangle] pub fn f(x: &Value) -> usize { infer(x) }
    "#;
    let code = &[0, 0x68, 0x70, 0x47];
    for call in ["infer(x)", "infer::<_, u32, _>(x)", "infer::<_, _, Value>(x)"] {
        let src = source.replace("infer(x)", call);
        assert_eq!(check(&src, code), Status::Proved);
        let p = cverif::rust::parse_text("app.rs", &src).unwrap();
        assert!(p.funcs.iter().any(|f| &*f.name == "app::infer::<usize,u32,Value>"));
    }
    for bad in [
        source.replace("Output = usize", "Output = u32"),
        source.replace("impl Check", "#[cfg(maybe)] impl Check"),
        source.replace("impl Check for Value { type Output = usize; }", ""),
        // Check and its parent both declare Word. Even matching concrete
        // definitions cannot choose which declaration the bound means.
        source
            .replace("trait Check {", "trait Check: Input {")
            .replace("Output", "Word"),
        source.replace("Word=T", "Missing=T"),
        source.replace("Unit=U", "Unit=U, Unit=U"),
        source.replace("Unit=U", "Unit=u32"),
        source.replace("Unit = u32", "Unit = [u8; 4]"),
        source.replace("infer(x)", "infer::<u32, _, _>(x)"),
        source.replace("infer(x)", "infer::<_, usize, _>(x)"),
        source
            .replace("Unit=U", "Unit=usize")
            .replace("infer(x)", "infer::<_, u32, _>(x)"),
        // A positional trait argument also needs a source. Never
        // select it by scanning the implementations for Value.
        source
            .replace("trait Input {", "trait Input<K> {")
            .replace("impl Input for", "impl Input<u32> for")
            .replace("infer<T, U, R: Input<", "infer<K, T, U, R: Input<K, "),
    ] {
        assert!(matches!(check(&bad, code), Status::Unsupported(_)), "{bad}");
    }
}

#[test]
fn rustc_generic_order() {
    rust_source::check_fixture_with("rust_generic_order", 11, |image| {
        let source = include_str!("corpus/rust_generic_order.rs");
        let run = |name: &str, from: &str, to: &str| {
            assert!(source.contains(from));
            let p = cverif::rust::parse_text("generic_order.rs", &source.replace(from, to)).unwrap();
            let mut opts = cverif::verify::Options::default();
            opts.only.push(name.into());
            verify(&p, image, &opts).funcs.remove(0).status
        };
        for (name, from, to) in [
            ("generic", "x.cmp(&y)", "y.cmp(&x)"),
            ("has", "is_some()", "is_none()"),
            ("borrowed", "is_lt()", "is_le()"),
            ("inherited", "is_gt()", "is_ge()"),
            ("smaller", "z.min(y)", "z.max(y)"),
            ("bounded", "-90i16", "-91i16"),
            ("tiebreak", "c.cmp(&d)", "d.cmp(&c)"),
            ("qualified", "::cmp(&x, &y)", "::cmp(&y, &x)"),
            ("same", "T::eq", "T::ne"),
            ("at_least", "::ge(&x", "::gt(&x"),
            ("before", " && x.ne(y)", ""),
        ] {
            let status = run(name, from, to);
            assert!(matches!(status, Status::Mismatch(_)), "{name} {status:?}");
        }
        for (name, from, to) in [
            ("generic", "go<T: Ord>", "go<T: PartialOrd>"),
            ("has", "part<T: PartialOrd>", "part<T: PartialEq>"),
            ("borrowed", "T: Total + 'a", "T: Copy + 'a"),
            ("inherited", "later<T: core::cmp::Ord>", "later<T: foreign::Ord>"),
            ("smaller", "Copy + Ord", "Copy + Ord + Other"),
            ("bounded", "limit<T: Ord>", "limit<T: PartialOrd>"),
            ("tiebreak", "U: Ord", "U: PartialOrd"),
            ("tiebreak", "c.cmp(&d)", "a.cmp(&b)"),
            ("qualified", "via_trait<T: Ord>", "via_trait<T: PartialOrd>"),
            ("same", "via_type<T: PartialEq>", "via_type<T: Copy>"),
            ("at_least", "via_parent<T: Ord>", "via_parent<T: Eq>"),
            ("before", "predicate<T: PartialOrd>", "predicate<T: PartialEq>"),
        ] {
            let status = run(name, from, to);
            assert!(matches!(status, Status::Unsupported(_)), "{name} {status:?}");
        }
    });
}

#[test]
fn scalar_comparisons_require_the_receivers_own_standard_bound() {
    let src = r#"
        fn pick<T: PartialOrd, U: Ord>(x: T, y: T, z: U) -> bool {
            let a = x;
            a.partial_cmp(&y).is_some()
        }
        #[no_mangle] pub fn f(x: u32, y: u32) -> bool { pick(x, y, y) }
    "#;
    let code = &[1, 0x20, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    for bound in [
        "Ord",
        "PartialOrd<T>",
        "std::cmp::PartialOrd",
        "Copy + Clone + Eq + Ord",
    ] {
        assert_eq!(check(&src.replace("PartialOrd", bound), code), Status::Proved);
    }
    for bound in [
        "Eq",
        "PartialOrd<U>",
        "foreign::PartialOrd",
        "Ord + foreign::Other",
        "PartialOrd + Other",
    ] {
        let bad = src.replace("PartialOrd", bound);
        assert!(matches!(check(&bad, code), Status::Unsupported(_)), "{bad}");
    }
    for bad in [
        src.replace("T: PartialOrd", "T"),
        src.replacen("bool {", "bool where T: Other {", 1),
        src.replacen("bool {", "bool where for<'a> &'a T: Other {", 1),
        src.replace("let a = x;", "let a = if true { x } else { y };"),
        src.replace("let a = x;", "let a = x.swap_bytes();"),
        format!("trait PartialOrd {{}} {src}"),
        format!("use foreign::PartialOrd; {src}"),
        format!(
            "mod core {{ mod cmp {{ trait PartialOrd {{}} }} }} {}",
            src.replace("PartialOrd", "core::cmp::PartialOrd")
        ),
        // Rust chooses the by-value method before auto-borrowing for
        // PartialOrd. The actual function returns false on all inputs.
        format!(
            "use core::cmp::Ordering;
             trait Other {{ fn partial_cmp(self, v: &Self) -> Option<Ordering>; }}
             impl Other for u32 {{ fn partial_cmp(self, _: &Self) -> Option<Ordering> {{ None }} }}
             {}",
            src.replace("T: PartialOrd", "T: PartialOrd + Other")
        ),
    ] {
        assert!(matches!(check(&bad, code), Status::Unsupported(_)), "{bad}");
    }
}

#[test]
fn rustc_impl_method_bounds_keep_field_and_receiver_identity() {
    rust_source::check_fixture_with("rust_impl_bounds", 18, |image| {
        // Match the whole literal at end of line, including on CRLF checkouts.
        let source = include_str!("corpus/rust_impl_bounds.rs").replace("\r\n", "\n");
        let run = |s: &str| {
            let p = cverif::rust::parse_text("impl_bounds.rs", s).unwrap();
            verify(&p, image, &Default::default()).funcs
        };
        let changed = source
            .replace("self.0 + 1\n", "self.0 + 9\n")
            .replace("self.0 + 6\n", "self.0 + 11\n")
            .replace("self.0 += 7;", "self.0 += 8;")
            .replace("self.0 as usize + 20", "self.0 as usize + 21");
        for f in run(&changed) {
            if f.name == "concrete_inherent" {
                assert_eq!(f.status, Status::Proved);
            } else {
                assert!(matches!(f.status, Status::Mismatch(_)), "{} {:?}", f.name, f.status);
            }
        }
        let inherent = source
            .replace("self.0 + 4\n", "self.0 + 5\n")
            .replace("self.0 + 90", "self.0 + 91")
            .replace("self.0 += 13;", "self.0 += 14;")
            .replace("const EXTRA: u32 = 5;", "const EXTRA: u32 = 9;");
        for f in run(&inherent) {
            if f.name == "concrete_inherent" {
                assert!(matches!(f.status, Status::Mismatch(_)));
            } else {
                assert_eq!(f.status, Status::Proved, "{}", f.name);
            }
        }
        for (from, to, function) in [
            ("L: A, R: B", "L: B, R: B", "sum"),
            ("L: A, R: B", "L: B, R: B", "alias"),
            ("Pair<Q, P>", "Pair<P, Q>", "reordered"),
            ("V: A", "V: B", "repeated"),
            ("U: Reading<Out = u32>", "U: Reading<Out = usize>", "method_only"),
            ("X: A + B", "X: A", "both_bounds"),
        ] {
            let f = run(&source.replace(from, to))
                .into_iter()
                .find(|f| f.name == function)
                .unwrap();
            if matches!(function, "method_only" | "both_bounds") {
                assert!(matches!(f.status, Status::Unsupported(_)), "{function} {:?}", f.status);
            } else {
                assert!(matches!(f.status, Status::Mismatch(_)), "{function} {:?}", f.status);
            }
        }
    });
}

#[test]
fn unresolved_impl_bounds_cannot_select_inherent_or_primitive_fallbacks() {
    let src = r#"
        #[repr(C)] struct Word(u32);
        #[repr(C)] struct Holder<T>(T);
        trait A { fn read(&self)->u32; }
        trait B { fn read(&self)->u32; }
        impl A for Word {fn read(&self)->u32 {self.0}}
        impl B for Word {fn read(&self)->u32 {self.0 + 1}}
        impl Word {fn read(&self)->u32 {self.0}}
        impl<X:A> Holder<X> { fn run(&self)->u32 {self.0.read()} }
        #[no_mangle] pub fn f(x:&Holder<Word>)->u32 {x.run()}
    "#;
    let code = &[0, 0x68, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    for bad in [
        src.replace("X:A", "X:A+B"),
        src.replace("X:A", "X"),
        src.replace("X:A", "X:Unknown"),
        src.replace("impl A for Word", "#[cfg(maybe)] impl A for Word"),
        src.replace("self.0.read()", "<X as B>::read(&self.0)"),
        src.replace("self.0.read()", "B::read(&self.0)"),
        src.replace(
            "impl<X:A> Holder<X> { fn run(&self)->u32 {self.0.read()} }",
            "trait Fallback { fn run(&self)->u32 { 0 } } impl<X:Unknown> Fallback for Holder<X> {}",
        ),
    ] {
        assert!(matches!(check(&bad, code), Status::Unsupported(_)), "{bad}");
    }
    let mixed = r#"
        #[repr(C)] struct Word(u32);
        #[repr(C)] struct Pair<T,U>(T,U);
        trait Real { fn read(&self)->u32; }
        impl Real for Word {fn read(&self)->u32 {self.0}}
        trait Custom { fn swap_bytes(self)->Self; }
        impl Custom for u32 {fn swap_bytes(self)->Self {self}}
        impl<T:Real,U:Custom> Pair<T,U> {
            fn run(&self,x:U)->U { x.swap_bytes() }
        }
        #[no_mangle] fn f(p:&Pair<Word,u32>,x:u32)->u32 {p.run(x)}
    "#;
    let builtin = &[8, 0xba, 0x70, 0x47];
    for call in ["x.swap_bytes()", "let y=x; y.swap_bytes()", "U::swap_bytes(x)"] {
        let bad = mixed.replace("x.swap_bytes()", call);
        assert!(matches!(check(&bad, builtin), Status::Unsupported(_)), "{bad}");
    }
}

#[test]
fn rustc_distinguishes_text_and_byte_literals_in_slice_bounds() {
    rust_source::check_fixture_with("rust_generic_text", 5, |image| {
        let src = include_str!("corpus/rust_generic_text.rs");
        let changed = src.replace(".len()", ".len() ^ 1").replace("[1]", "[0]");
        let p = cverif::rust::parse_text("rust_generic_text.rs", &changed).unwrap();
        for name in [
            "bytes::<&str>",
            "bytes::<&mut str>",
            "second::<&str>",
            "second::<&[u8;3]>",
        ] {
            assert_eq!(p.funcs.iter().filter(|f| f.name.ends_with(name)).count(), 1, "{name}");
        }
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 5);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
    let source = r#"fn n<T: AsRef<[u8]>>(s:T)->usize { s.as_ref().len() }
        #[no_mangle] pub fn f()->usize { n("λ") }"#;
    let code = [2, 0x20, 0x70, 0x47];
    assert_eq!(check(source, &code), Status::Proved);
    for other in [
        source.replace("[u8]", "[i8]"),
        source.replace("[u8]", "str"),
        source.replace("AsRef", "AsMut"),
        source.replace(": AsRef<[u8]>", ""),
        format!("trait AsRef<T:?Sized> {{ fn as_ref(&self) -> &T; }} {source}"),
    ] {
        let status = check(&other, &code);
        assert!(matches!(status, Status::Unsupported(_)), "{other}: {status:?}");
    }
}
