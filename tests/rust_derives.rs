//! Derives introduce methods, including separately emitted generic defaults.
//! An operator does not perform lookup of a same-named inherent method.
use cverif::{
    image::Image,
    rust::parse_text,
    verify::{Status, verify},
};
use std::{fs, path::Path, process::Command};

fn status(source: &str, code: &[u8]) -> Status {
    let p = parse_text("model.rs", source).unwrap();
    let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &image, &Default::default()).funcs.remove(0).status
}

#[test]
fn derived_equality_evaluates_operands_once_in_order_and_skips_padding() {
    let prefix = r#"
        #[derive(PartialEq,Eq)]
        #[repr(C)] struct Item { key:u8, data:u32 }
        fn next(x:&mut u32)->Item {
            *x=x.wrapping_add(1);
            Item { key:3, data:*x }
        }
    "#;
    for (body, n) in [
        ("let same=next(&mut x)==next(&mut x); x + same as u32", 9),
        ("let same=next(&mut x)!=next(&mut x); x + same as u32", 10),
        ("let same=next(&mut x)==Item{key:3,data:x}; x + same as u32", 9),
    ] {
        let src = format!("{prefix} #[no_mangle] fn f()->u32 {{let mut x=7u32; {body}}}");
        assert_eq!(status(&src, &[n, 0x20, 0x70, 0x47]), Status::Proved, "{body}");
        assert!(matches!(status(&src, &[n + 1, 0x20, 0x70, 0x47]), Status::Mismatch(_)));
    }
}

#[test]
fn user_methods_and_custom_derives_are_never_assumed_trivial() {
    let src = r#"
        #[derive(PartialEq, Eq, Clone, Copy)]
        #[repr(C)] struct Rec(u32);
        impl Rec where Rec: Copy {
            fn eq(&self, _: &Self)->bool { false }
            fn clone(&self) -> Rec { Rec(42) }
        }
        #[no_mangle] fn f(x:u32)->u32 {
            let a=Rec(x);
            (a == a) as u32
        }
    "#;
    let one = [1, 0x20, 0x70, 0x47];
    let zero = [0, 0x20, 0x70, 0x47];
    let check = |body: &str, code: &[u8]| status(&src.replace("(a == a) as u32", body), code);
    assert_eq!(check("(a == a) as u32", &one), Status::Proved);
    assert_eq!(check("PartialEq::eq(&a,&a) as u32", &one), Status::Proved);
    assert_eq!(check("Rec::eq(&a,&a) as u32", &zero), Status::Proved);
    assert_eq!(check("Rec::clone(&a).0", &[42, 0x20, 0x70, 0x47]), Status::Proved);
    assert_eq!(check("Clone::clone(&a).0", &[0x70, 0x47]), Status::Proved);
    assert_eq!(check("a.eq(&a) as u32", &zero), Status::Proved);
    assert_eq!(check("a.clone().0", &[42, 0x20, 0x70, 0x47]), Status::Proved);
    for modified in [
        src.replace("fn eq(&self", "#[cfg(maybe)] fn eq(&self"),
        src.replace("fn eq(&self", "fn eq(&mut self"),
    ] {
        assert!(matches!(
            status(&modified.replace("(a == a) as u32", "a.eq(&a) as u32"), &one),
            Status::Unsupported(_)
        ));
    }
    for imp in [
        "use plugin::PartialEq;",
        "use plugin::Custom as Clone;",
        "use plugin::Copy;",
        "use plugin::Eq;",
    ] {
        assert!(parse_text("model.rs", &format!("{imp} {src}")).is_err(), "{imp}");
    }
    assert!(parse_text("model.rs", &src.replace("derive(PartialEq", "derive(plugin::PartialEq")).is_err());
    let custom = r#"
        #[repr(C)] struct Member(u32);
        impl Clone for Member { fn clone(&self)->Self { Member(42) } }
        impl PartialEq for Member { fn eq(&self,_:&Self)->bool { false } }
        #[repr(C)] #[derive(Clone,PartialEq)] struct Outer(Member);
        #[no_mangle] fn f(a:&Outer)->u32 { a.clone().0.0 }
    "#;
    for body in ["a.clone().0.0", "(a==a) as u32", "a.eq(a) as u32"] {
        assert!(
            matches!(
                status(&custom.replace("a.clone().0.0", body), &one),
                Status::Unsupported(_)
            ),
            "{body}"
        );
    }
}

fn rustc(name: &str, source: &str, level: &str) -> Option<Image> {
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        return None;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.rs"));
    fs::write(&path, source).unwrap();
    let obj = dir.join("output.o");
    let out = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            target,
            "-C",
            "symbol-mangling-version=v0",
            "-C",
            level,
        ])
        .arg(path)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&fs::read(obj).unwrap()).unwrap();
    fs::remove_dir_all(dir).unwrap();
    Some(image)
}

#[test]
fn rustc_derived_methods_and_defaults() {
    let source = r#"
        #![no_std]
        #[repr(C)] #[derive(Clone, Copy, PartialEq, Eq)] pub struct Rec { pub x:u32, pub y:u32 }
        #[unsafe(no_mangle)] pub fn is_same(a:&Rec,b:&Rec) -> bool { a == b }
        #[unsafe(no_mangle)] pub fn is_diff(a:Rec,b:Rec) -> bool { a != b }
        #[unsafe(no_mangle)] pub fn eq(a:&Rec,b:&Rec) -> bool { a.eq(b) }
        #[unsafe(no_mangle)] pub fn ne(a:&Rec,b:&Rec) -> bool { a.ne(b) }
        #[unsafe(no_mangle)] pub fn clone(a:&Rec) -> Rec { a.clone() }
        #[unsafe(no_mangle)] pub fn clone_from(a:&mut Rec, b:&Rec) { a.clone_from(b); }
        #[unsafe(no_mangle)] pub fn as_eq(a:&Rec,b:&Rec)->bool { <Rec as PartialEq>::eq(a,b) }
        #[unsafe(no_mangle)] pub fn as_ne(a:&Rec,b:&Rec)->bool { <Rec as PartialEq>::ne(a,b) }
        #[unsafe(no_mangle)] pub fn bool_test(x:u32,y:u32) -> bool { Rec{x,y} == Rec{x:1,y:2} }
    "#;
    for level in ["opt-level=0", "opt-level=2"] {
        let Some(image) = rustc("derives", source, level) else {
            return;
        };
        let run = |src: &str| {
            let p = parse_text("derives.rs", src).unwrap();
            verify(&p, &image, &Default::default()).funcs
        };
        let reports = run(source);
        for name in [
            "is_same",
            "is_diff",
            "eq",
            "ne",
            "clone",
            "clone_from",
            "as_eq",
            "as_ne",
            "bool_test",
        ] {
            assert_eq!(
                reports.iter().find(|f| f.name == name).unwrap().status,
                Status::Proved,
                "{name} {level}"
            );
        }
        if level == "opt-level=0" {
            for suffix in [
                "cmp::PartialEq>::eq",
                "cmp::PartialEq>::ne",
                "clone::Clone>::clone",
                "clone::Clone>::clone_from",
            ] {
                let name = format!("derives::<Rec as core::{suffix}");
                assert_eq!(
                    reports.iter().find(|f| f.name == name).unwrap().status,
                    Status::Proved,
                    "{name}"
                );
            }
        }
        let changed = run(&source.replace("a == b", "a != b").replace("y:2", "y:3"));
        for name in ["is_same", "bool_test"] {
            assert!(
                matches!(
                    changed.iter().find(|f| f.name == name).unwrap().status,
                    Status::Mismatch(_)
                ),
                "{level} {name}"
            );
        }
    }
}

#[test]
fn rustc_nested_records_arrays_and_marker_bounds() {
    let source = r#"
        #![no_std]
        #[repr(C)] #[derive(Clone, Copy, PartialEq, Eq)] pub struct Rec { pub x:u32, pub y:u32 }
        #[repr(C)] #[derive(Clone, Copy, PartialEq, Eq)] pub struct Tag(pub u8, pub u32);
        #[repr(C)] #[derive(Clone, Copy, PartialEq, Eq)] pub struct Outer(pub Tag, pub [u16;2]);
        #[derive(PartialEq,Eq,Clone)] struct Local(u32,u32);
        #[unsafe(no_mangle)] pub fn nested(a:&Outer,b:&Outer)->bool { a == b }
        #[unsafe(no_mangle)] pub fn tag(a:&Tag,b:&Tag)->bool { a.eq(b) }
        #[unsafe(no_mangle)] pub fn padded(a:&mut Tag,b:&Tag) { a.clone_from(b); }
        #[unsafe(no_mangle)] pub fn assoc(a:&Rec,b:&Rec)->bool { Rec::eq(a,b) }
        #[unsafe(no_mangle)] pub fn core_cmp(a:&Rec,b:&Rec)->bool { core::cmp::PartialEq::eq(a,b) }
        #[unsafe(no_mangle)] pub fn prelude(a:&Rec,b:&Rec)->bool { PartialEq::eq(a,b) }
        #[unsafe(no_mangle)] pub fn local(a:u32,b:u32)->bool { Local(a,b) == Local(a,4) }
        #[unsafe(no_mangle)] pub fn local_cloned(a:u32,b:u32)->u32 { let v=Local(a,b); v.clone().0 }
        fn same<T:Eq>(a:&T,b:&T)->bool { a.eq(b) }
        fn copied<T:Copy>(a:&T)->T { a.clone() }
        #[unsafe(no_mangle)] pub fn bound(a:&Rec,b:&Rec)->bool { same::<Rec>(a,b) }
        #[unsafe(no_mangle)] pub fn bounded(a:&Rec)->u32 { copied::<Rec>(a).x }
        #[unsafe(no_mangle)] pub fn as_copy(a:&Rec)->u32 { Clone::clone(a).x }
        #[unsafe(no_mangle)] pub fn as_core(a:&Rec)->u32 { core::clone::Clone::clone(a).y }
        #[derive(PartialEq, Eq)] #[repr(C)] pub struct Gen<T> { x:T, y:T }
        #[unsafe(no_mangle)] pub fn generic(a:&Gen<u32>,b:&Gen<u32>)->bool { a == b }
    "#;
    for level in ["opt-level=2", "opt-level=s"] {
        let Some(image) = rustc("nested_derives", source, level) else {
            return;
        };
        let run = |src: &str| {
            let p = parse_text("nested_derives.rs", src).unwrap();
            verify(&p, &image, &Default::default()).funcs
        };
        let reports = run(source);
        for name in [
            "nested",
            "tag",
            "padded",
            "assoc",
            "core_cmp",
            "prelude",
            "local",
            "local_cloned",
            "bound",
            "bounded",
            "as_copy",
            "as_core",
            "generic",
        ] {
            assert!(reports.iter().any(|f| f.name == name), "{name}");
        }
        for report in reports {
            assert_eq!(report.status, Status::Proved, "{} {level}", report.name);
        }
        let changed = run(&source
            .replace("pub [u16;2]", "pub [u16;1]")
            .replace("a.clone_from(b);", "a.1=b.1;")
            .replace("Clone::clone(a).x", "Clone::clone(a).y"));
        for name in ["nested", "as_copy", "padded"] {
            assert!(
                matches!(
                    changed.iter().find(|f| f.name == name).unwrap().status,
                    Status::Mismatch(_)
                ),
                "{level} {name}"
            );
        }
    }
}

#[test]
fn rustc_qualified_derives_and_local_trait_with_the_same_name() {
    let source = r#"
        #![no_std]
        #[derive(core::cmp::PartialEq,core::cmp::Eq,core::clone::Clone,core::marker::Copy)] #[repr(C)] struct S(u32);
        trait PartialEq { fn eq(&self,other:&Self)->bool; }
        impl PartialEq for S { fn eq(&self,_:&Self)->bool { false } }
        #[unsafe(no_mangle)] fn custom(a:&S,b:&S)->bool { PartialEq::eq(a,b) }
        #[unsafe(no_mangle)] fn standard(a:&S,b:&S)->bool { core::cmp::PartialEq::eq(a,b) }
        #[unsafe(no_mangle)] fn by_op(a:&S,b:&S)->bool { a==b }
    "#;
    let Some(image) = rustc("qualified_derives", source, "opt-level=2") else {
        return;
    };
    let run = |src: &str| {
        let p = parse_text("qualified_derives.rs", src).unwrap();
        verify(&p, &image, &Default::default()).funcs
    };
    for src in [
        source.to_owned(),
        source.replace(
            "core::cmp::PartialEq,core::cmp::Eq,core::clone::Clone,core::marker::Copy",
            "PartialEq,Eq,Clone,Copy",
        ),
    ] {
        let reports = run(&src);
        for name in ["custom", "standard", "by_op"] {
            assert_eq!(
                reports.iter().find(|f| f.name == name).unwrap().status,
                Status::Proved,
                "{name}"
            );
        }
    }
    let changed = run(&source.replace("core::cmp::PartialEq::eq(a,b)", "PartialEq::eq(a,b)"));
    assert!(matches!(
        changed.iter().find(|f| f.name == "standard").unwrap().status,
        Status::Mismatch(_)
    ));
}

#[test]
fn rustc_defaults_with_context_and_explicit_types() {
    let source = r#"
        #![no_std]
        use core::default::Default as Init;
        #[repr(C)] #[derive(Clone, Copy, Default)] pub struct Header { pub tag:u32, pub len:u32 }
        #[unsafe(no_mangle)] pub fn header() -> Header { Header::default() }
        #[unsafe(no_mangle)] pub fn implicit() -> Header { Default::default() }
        #[unsafe(no_mangle)] pub fn reset(x:&mut Header) { *x = core::default::Default::default(); }
        #[unsafe(no_mangle)] pub fn explicit() -> u32 { <Header as Init>::default().len }
        #[unsafe(no_mangle)] pub fn update(n:u32)->Header { Header { tag:n, ..Default::default() } }
        #[unsafe(no_mangle)] pub fn local()->u32 { #[derive(Default)] struct L(u32); L::default().0 }
        #[unsafe(no_mangle)] pub fn braced()->u32 { #[derive(Default)] struct B{x:u32} B::default().x }
        #[unsafe(no_mangle)] pub fn scalar()->u32 { Default::default() }
        #[unsafe(no_mangle)] pub fn array()->u32 { let a:[u32;3] = Init::default(); a[1] }
        #[unsafe(no_mangle)] pub fn pointer()->*const u8 { Default::default() }
        #[unsafe(no_mangle)] pub fn mutptr()->*mut u8 { Default::default() }
        #[unsafe(no_mangle)] pub fn typed_let()->u32 { let a = Default::default(); let b:Header = a; b.len }
        #[unsafe(no_mangle)] pub fn tuple()->u32 { let a:(u32,u8) = (Default::default(),1); a.0 }
        #[unsafe(no_mangle)] pub fn primitive()->u32 { u32::default() }
        fn make<T:Default>()->T { T::default() }
        #[unsafe(no_mangle)] pub fn generic()->u32 {make::<Header>().len}
        #[unsafe(no_mangle)] pub fn opt()->u32 {
            let a:Option<u32> = Default::default();
            match a { Some(n) => n, None => 7 }
        }
        #[unsafe(no_mangle)] pub fn tup()->u32 { let a:(u32,u8) = Default::default(); a.0 }
        #[repr(C)] #[derive(Default)] pub struct Cell<T>(T);
        #[unsafe(no_mangle)] pub fn cell()->u32 { let a:Cell<u32> = Default::default(); a.0 }
        #[unsafe(no_mangle)] pub fn some()->u32 {
            let x:Option<u32> = Some(Default::default());
            match x { Some(v)=>v, None=>7 }
        }
        #[unsafe(no_mangle)] pub fn branch(x:bool)->u32 {
            let h:Header = if x {Default::default()} else {Default::default()}; h.tag
        }
        #[unsafe(no_mangle)] pub fn field()->u32 { let h = Header{tag:Default::default(),len:4}; h.tag }
        #[unsafe(no_mangle)] pub fn wide()->u32 { let x:u128 = Default::default(); x as u32 }
    "#;
    for level in ["opt-level=0", "opt-level=2"] {
        let Some(image) = rustc("defaults", source, level) else {
            return;
        };
        let run = |src: &str| {
            let p = parse_text("defaults.rs", src).unwrap();
            verify(&p, &image, &Default::default()).funcs
        };
        let reports = run(source);
        for name in [
            "header",
            "implicit",
            "reset",
            "explicit",
            "update",
            "local",
            "braced",
            "scalar",
            "array",
            "pointer",
            "mutptr",
            "typed_let",
            "tuple",
            "primitive",
            "generic",
            "opt",
            "tup",
            "cell",
            "some",
            "branch",
            "field",
            "wide",
        ] {
            assert!(reports.iter().any(|f| f.name == name), "{name}");
        }
        if level == "opt-level=0" {
            assert!(
                reports
                    .iter()
                    .any(|f| f.name == "defaults::<Header as core::default::Default>::default")
            );
        }
        for f in reports {
            assert_eq!(f.status, Status::Proved, "{level} {}", f.name);
        }
        let changed = run(&source
            .replace("tag:n,", "len:n,")
            .replace("None => 7", "None => 6")
            .replace("B::default().x", "B{x:7}.x"));
        for name in ["update", "opt", "braced"] {
            assert!(
                matches!(
                    changed.iter().find(|f| f.name == name).unwrap().status,
                    Status::Mismatch(_)
                ),
                "{level} {name}"
            );
        }
    }
}

#[test]
fn rustc_defaults_call_field_implementations_and_respect_inherent_methods() {
    let source = r#"
        #![no_std]
        #[repr(C)] struct Field(u32);
        impl Default for Field { fn default()->Self { Field(7) } }
        impl Field { fn default()->Self { Field(42) } }
        #[repr(C)] #[derive(core::default::Default)] struct Inner(Field,u32);
        #[derive(Default)] struct Outer(Inner,[u16;3]);
        #[unsafe(no_mangle)] fn manual()->u32 { let a:Outer=Default::default(); a.0.0.0 }
        #[unsafe(no_mangle)] fn custom()->u32 { Field::default().0 }
        #[unsafe(no_mangle)] fn nested()->u32 { let a=Outer::default(); a.0.1 }
        #[unsafe(no_mangle)] fn qualified()->u32 { <Field as Default>::default().0 }
    "#;
    for level in ["opt-level=2", "opt-level=s"] {
        let Some(image) = rustc("field_defaults", source, level) else {
            return;
        };
        let run = |src: &str| {
            let p = parse_text("field_defaults.rs", src).unwrap();
            verify(&p, &image, &Default::default()).funcs
        };
        let reports = run(source);
        let changed = run(&source
            .replace("Field(7)", "Field(9)")
            .replace("Field(42)", "Field(7)")
            .replace("a.0.1", "a.0.0.0"));
        for name in ["manual", "nested", "custom", "qualified"] {
            assert_eq!(
                reports.iter().find(|f| f.name == name).unwrap().status,
                Status::Proved,
                "{level} {name}"
            );
            assert!(
                matches!(
                    changed.iter().find(|f| f.name == name).unwrap().status,
                    Status::Mismatch(_)
                ),
                "{level} {name}"
            );
        }
    }
}

#[test]
fn absolute_defaults_use_the_written_impl_and_its_field_initializers() {
    let src = r#"
        #[repr(C)] struct Field(u32);
        impl ::core::default::Default for Field { fn default()->Self { Field(7) } }
        impl Field { fn default()->Self { Field(42) } }
        #[repr(C)] struct Record { id:u32, n:u32 }
        #[automatically_derived]
        impl ::core::default::Default for Record {
            fn default()->Self {
                Record {
                    id: <Field as ::core::default::Default>::default().0,
                    n: ::core::default::Default::default(),
                }
            }
        }
        #[no_mangle] fn f()->u32 {
            let a = <Record as ::core::default::Default>::default();
            a.id + a.n
        }
    "#;
    let code = [7, 0x20, 0x70, 0x47];
    for library in ["core", "std"] {
        let src = src.replace("::core::", &format!("::{library}::"));
        assert_eq!(status(&src, &code), Status::Proved);
        for changed in [
            src.replace("Field(7)", "Field(9)"),
            src.replace(&format!("n: ::{library}::default::Default::default()"), "n: 3"),
            src.replace(
                &format!("<Field as ::{library}::default::Default>::default()"),
                "Field::default()",
            ),
        ] {
            assert!(matches!(status(&changed, &code), Status::Mismatch(_)), "{changed}");
        }
        for prefix in [format!("mod {library} {{}}"), format!("use other as {library};")] {
            let shadowed = format!("{prefix} {src}");
            assert!(matches!(status(&shadowed, &code), Status::Unsupported(_)), "{shadowed}");
        }
    }
}

#[test]
fn unknown_defaults_are_never_assumed_zero() {
    let zero = [0, 0x20, 0x70, 0x47];
    for body in [
        "let x = Default::default(); 0",
        "(Default::default() == Default::default()) as u32",
        "let x:Field=Default::default(); x.0",
        "let x:Rec=Default::default(); x.0.0",
        "let x:&u32=Default::default(); *x",
        "#[cfg(maybe)] #[derive(Default)] struct Local(u32); Local::default().0",
    ] {
        let src = format!(
            "#[repr(C)] struct Field(u32); #[derive(Default)] struct Rec(Field); #[no_mangle] fn f()->u32 {{ {body} }}"
        );
        assert!(matches!(status(&src, &zero), Status::Unsupported(_)), "{body}");
    }
    assert!(parse_text("model.rs", "use plugin::Default; #[derive(Default)] struct Rec(u32);").is_err());
}

#[test]
fn record_updates_evaluate_the_base_once_after_the_named_fields() {
    let src = r#"
        #[repr(C)] struct Rec { a:u32, b:u32, c:u32 }
        fn next(x:&mut u32)->u32 { *x=x.wrapping_add(1); *x }
        fn get(x:&mut u32)->Rec { let n=next(x); Rec{a:n,b:n,c:n} }
        #[no_mangle] fn f()->u32 {
            let mut n=0u32;
            let r=Rec { b:next(&mut n), ..get(&mut n) };
            n + r.a + r.b*10 + r.c
        }
    "#;
    for (fields, n) in [("b:next(&mut n)", 16), ("a:1,b:next(&mut n),c:2", 15)] {
        let source = src.replace("b:next(&mut n)", fields);
        assert_eq!(status(&source, &[n, 0x20, 0x70, 0x47]), Status::Proved, "{fields}");
        assert!(
            matches!(status(&source, &[n + 1, 0x20, 0x70, 0x47]), Status::Mismatch(_)),
            "{fields}"
        );
    }
}

#[test]
fn default_resolution_distinguishes_lexical_names_and_trait_paths() {
    let src = r#"
        #[repr(C)] #[derive(core::default::Default)] struct Rec(u32);
        impl Rec { fn default()->Self { Rec(42) } }
        #[no_mangle] fn f()->u32 {
            let x = {
                let a=Rec::default();
                #[derive(Default)] struct Rec(u32);
                a.0
            };
            let y:Rec = Default::default();
            x + y.0 + Rec::default().0
        }
    "#;
    assert_eq!(status(src, &[42, 0x20, 0x70, 0x47]), Status::Proved);
    let src = r#"
        #[repr(C)] #[derive(core::default::Default)] struct Rec(u32);
        trait Default { fn default()->Self; }
        impl Default for Rec { fn default()->Self { Rec(42) } }
        #[no_mangle] fn f()->u32 {
            let x = <Rec as Default>::default();
            let y:Rec = core::default::Default::default();
            x.0 + y.0
        }
    "#;
    assert_eq!(status(src, &[42, 0x20, 0x70, 0x47]), Status::Proved);
}

#[test]
fn rustc_enum_methods_and_nonzero_defaults() {
    let source = r#"
        #![no_std]
        #[repr(i8)]
        #[derive(Clone,Copy,PartialEq,Eq,core::default::Default)]
        pub enum Mode {
            Other=5,
            #[default] Idle=-7,
            Running,
        }
        type Alias = Mode;
        #[repr(C)] #[derive(Clone,Default)] pub struct Cell { mode: Mode, n:u32 }
        #[unsafe(no_mangle)] pub fn initial()->Mode{Alias::default()}
        #[unsafe(no_mangle)] pub fn inferred()->Mode{Default::default()}
        #[unsafe(no_mangle)] pub fn named()->Mode{<Mode as Default>::default()}
        #[unsafe(no_mangle)] pub fn nested()->Mode{Cell::default().mode}
        #[unsafe(no_mangle)] pub fn select(b:bool)->Mode{
            let x = if b { Some(Mode::Running) } else { None };
            x.unwrap_or_default()
        }
        #[unsafe(no_mangle)] pub fn copied(x:Mode)->Mode{x.clone()}
        #[unsafe(no_mangle)] pub fn clone_ref(x:&Mode)->Mode{Clone::clone(x)}
        #[unsafe(no_mangle)] pub fn optional(x:Option<&Mode>)->Mode{x.cloned().unwrap_or_default()}
        #[unsafe(no_mangle)] pub fn clone_to(out:&mut Mode, x:&Mode){out.clone_from(x);}
        #[unsafe(no_mangle)] pub fn field(x:&Cell)->Mode{x.clone().mode}
        #[unsafe(no_mangle)] pub fn eq_ref(x:&Mode, y:&Mode)->bool{x.eq(y)}
        #[unsafe(no_mangle)] pub fn ne_ref(x:&Mode, y:&Mode)->bool{PartialEq::ne(x,y)}
    "#;
    let changed = source
        .replace("Other=5", "#[default] Other=5")
        .replace("#[default] Idle=-7", "Idle=-7")
        .replace("x.clone().mode", "Mode::Idle")
        .replace("x.clone()", "Mode::Other")
        .replace("Clone::clone(x)", "Mode::Running")
        .replace("out.clone_from(x)", "*out=Mode::Other")
        .replace("x.eq(y)", "x.ne(y)")
        .replace("PartialEq::ne(x,y)", "PartialEq::eq(x,y)");
    for level in ["opt-level=2", "opt-level=s"] {
        let Some(image) = rustc("enum_methods", source, level) else {
            return;
        };
        for (src, mismatch) in [(source, false), (&changed, true)] {
            let p = parse_text("enum_methods.rs", src).unwrap();
            let r = verify(&p, &image, &Default::default());
            assert_eq!(r.funcs.len(), 12, "{:?}", r.absent);
            for f in r.funcs {
                if mismatch {
                    assert!(matches!(f.status, Status::Mismatch(_)), "{level} {f:?}");
                } else {
                    assert_eq!(f.status, Status::Proved, "{level} {f:?}");
                }
            }
        }
    }
}

#[test]
fn enum_derive_resolution_respects_user_methods_and_cfg() {
    let src = r#"
        #[repr(u8)] #[derive(Default, Clone)]
        enum E { A=5, #[cfg_attr(all(), default)] B=70 }
        impl E {
            fn default()->Self { Self::A }
            fn clone(&self)->Self { Self::A }
        }
        #[no_mangle] fn f()->E { BODY }
    "#;
    for (body, expected) in [
        ("E::default()", 5),
        ("let x=E::B; x.clone()", 5),
        ("Default::default()", 70),
        ("let x=E::B; Clone::clone(&x)", 70),
    ] {
        let result = status(&src.replace("BODY", body), &[expected, 0x20, 0x70, 0x47]);
        assert_eq!(result, Status::Proved, "{body}: {result:?}");
    }
    for invalid in [
        src.replace("cfg_attr(all(), default)", "cfg_attr(any(), default)"),
        src.replace("A=5", "#[default] A=5"),
        src.replace("cfg_attr(all(), default)", "default(7)"),
        src.replace("cfg_attr(all(), default)", "cfg_attr(unknown, default)"),
    ] {
        let input = invalid.replace("BODY", "Default::default()");
        if parse_text("model.rs", &input).is_ok() {
            assert!(matches!(
                status(&input, &[70, 0x20, 0x70, 0x47]),
                Status::Unsupported(_)
            ));
        }
    }
}
