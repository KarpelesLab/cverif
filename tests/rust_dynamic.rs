use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

fn mismatch(image: &Image, src: &str, function: &str, old: &str, new: &str) {
    assert!(src.contains(old));
    let p = cverif::rust::parse_text("dynamic.rs", &src.replace(old, new)).unwrap();
    let mut opts = cverif::verify::Options::default();
    opts.only.push(function.into());
    let r = verify(&p, image, &opts).funcs.remove(0);
    assert!(
        matches!(r.status, Status::Mismatch(_)),
        "{function} {new} {:?}",
        r.status
    );
}

#[test]
fn rustc_dynamic_dispatch() {
    rust_source::check_fixture("rust_dynamic", 6);
}

#[test]
fn rustc_dynamic_qualified_calls() {
    rust_source::check_fixture_with("rust_dyn_qualified", 9, |image| {
        let src = include_str!("corpus/rust_dyn_qualified.rs");
        for (function, old, new) in [
            ("first", "Reader::<u32>::get(op, x)", "Reader::<u32>::get(op, x ^ 1)"),
            ("first", "Input<u32> + Input<usize>", "Input<usize> + Input<u32>"),
            ("second", "Input<u32> + Input<usize>", "Input<usize> + Input<u32>"),
            ("set", "x ^ 3", "x ^ 4"),
            ("after", "fn set(&mut self", "fn extra(&self); fn set(&mut self"),
            ("left", "Left::map", "stream::Right::map"),
            ("right", "as stream::Right", "as Left"),
            ("right", "Left + Right", "Right + Left"),
            ("count", "fn count(&self)", "fn pad(&self); fn count(&self)"),
            ("convert", ">> 5", ">> 7"),
            ("write", "x ^ 6", "x ^ 2"),
        ] {
            mismatch(image, src, function, old, new);
        }
    });
}

#[test]
fn rustc_dynamic_generic_traits() {
    rust_source::check_fixture_with("rust_dyn_generic", 9, |image| {
        let src = include_str!("corpus/rust_dyn_generic.rs");
        for (function, old, new) in [
            ("unsigned", "op.get(x)", "op.other(x)"),
            ("signed", "Reader<i32>, x: i32) -> i32", "Reader<u32>, x: u32) -> u32"),
            ("mutable", "x ^ 5", "x ^ 6"),
            ("fixed", "op.other(x)", "op.get(x)"),
            ("shared", "x ^ 23", "x ^ 21"),
            ("inherited", "op.frame(x, tag)", "op.frame(x, tag ^ 1)"),
            ("branch", "op.right(key)", "op.left(key)"),
            ("branch", "Left<Y, X> + Right<X, Y>", "Right<X, Y> + Left<Y, X>"),
            ("child", "op.encode(y, x)", "op.encode(x, y)"),
            ("child", "type Output;", "type Output; fn tag(&self) -> K;"),
            ("raw", "op.fetch(x ^ 1)", "op.fetch(x ^ 2)"),
        ] {
            mismatch(image, src, function, old, new);
        }
    });
}

#[test]
fn rustc_dynamic_associated_words() {
    rust_source::check_fixture_with("rust_dyn_associated", 6, |image| {
        let src = include_str!("corpus/rust_dyn_associated.rs");
        for (function, old, new) in [
            ("unsigned", "op.read(x)", "op.alternate(x)"),
            ("signed", ">> 3", ">> 4"),
            ("set_index", "op.set(x)", "op.set(x ^ 1)"),
            ("inherited", "x ^ 17", "x ^ 18"),
            ("branch", "op.right(x)", "op.left(x)"),
            ("branch", "Left + Right", "Right + Left"),
            ("child", "op.encode(x, index)", "op.encode(x, index ^ 1)"),
            // Metadata has only an associated type. Adding a method
            // introduces a slot and a secondary vtable pointer.
            ("child", "type Key;", "type Key; fn tag(&self) -> Self::Key;"),
        ] {
            mismatch(image, src, function, old, new);
        }
    });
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

#[test]
fn object_bindings_must_be_complete_unambiguous_and_in_scope() {
    let src = "trait Input { type Word; fn read(&self,x:Self::Word)->Self::Word; }
        trait Extra { type Key; }
        trait Codec: Input + Extra {}
        #[no_mangle] pub fn f(t:&dyn Codec<Word=u32,Key=i32>, x:u32)->u32 {t.read(x)}";
    let report = check(src);
    assert_eq!(report.funcs[0].status, Status::Proved);
    assert!(report.funcs[0].assumes.iter().any(|s| s.contains("vtable")));
    for bindings in [
        "",
        "<Word=u32>",
        "<Word=u32,Word=u32,Key=i32>",
        "<Word=u32,Key=i32,Unknown=u32>",
        "<Word=u32,Unknown=i32>",
        "<u32,Key=i32>",
        "<Word=i32,Key=i32>",
        "<Word=u8,Key=i32>",
        "<Word=u32,Key=u64>",
        "<Word=u32,Key=Other>",
        "<Word=u32,Key=_>",
    ] {
        let bad = src.replace("<Word=u32,Key=i32>", bindings);
        assert!(matches!(check(&bad).funcs[0].status, Status::Unsupported(_)), "{bad}");
    }
    for bad in [
        src.replace("Self::Word", "Self::Missing"),
        src.replace("Self::Word", "Self::Key").replace("Key=i32", "Key=u32"),
        src.replace("type Key;", "type Key; type Word;"),
        src.replace("type Key;", "type Key<T>;"),
        src.replace("type Key;", "type Key where Self: Sized;"),
        src.replace("type Word;", "type Word: Unknown;"),
        src.replace("type Word;", "#[cfg(maybe)] type Word;"),
        src.replace("trait Extra", "trait Extra: Missing"),
        format!("trait Other {{ fn read(&self,x:u32)->u32; }} {src}"),
        format!("use other::Unknown; {src}"),
    ] {
        assert!(matches!(check(&bad).funcs[0].status, Status::Unsupported(_)), "{bad}");
    }
}

#[test]
fn generic_objects_require_matching_word_arguments_and_bounds() {
    let src = "trait Input<T: Copy> { type Word; fn read(&self,x:T)->Self::Word; }
        trait Codec<A,B>: Input<B> {}
        #[no_mangle] pub fn f(t:&mut dyn Codec<i32,u32,Word=u32>,x:u32)->u32 { t.read(x) }";
    assert_eq!(check(src).funcs[0].status, Status::Proved);
    for arguments in [
        "",
        "<i32,u32>",
        "<i32,Word=u32>",
        "<i32,u32,u32,Word=u32>",
        "<u32,i32,Word=u32>",
        "<i32,u32,Word=i32>",
        "<i32,Word=u32,u32>",
        "<i32,u32,Word=u32,Word=u32>",
        "<i32,u32,T=u32>",
        "<i64,u32,Word=u32>",
        "<_,u32,Word=u32>",
        "<Unknown,u32,Word=u32>",
    ] {
        let other = src.replace("<i32,u32,Word=u32>", arguments);
        assert!(
            matches!(check(&other).funcs[0].status, Status::Unsupported(_)),
            "{other}"
        );
    }
    for other in [
        src.replace("T: Copy", "T: Unknown"),
        src.replace("Input<B>", "Input<A>"),
        src.replace("Input<B>", "Input<B::Word>"),
        src.replace("x:T", "x:T::Word"),
        src.replace("x:T", "x:&T"),
        src.replace("fn read", "fn read<U>"),
        src.replace("fn read", "unsafe extern \"C\" fn read"),
        src.replace("fn read", "#[track_caller] fn read"),
        format!("trait Copy {{}} {src}"),
        format!("trait Other<T> {{ fn read(&self,x:T)->T; }} {src}"),
        format!("{src} impl<A,B> dyn Codec<A,B,Word=u32> + '_ {{ fn read(&mut self,x:u32)->u32 {{ x ^ 1 }} }}"),
    ] {
        assert!(
            matches!(check(&other).funcs[0].status, Status::Unsupported(_)),
            "{other}"
        );
    }
}

#[test]
fn qualified_dynamic_calls_require_the_declaring_trait_and_exact_receiver() {
    let src = "trait Input<T> { fn read(&self,x:T)->T; }
        trait Child: Input<u32> {}
        trait Other { fn read(&self,x:u32)->u32; }
        #[no_mangle] pub fn f(t:&dyn Child,x:u32)->u32 { Input::<u32>::read(t,x) }";
    assert_eq!(check(src).funcs[0].status, Status::Proved);
    let replace = |call: &str| src.replace("Input::<u32>::read(t,x)", call);
    let full = replace("<dyn Child as Input<u32>>::read(t,x)");
    assert_eq!(check(&full).funcs[0].status, Status::Proved);
    for call in [
        "t.read(x)",
        "Other::read(t,x)",
        "Child::read(t,x)",
        "Input::<usize>::read(t,x)",
        "Input::<u32>::read(x,x)",
        "<dyn Child as Input<usize>>::read(t,x)",
        "<dyn Input<u32> as Input<u32>>::read(t,x)",
        "<dyn Child as Other>::read(t,x)",
    ] {
        assert!(
            matches!(check(&replace(call)).funcs[0].status, Status::Unsupported(_)),
            "{call}"
        );
    }
    // In a call to Input::read the argument can select a blanket impl
    // for usize even though the object's only vtable slot is Input<u32>.
    let inferred = "trait Input<T> { fn read(&self,x:T)->T; }
        trait Child: Input<u32> {}
        impl<T: ?Sized> Input<usize> for T { fn read(&self,x:usize)->usize { x ^ 7 } }
        #[no_mangle] pub fn f(t:&dyn Child,x:usize)->usize { Input::read(t,x) }";
    assert!(matches!(check(inferred).funcs[0].status, Status::Unsupported(_)));
}

#[test]
fn a_function_and_trait_can_share_a_name() {
    let src = "trait Input<T> { fn read(&self,x:T)->T; }
        fn Input<T>(x:T)->T {x}
        #[no_mangle] pub fn f(t:&dyn Input<u32>,x:u32)->u32 {
            Input::<u32>::read(t,Input::<u32>(x))
        }";
    assert_eq!(check(src).funcs[0].status, Status::Proved);
}

#[test]
fn dot_calls_require_identical_rust_arguments_on_shared_generic_ancestors() {
    let src = "type T = i32; type P = i32; type Word = u32;
        trait Input<T> { fn read(&self,x:T)->T; }
        trait Left<P>: Input<P> {}
        trait Right: Input<Word> {}
        trait Codec<X>: Left<X> + Right {}
        #[no_mangle] pub fn f(t:&dyn Codec<u32>,x:u32)->u32 { t.read(x) }";
    assert_eq!(check(src).funcs[0].status, Status::Proved);
    // A second Input<usize> can have its own slot even on a 32-bit target.
    for word in ["usize", "i32", "isize"] {
        let other = src.replace("Word = u32", &format!("Word = {word}"));
        assert!(
            matches!(check(&other).funcs[0].status, Status::Unsupported(_)),
            "{word}"
        );
        let qualified = other.replace("t.read(x)", "Input::<u32>::read(t,x)");
        assert_eq!(check(&qualified).funcs[0].status, Status::Proved);
    }
}

#[test]
fn inherent_methods_can_hide_a_vtable_call() {
    let src = "trait Input { type Word; fn read(&self,x:Self::Word)->Self::Word; }
        #[no_mangle] pub fn f(t:&mut dyn Input<Word=u32>,x:u32)->u32 { t.read(x) }";
    let body = "{ fn read(&mut self, x:u32) -> u32 { x ^ 7 } }";
    assert_eq!(check(src).funcs[0].status, Status::Proved);
    let unrelated = format!("struct Other {{ x:u32 }} impl Other {body} {src}");
    assert_eq!(check(&unrelated).funcs[0].status, Status::Proved);
    for owner in [
        "impl dyn Input<Word=u32> + '_",
        "impl dyn Input<Word=u32> + '_ where for<'a> &'a u32: Copy",
        "type Alias<'a> = dyn Input<Word=u32> + 'a; impl Alias<'_>",
    ] {
        let other = format!("{src} {owner} {body}");
        assert!(
            matches!(check(&other).funcs[0].status, Status::Unsupported(_)),
            "{owner}"
        );
    }
}

#[test]
fn object_identity_preserves_word_spelling_and_ignores_binding_order() {
    let src = "trait Input { type Word; type Key; fn read(&self,x:Self::Word)->Self::Word; }
        trait Generic<A,B> { fn run(&self,x:A)->A; }
        type Count = usize;
        #[no_mangle] pub fn a(t:&dyn Input<Word=Count,Key=isize>, x:usize)->usize {t.read(x)}
        #[no_mangle] pub fn b(t:&dyn Input<Key=isize,Word=usize,>, x:usize)->usize {t.read(x)}
        #[no_mangle] pub fn c(t:&dyn Input<Word=u32,Key=isize>, x:u32)->u32 {t.read(x)}
        #[no_mangle] pub fn d(t:&dyn Input<Word=usize,Key=i32>, x:usize)->usize {t.read(x)}
        #[no_mangle] pub fn e(t:&dyn Generic<Count,u32>, x:usize)->usize {t.run(x)}
        #[no_mangle] pub fn f(t:&dyn Generic<usize,u32,>, x:usize)->usize {t.run(x)}
        #[no_mangle] pub fn g(t:&dyn Generic<u32,usize>, x:u32)->u32 {t.run(x)}
        #[no_mangle] pub fn h(t:&dyn Generic<usize,usize>, x:usize)->usize {t.run(x)}";
    let p = cverif::rust::parse_text("object.rs", src).unwrap();
    let object = |name: &str| {
        let f = p.funcs.iter().find(|f| &*f.name == name).unwrap();
        assert!(f.unsupported.is_none(), "{name} {:?}", f.unsupported);
        f.ty.params[0]
    };
    assert_eq!(object("a"), object("b"));
    assert_ne!(object("a"), object("c"));
    assert_ne!(object("a"), object("d"));
    assert_eq!(object("e"), object("f"));
    assert_ne!(object("e"), object("g"));
    assert_ne!(object("e"), object("h"));
}

#[test]
fn rustc_dynamic_supertraits() {
    rust_source::check_fixture_with("rust_dyn_parents", 6, |image| {
        let src = include_str!("corpus/rust_dyn_parents.rs");
        for (function, old, new) in [
            ("shared", "op.base(x)", "op.other(x)"),
            ("first_branch", "First + branches::Right", "branches::Right + First"),
            ("second_branch", "op.right(x)", "op.right(x ^ 1)"),
            ("after_parents", " + branches::Inherited", ""),
            ("nested", "Extra + Joint", "Joint + Extra"),
            ("nested", "consume(self)", "consume(self) where Self: Sized"),
            (
                "after_parents",
                "hidden(&self) where Self: core::marker::Sized",
                "hidden(&self)",
            ),
            ("nested_parent", "op.last(x)", "op.base(x)"),
        ] {
            mismatch(image, src, function, old, new);
        }
    });
}

#[test]
fn dynamic_lookup_requires_complete_unambiguous_parents() {
    let src = "trait Parent { fn a(&self,x:u32)->u32; }
        trait Child: Parent {}
        #[no_mangle] pub fn f(t:&dyn Child,x:u32)->u32 { t.a(x) }";
    assert_eq!(check(src).funcs[0].status, Status::Proved);
    let generic = src
        .replace("trait Parent", "trait Parent<T>")
        .replace("Child: Parent", "Child: Parent<u32>");
    assert_eq!(check(&generic).funcs[0].status, Status::Proved);
    for other in [
        src.replace("trait Parent {", "trait Parent: Child {"),
        src.replace("trait Parent {", "trait Parent: Missing {"),
        src.replace("trait Parent {", "trait Parent { type Item;"),
        src.replace("fn a", "#[cfg(feature=\"a\")] fn extra(&self); fn a"),
        src.replace("fn a", "#[track_caller] fn a"),
        src.replace(
            "trait Child: Parent",
            "trait B { fn a(&self,x:u32)->u32; } trait Child: Parent + B",
        ),
        generic.replace("Parent<u32>", "Parent<u8>"),
        generic.replace("Parent<u32>", "Parent<Other>"),
        generic.replace("Parent<u32>", "Parent"),
    ] {
        assert!(
            matches!(check(&other).funcs[0].status, Status::Unsupported(_)),
            "{other}"
        );
    }
}

#[test]
fn sized_only_methods_do_not_shift_other_slots() {
    let src = "trait Parent {
            fn hidden(&self,x:u32)->u32 where Self:Sized;
            fn a(&self,x:u32)->u32;
        }
        trait Child: Parent {}
        #[no_mangle] pub fn f(t:&dyn Child,x:u32)->u32 { t.a(x) }";
    assert_eq!(check(src).funcs[0].status, Status::Proved);
    for visible in ["fn hidden(&self,x:u32)->u32", "fn hidden(self,x:u32)->u32"] {
        let changed = src.replace("fn hidden(&self,x:u32)->u32 where Self:Sized", visible);
        assert!(matches!(check(&changed).funcs[0].status, Status::Mismatch(_)));
    }
    for hidden in [
        src.replace("t.a(x)", "t.hidden(x)"),
        src.replace("t.a(x)", "t.hidden(x)")
            .replace("&self,x:u32)->u32 where Self:Sized", "self,x:u32)->u32"),
        format!("trait Sized {{}} {src}"),
        src.replace("where Self:Sized", "where Self:Unknown"),
    ] {
        assert!(
            matches!(check(&hidden).funcs[0].status, Status::Unsupported(_)),
            "{hidden}"
        );
    }
}

#[test]
fn dynamic_aliases_require_known_candidates() {
    let src = "mod traits {
            pub trait Parent { fn a(&self,x:u32)->u32; }
            pub trait Child: Parent {}
        }
        use traits::Child as Local;
        #[no_mangle] pub fn f(t:&dyn Local,x:u32)->u32 { t.a(x) }";
    assert_eq!(check(src).funcs[0].status, Status::Proved);
    for more in [
        "use other::Unknown;",
        "use other::Unknown as _;",
        "trait Other { fn a(&self, x:u32)->u32; }",
        "trait Other { fn r#a(&self, x:u32)->u32; }",
    ] {
        assert!(
            matches!(check(&format!("{more} {src}")).funcs[0].status, Status::Unsupported(_)),
            "{more}"
        );
    }
}
