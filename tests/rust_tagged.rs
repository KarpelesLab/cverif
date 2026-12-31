use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_tagged_word_pairs() {
    rust_source::check_fixture("rust_tagged", 49);
}

fn status(src: &str, bytes: &[u8]) -> Status {
    let p = cverif::rust::parse_text("tagged.rs", src).unwrap();
    let i = Image::from_raw(bytes, 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn payload_is_checked_exactly_when_present() {
    let src = "#[no_mangle] pub fn f(x:u32)->Option<u32>{Some(x)}";
    // movs r0,#1 ; bx lr leaves r1 unrelated to x.
    let broken = &[1, 0x20, 0x70, 0x47];
    let none = &[0, 0x20, 0x70, 0x47];
    assert!(matches!(status(src, broken), Status::Mismatch(_)));
    assert!(matches!(status(src, none), Status::Mismatch(_)));
    let absent = src.replace("Some(x)", "None");
    assert_eq!(status(&absent, none), Status::Proved);
    assert!(matches!(status(&absent, broken), Status::Mismatch(_)));
    // Option<u64> needs an aligned return buffer. Setting r0 alone
    // leaves its discriminant unconstrained.
    assert!(matches!(
        status(&absent.replace("u32", "u64"), none),
        Status::Mismatch(_)
    ));
}

#[test]
fn check_both_result_variants() {
    let src = "#[no_mangle] pub fn f(x:Result<u32,u32>)->Result<u32,u32>{ let v=x?; Ok(v) }";
    let code = &[0x70, 0x47];
    assert_eq!(status(src, code), Status::Proved);
    assert!(matches!(
        status(&src.replace("Ok(v)", "Ok(v^1)"), code),
        Status::Mismatch(_)
    ));
    // Forgetting the error code in the returned Err is a real change.
    assert!(matches!(
        status(
            &src.replace("let v=x?; Ok(v)", "match x { Ok(v)=> Ok(v), Err(_)=>Err(1) }"),
            code
        ),
        Status::Mismatch(_)
    ));
    let shadow = format!("struct Result<T,E>(T,E); {src}");
    assert!(matches!(status(&shadow, code), Status::Unsupported(_)));
}

#[test]
fn try_preserves_errors_and_branch_selection() {
    let code = &[0x70, 0x47];
    let src = "#[no_mangle] pub fn f(x:Result<u32,i32>)->Result<u32,i32>{Ok(x?)}";
    assert_eq!(status(src, code), Status::Proved);
    assert!(matches!(
        status(&src.replace("Ok(x?)", "Ok(x? ^ 1)"), code),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        status(&src.replace("Ok(x?)", "Ok(if false { x? } else { 0 })"), code),
        Status::Mismatch(_)
    ));
    let src = "#[no_mangle] pub fn f(x:Option<u32>)->Option<u32>{let inner=|| Some(x?); inner()}";
    assert_eq!(status(src, code), Status::Proved);
    assert!(matches!(
        status(&src.replace("Some(x?)", "Some(x? ^ 1)"), code),
        Status::Mismatch(_)
    ));
}

#[test]
fn failed_parse_does_not_affect_the_next_function() {
    let src = "fn invalid(x:Option<u32>)->Option<u32>{let v=x?; unread(v)}
               #[no_mangle] pub fn f(x:u32)->u32{ let y=x; y }";
    assert_eq!(status(src, &[0x70, 0x47]), Status::Proved);
}

#[test]
fn unit_results_only_check_the_active_payload() {
    let identity = &[0x70, 0x47];
    let wrong_payload = &[0, 0x21, 0x70, 0x47];
    for (ty, variant, tag, change) in [
        ("Result<(),u32>", "Ok(())", 0, "Err(1)"),
        ("Result<i32,()>", "Err(())", 1, "Ok(1)"),
    ] {
        let source = format!("#[no_mangle] pub fn f(x:{ty})->{ty} {{ x }}");
        assert_eq!(status(&source, identity), Status::Proved);
        assert!(matches!(status(&source, wrong_payload), Status::Mismatch(_)));
        let constant = source.replace("{ x }", &format!("{{ {variant} }}"));
        let code = &[tag, 0x20, 17, 0x21, 0x70, 0x47];
        assert_eq!(status(&constant, code), Status::Proved);
        assert!(matches!(
            status(&constant.replace(variant, change), code),
            Status::Mismatch(_)
        ));
    }
}

#[test]
fn unit_results_keep_effects_and_propagate_errors() {
    let identity = &[0x70, 0x47];
    let src = "#[no_mangle] fn f(x:Result<(),i32>)->Result<(),i32> { let () = x?; Ok(()) }";
    assert_eq!(status(src, identity), Status::Proved);
    assert!(matches!(
        status(&src.replace("let () = x?;", ""), identity),
        Status::Mismatch(_)
    ));
    let src = "#[no_mangle] fn f(mut x:u32)->u32 { let r: Result<(),i32> = Ok({x ^= 7;}); r.unwrap(); x ^ 7 }";
    assert_eq!(status(src, identity), Status::Proved);
    assert!(matches!(
        status(&src.replace("x ^= 7", "x ^= 5"), identity),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        status(&src.replace("Ok({x ^= 7;})", "Err(7)"), identity),
        Status::Unsupported(_)
    ));
}

#[test]
fn unit_tags_use_the_whole_register_and_no_payload() {
    let identity = &[0x70, 0x47];
    let set_word = &[3, 0x21, 0x70, 0x47];
    let dirty_tag = &[2, 0x30, 0x70, 0x47];
    for ty in ["Option<()>", "Result<(),()>"] {
        let source = format!("#[no_mangle] pub fn f(x:{ty})->{ty} {{ x }}");
        assert_eq!(status(&source, identity), Status::Proved);
        assert_eq!(status(&source, set_word), Status::Proved);
        assert!(matches!(status(&source, dirty_tag), Status::Mismatch(_)));
    }
    let source = "#[no_mangle] pub fn f(x:Option<()>) -> u32 { if let Some(())=x { 1 } else { 0 } }";
    assert_eq!(status(source, identity), Status::Proved);
    assert!(matches!(
        status(&source.replace("{ 1 }", "{ 2 }"), identity),
        Status::Mismatch(_)
    ));
    let source = "#[no_mangle] pub fn f(mut x:u32) -> u32 { let a:Option<()> = Some({ x ^= 4; }); a.unwrap_or({x ^= 5;}); x ^ 1 }";
    assert_eq!(status(source, identity), Status::Proved);
    assert!(matches!(
        status(&source.replace("x ^= 5", "x ^= 2"), identity),
        Status::Mismatch(_)
    ));
}

#[test]
fn named_units_preserve_type_and_effects() {
    let identity = &[0x70, 0x47];
    let source = "struct A; #[no_mangle] fn f(x:Result<u32,A>)->Result<u32,A> { Ok(x?) }";
    assert_eq!(status(source, identity), Status::Proved);
    assert!(matches!(
        status(&source.replace("Ok(x?)", "Ok(x? ^ 1)"), identity),
        Status::Mismatch(_)
    ));
    let source = "struct A; struct B;
        impl From<A> for B { fn from(_:A)->Self { panic!() } }
        #[no_mangle] fn f(x:Result<u32,A>)->Result<u32,B> { Ok(x?) }";
    assert!(matches!(status(source, identity), Status::Unsupported(_)));
    let source = "struct A; impl Default for A { fn default()->Self { panic!() } }
        #[no_mangle] fn f(x:u32)->u32 { let a:Option<A> = None; a.unwrap_or_default(); x }";
    assert!(matches!(status(source, identity), Status::Unsupported(_)));
    let source = "struct A; #[no_mangle] fn f(mut x:u32)->u32 {
        let a = Some(A); a.unwrap_or({x ^= 5; A}); x ^ 5 }";
    assert_eq!(status(source, identity), Status::Proved);
    assert!(matches!(
        status(&source.replace("x ^= 5", "x ^= 3"), identity),
        Status::Mismatch(_)
    ));
    let source = "struct A; impl Drop for A { fn drop(&mut self){panic!()} }
        #[no_mangle] fn f(x:Option<A>)->bool { x.is_some() }";
    // A unit guard's destructor still makes the function unsupported,
    // including when the guard is passed inside an Option (#264).
    assert!(matches!(status(source, identity), Status::Unsupported(_)));
}

#[test]
fn narrow_tag_and_payload_bits() {
    let identity = &[0x70, 0x47];
    let clear_payload = &[0, 0x21, 0x70, 0x47];
    for ty in [
        "Option<u8>",
        "Option<i16>",
        "Result<(),u8>",
        "Result<u16,i16>",
        "Result<i8,()>",
    ] {
        let src = format!("#[no_mangle] fn f(x:{ty})->{ty} {{ x }}");
        assert_eq!(status(&src, identity), Status::Proved, "{ty}");
        assert!(matches!(status(&src, clear_payload), Status::Mismatch(_)), "{ty}");
        assert!(
            matches!(status(&src, &[1, 0x30, 0x70, 0x47]), Status::Mismatch(_)),
            "{ty}"
        );
    }
    // movs r0,#2 ; bx lr. The byte-payload variant returns a single
    // tag bit. For the halfword-payload variant the whole i16 matters.
    let none = "#[no_mangle] fn f()->Option<u8>{None}";
    let tag_two = &[2, 0x20, 0x70, 0x47];
    assert_eq!(status(none, tag_two), Status::Proved);
    assert!(matches!(
        status(&none.replace("u8", "u16"), tag_two),
        Status::Mismatch(_)
    ));
    // Returning the input tag word unchanged as u32 reads unspecified
    // bits for an i16 tag. The incoming i1 tag is zero-extended.
    let present = "#[no_mangle] fn f(x:Option<u8>)->u32{x.is_some() as u32}";
    assert_eq!(status(present, identity), Status::Proved);
    assert!(matches!(
        status(&present.replace("u8", "u16"), identity),
        Status::Mismatch(_)
    ));
    for ty in ["Result<u16,u128>", "Result<char,()>", "Option<char>"] {
        let src = format!("#[no_mangle] fn f(x:{ty})->{ty} {{ x }}");
        assert!(matches!(status(&src, identity), Status::Unsupported(_)), "{ty}");
    }
}

const LOCAL_READ: &str = "00001000 t _RNvC3app4read\n";

fn return_options(variant: &str) -> cverif::c::Options {
    let mut opts = cverif::c::Options::default();
    opts.rust.add_return(&format!("app::read={variant}")).unwrap();
    opts
}

#[test]
fn local_payload_return_still_checks_the_variant_and_value() {
    use cverif::c::parse_text;
    // bx lr returns x in r0. There is no tag, and r1 is unconstrained.
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, LOCAL_READ).unwrap();
    for (ty, variant, other) in [
        ("Option<u32>", "Some", "None"),
        ("Result<u32,u32>", "Ok", "Err(x)"),
        ("Result<u32,u32>", "Err", "Ok(x)"),
        ("Poll<u32>", "Ready", "Pending"),
    ] {
        let src = format!(
            "use core::task::Poll; use core::task::Poll::{{Ready,Pending}};
            pub fn read(x:u32)->{ty} {{ {variant}(x) }}"
        );
        let check = |src: &str, opts: &_| {
            let p = parse_text("app.rs", src, opts).unwrap();
            verify(&p, &image, &Default::default()).funcs.remove(0)
        };
        assert!(matches!(check(&src, &Default::default()).status, Status::Mismatch(_)));
        let opts = return_options(variant);
        let r = check(&src, &opts);
        assert_eq!(r.status, Status::Proved, "{r:?}");
        assert!(
            r.assumes
                .iter()
                .any(|a| a.contains(&format!("{variant} payload in r0")))
        );
        assert!(!r.assumes.iter().any(|a| a.contains("separate tag")));
        let wrong_value = src.replace("(x)", "(x ^ 1)");
        assert!(matches!(check(&wrong_value, &opts).status, Status::Mismatch(_)));
        let wrong_tag = src.replace(
            &format!("{variant}(x)"),
            &format!("if x==7 {{ {other} }} else {{ {variant}(x) }}"),
        );
        assert!(matches!(check(&wrong_tag, &opts).status, Status::Mismatch(_)));
    }
}

#[test]
fn payload_only_results_require_local_symbols_and_separate_cache_entries() {
    use std::{fs, path::Path};
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-return-cache");
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    let mut opts = cverif::verify::Options::default();
    opts.cache = Some(dir);
    let check = |symbols: &str, source: &_| {
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, symbols).unwrap();
        let p = cverif::c::parse_text("app.rs", "pub fn read(x:u16)->Result<u16,u16>{ Ok(x) }", source).unwrap();
        verify(&p, &image, &opts).funcs.remove(0)
    };
    let correct = return_options("Ok");
    assert_eq!(check(LOCAL_READ, &correct).status, Status::Proved);
    assert!(check(LOCAL_READ, &correct).cached);
    for source in [return_options("Err"), Default::default()] {
        let wrong = check(LOCAL_READ, &source);
        assert!(!wrong.cached);
        assert!(matches!(wrong.status, Status::Mismatch(_)), "{wrong:?}");
    }
    let global = check(&LOCAL_READ.replace(" t ", " T "), &correct);
    assert!(
        matches!(global.status, Status::Unsupported(ref why) if why.contains("local Rust symbol")),
        "{global:?}"
    );
}

#[test]
fn payload_facts_require_exact_names_and_native_integer_variants() {
    for fact in [
        "read=Some",
        "app::read",
        "app::=Some",
        "app::read=None",
        "app::read=Pending",
    ] {
        assert!(cverif::c::Options::default().rust.add_return(fact).is_err(), "{fact}");
    }
    let mut opts = return_options("Some");
    assert!(opts.rust.add_return("app::read=Ok").is_err());
    for src in [
        "pub fn other(x:u32)->Option<u32>{Some(x)}",
        "#[no_mangle] pub fn read(x:u32)->Option<u32>{Some(x)}",
        "pub extern \"C\" fn read(x:u32)->Option<u32>{Some(x)}",
        "pub fn read()->Option<()>{Some(())}",
        "pub fn read(x:u32)->Result<u32,u32>{Ok(x)}",
        "pub fn read(x:u64)->Option<u64>{Some(x)}",
        "pub fn read(x:u32)->u32{x}",
    ] {
        assert!(cverif::c::parse_text("app.rs", src, &opts).is_err(), "{src}");
    }
}

#[test]
fn joint_type_delimiters_leave_operators_intact() {
    let source = "use core::task::Poll;
        #[no_mangle] fn f(mut x:u32)->u32{
            x >>= 1;
            let y:Option<u32>=Some(x);
            let p:Poll<Result<u32,u32>>=Poll::Ready(Ok(y.unwrap()));
            match p { Poll::Ready(Ok(n)) if n>=1 => n, _=>0 }
        }";
    // lsrs r0,r0,#1 ; bx lr
    let code = &[0x40, 0x08, 0x70, 0x47];
    assert_eq!(status(source, code), Status::Proved);
    for s in [source.replace(">>= 1", ">>= 2"), source.replace(">=1", ">=2")] {
        assert!(matches!(status(&s, code), Status::Mismatch(_)));
    }
}

#[test]
fn rustc_mixed_results_and_doubleword_payloads() {
    let mut changed = include_str!("corpus/rust_mixed_result.rs").to_owned();
    let edits = [
        ("if ok {", "if !ok {"),
        ("n ^ 7", "n ^ 6"),
        ("n != 17", "n != 18"),
        ("u16::from(x?) ^ 40", "u16::from(x?) ^ 41"),
        ("y ^ 23", "y ^ 22"),
        ("x.map(u32::from)", "x.map(|n| u32::from(n ^ 2))"),
        (
            "x.map(i64::from).map_err(u32::from)",
            "x.map(i64::from).map_err(|e| u32::from(e ^ 1))",
        ),
        ("unwrap_or(300)", "unwrap_or(301)"),
        ("x? ^ 18", "x? ^ 19"),
        ("e as u64 ^ 15", "e as u64 ^ 16"),
        ("n ^ 3", "n ^ 0x100000003"),
        ("n ^ 12", "n ^ 13"),
        ("n ^ 14", "n ^ 15"),
        ("if x == 0", "if x == 1"),
        ("unwrap_or(101)", "unwrap_or(102)"),
    ];
    for (from, to) in edits {
        assert_eq!(changed.matches(from).count(), 1, "{from}");
        changed = changed.replace(from, to);
    }
    let p = cverif::rust::parse_text("mixed.rs", &changed).unwrap();
    rust_source::check_fixture_with("rust_mixed_result", edits.len(), |image| {
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), edits.len());
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{} {:?}", f.name, f.status);
        }
    });
}

#[test]
fn packed_results_check_only_the_tag_and_live_bytes() {
    let src = "#[no_mangle] fn f(x:Result<u16,u8>)->Result<u16,u8>{x}";
    assert_eq!(status(src, &[0x70, 0x47]), Status::Proved);
    // uxth r0,r0 ; bx lr loses the Ok field.
    let clear_high = &[0x80, 0xb2, 0x70, 0x47];
    assert!(matches!(status(src, clear_high), Status::Mismatch(_)));
    // A constant Err occupies bytes 0 and 1, leaving bytes 2 and 3 free.
    let constant = "#[no_mangle] fn f()->Result<u16,u8>{Err(0)}";
    // movs r0,#1 ; rsbs r0,r0,#0 ; lsls r0,r0,#16 ; adds r0,#1 ; bx lr
    let dirty = &[1, 0x20, 0x40, 0x42, 0, 4, 1, 0x30, 0x70, 0x47];
    assert_eq!(status(constant, dirty), Status::Proved);
    for body in ["Err(1)", "Ok(65535)"] {
        assert!(matches!(
            status(&constant.replace("Err(0)", body), dirty),
            Status::Mismatch(_)
        ));
    }
    // An aggregate's tag uses all eight bits even for just two variants.
    assert!(matches!(status(constant, &[3, 0x20, 0x70, 0x47]), Status::Mismatch(_)));
}

#[test]
fn private_result_copy_requires_a_proved_helper_and_valid_extent() {
    let source = "#[no_mangle] fn copy(x:Result<u8,u32>)->Result<u8,u32>{x}";
    let prog = cverif::rust::parse_text("copy.rs", source).unwrap();
    let check = |src_offset: u16, len: u16, store: u16| {
        let code = [
            0x3100 + src_offset,
            0x2200 + len, // adds r1,#offset ; movs r2,#len
            0xe7ff,       // b __aeabi_memcpy
            0x2a00,
            0xd005, // cmp r2,#0 ; beq done
            0x780b,
            store, // ldrb r3,[r1] ; strb r3,[r0]
            0x3101,
            0x3001,
            0x3a01,
            0xd1f9, // advance, decrement, repeat
            0x4770,
        ];
        let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
        let image = Image::from_raw(&bytes, 0x1000, "1000 T copy\n1006 T __aeabi_memcpy\n").unwrap();
        let r = verify(&prog, &image, &Default::default());
        r.funcs.into_iter().find(|f| f.name == "copy").unwrap()
    };
    let result = check(0, 8, 0x7003);
    assert_eq!(result.status, Status::Proved, "{result:?}");
    assert!(
        result
            .modulo
            .iter()
            .any(|(n, s)| n == "__aeabi_memcpy" && s == "PROVED")
    );
    for (src, n, store) in [(1, 8, 0x7003), (0, 7, 0x7003), (0, 9, 0x7003), (0, 8, 0x7002)] {
        let f = check(src, n, store);
        assert_ne!(f.status, Status::Proved, "{src} {n} {store} {f:?}");
    }
}

fn check_mutations(fixture: &str, source: &str, edits: &[(&str, &str)]) {
    let mut changed = source.to_owned();
    for &(old, new) in edits {
        assert_eq!(changed.matches(old).count(), 1, "{old}");
        changed = changed.replace(old, new);
    }
    let p = cverif::rust::parse_text("changed.rs", &changed).unwrap();
    rust_source::check_fixture_with(fixture, edits.len(), |image| {
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), edits.len());
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{} {:?}", f.name, f.status);
        }
    });
}

#[test]
fn rustc_boolean_variants() {
    let edits = [
        ("live.then_some(b)", "live.then_some(!b)"),
        ("x.unwrap_or(true)", "x.unwrap_or(false)"),
        ("x.map(|b| !b)", "x.map(|b| b)"),
        ("Some(true) => 7", "Some(true) => 8"),
        ("{ Err(b) }", "{ Err(!b) }"),
        ("{ Ok(b) }", "{ Ok(!b) }"),
        ("=> 123", "=> 124"),
        ("x?) ^ 23", "x?) ^ 22"),
        ("x.map(|n| !n)", "x.map(|n| n)"),
        ("Poll::Ready(!x)", "Poll::Ready(x)"),
        ("Poll::Pending => 4", "Poll::Pending => 3"),
    ];
    check_mutations(
        "rust_bool_variants",
        include_str!("corpus/rust_bool_variants.rs"),
        &edits,
    );
}

#[test]
fn bool_payloads_distinguish_empty_false_and_true() {
    let ret = &[0x70, 0x47];
    for (ty, empty) in [
        ("Option<bool>", "None"),
        ("Result<bool,()>", "Err(())"),
        ("Result<(),bool>", "Ok(())"),
        ("Poll<bool>", "Poll::Pending"),
    ] {
        let src = format!("use core::task::Poll; #[no_mangle] fn f(x:{ty})->{ty}{{x}}");
        assert_eq!(status(&src, ret), Status::Proved);
        let src = src.replace("{x}", &format!("{{{empty}}}"));
        assert_eq!(status(&src, &[2, 0x20, 0x70, 0x47]), Status::Proved);
        for v in [0, 1, 3, 255] {
            assert!(
                matches!(status(&src, &[v, 0x20, 0x70, 0x47]), Status::Mismatch(_)),
                "{ty} {v}"
            );
        }
    }
    let src = "#[no_mangle] fn f(x:Option<bool>)->Option<bool>{
        if let Some(true)=x { Some(true) } else { x }
    }";
    assert_eq!(status(src, ret), Status::Proved);
    assert!(matches!(
        status(&src.replace("=x { Some(true)", "=x { Some(false)"), ret),
        Status::Mismatch(_)
    ));
    for body in [
        "match x { Some(false)=>x,None=>None }",
        "match x { Some(false)=>x, Some(true) if false=>x,None=>None }",
        "match x { Some(true)=>x, Some(true)=>x, None=>None }",
    ] {
        let s = format!("#[no_mangle] fn f(x:Option<bool>)->Option<bool>{{{body}}}");
        assert!(matches!(status(&s, ret), Status::Unsupported(_)), "{body}");
    }
}

#[test]
fn only_the_active_result_field_has_validity_restrictions() {
    let edits = [
        // These first two changes would disappear if a payload on the
        // opposite arm had constrained the same bytes.
        ("u32::from(e)", "u32::from(e & 1)"),
        ("Err(i) => i,", "Err(i) => if i == 0xd800 { 0 } else { i },"),
        ("u8::from(v) + 3", "u8::from(v) + 4"),
        ("x ^ 4", "x ^ 5"),
        ("Err(true) => 77", "Err(true) => 76"),
        ("Ok(!x?)", "Ok(x?)"),
        ("u64::from(v) ^ 9", "u64::from(v) ^ 8"),
        ("if v < 0", "if v <= 0"),
        ("u32::from(c) ^ 81", "u32::from(c) ^ 80"),
        ("Err(v) => Ok(!v)", "Err(v) => Ok(v)"),
    ];
    check_mutations(
        "rust_result_validity",
        include_str!("corpus/rust_result_validity.rs"),
        &edits,
    );
}

#[test]
fn float_payloads_preserve_all_bits_on_the_selected_arm() {
    let edits = [
        ("if ok { Some(x)", "if !ok { Some(x)"),
        ("x.map_or(51", "x.map_or(50"),
        (
            "x.unwrap_or_default().to_bits()",
            "x.unwrap_or_default().to_bits() & 0x7fff_ffff_ffff_ffff",
        ),
        ("v.to_bits() ^ 9", "v.to_bits() ^ 8"),
        ("Poll::Pending => 25", "Poll::Pending => 24"),
        ("u32::from(e) ^ 55", "u32::from(e) ^ 54"),
        (
            "|v| v ^ 71, |v| v.to_bits()",
            "|v| v ^ 71, |v| if v.to_bits() == 0x7f80_0001 { 0 } else { v.to_bits() }",
        ),
        ("Ok(f32::from_bits(x))", "Ok(f32::from_bits(x ^ 1))"),
        ("x?.to_bits() ^ 82", "x?.to_bits() ^ 83"),
        (
            "x.unwrap_or_else(|v| v.to_bits())",
            "x.unwrap_or_else(|v| v.to_bits() ^ 1)",
        ),
        ("Ok(v) => Err(v)", "Ok(v) => Ok(v)"),
        ("Ok(false) => 1", "Ok(false) => 3"),
        ("x.ok()", "Some(x.unwrap_or_default())"),
        ("u32::from(c) ^ 41", "u32::from(c) ^ 40"),
    ];
    check_mutations(
        "rust_float_variants",
        include_str!("corpus/rust_float_variants.rs"),
        &edits,
    );
}

#[test]
fn native_optional_float_registers_follow_the_build() {
    // adds r1,#1 corrupts the soft-float payload. With AAPCS-VFP
    // the tag is still in r0 but the payload is in s0.
    for ty in ["Option<f32>", "Poll<f32>", "Result<f32,f32>"] {
        let src = format!("use core::task::Poll; #[no_mangle] fn f(x:{ty})->{ty}{{x}}");
        let p = cverif::rust::parse_text("float.rs", &src).unwrap();
        let mut image = Image::from_raw(&[1, 0x31, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        let soft = verify(&p, &image, &Default::default()).funcs.remove(0);
        assert!(matches!(soft.status, Status::Mismatch(_)), "{ty} {soft:?}");
        image.hard_float = true;
        let hard = verify(&p, &image, &Default::default()).funcs.remove(0);
        assert_eq!(hard.status, Status::Proved, "{ty} {hard:?}");
        assert!(hard.assumes.iter().any(|s| s.contains("AAPCS-VFP")));
    }
}

#[test]
fn nonzero_payloads_and_empty_variants_use_distinct_encodings() {
    let edits = [
        ("NonZeroU32::new(x)", "NonZeroU32::new(x ^ 1)"),
        ("Err(()) => 13", "Err(()) => 14"),
        ("x.err().map_or(15", "x.err().map_or(16"),
        ("if fail", "if !fail"),
        ("Ok(n) => Err(n)", "Ok(n) => Ok(())"),
        ("e.get() ^ 73", "e.get() ^ 74"),
        ("Err(e) => e,", "Err(e) => if e == 0 { 5 } else { e },"),
        ("n.get() as i8 ^ 8", "n.get() as i8 ^ 9"),
        ("Poll::Pending => 19", "Poll::Pending => 20"),
        ("if live", "if !live"),
        ("x? ^ 7", "x? ^ 6"),
    ];
    check_mutations(
        "rust_nonzero_variants",
        include_str!("corpus/rust_nonzero_variants.rs"),
        &edits,
    );
}

#[test]
fn out_of_line_nonzero_methods_require_their_actual_code() {
    let name = "_RNvMse_NtNtCshGx1OQvg5xJ_4core3num7nonzeroINtB5_7NonZeromE3getB9_";
    for (symbol, signature) in [
        (name.to_owned(), "fn f(x:N)->u32{x.get()}"),
        (name.replace("3get", "3new"), "fn f(x:u32)->Option<N>{N::new(x)}"),
    ] {
        let src = format!("use core::num::NonZeroU32 as N; #[no_mangle] {signature}");
        let p = cverif::rust::parse_text("nonzero.rs", &src).unwrap();
        let symbols = format!("00001000 T f\n00001002 T {symbol}\n");
        let check = |instruction: u16| {
            // b helper, then the helper's instruction and bx lr
            let code: Vec<_> = [0xe7ffu16, instruction, 0x4770]
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect();
            let i = Image::from_raw(&code, 0x1000, &symbols).unwrap();
            verify(&p, &i, &Default::default())
                .funcs
                .into_iter()
                .find(|f| f.name == "f")
                .unwrap()
                .status
        };
        assert_eq!(check(0x4600), Status::Proved);
        assert!(matches!(check(0x2000), Status::Mismatch(_)));
    }
}

#[test]
fn borrowed_variants_preserve_pointer_identity_and_effects() {
    let edits = [
        ("if ok", "if !ok"),
        ("unwrap_or(82)", "unwrap_or(83)"),
        ("x.unwrap_or(y)", "y"),
        ("*ptr ^= n", "*ptr ^= n ^ 1"),
        ("x.first()", "x.get(1)"),
        ("x.get(i)", "x.get(i ^ 1)"),
        ("*x? ^ 16", "*x? ^ 17"),
        ("Err(()) => 19", "Err(()) => 18"),
        ("Err(n) => Ok(n)", "Err(n) => Err(())"),
        ("Poll::Pending => 13", "Poll::Pending => 12"),
        ("if ready", "if !ready"),
        ("Poll::Ready(v) => Some(v)", "Poll::Ready(v) => None"),
        ("unwrap_or(7)", "unwrap_or(8)"),
    ];
    check_mutations(
        "rust_borrowed_variants",
        include_str!("corpus/rust_borrowed_variants.rs"),
        &edits,
    );
}

#[test]
fn borrowed_variants_reject_invalid_references_and_unknown_layouts() {
    for src in [
        "#[no_mangle] fn f()->Option<&'static u32>{let n=8u32; Some(&n)}",
        "#[no_mangle] fn f(x:*const u32)->Option<&'static u32>{Some(unsafe{&*x})}",
        "#[no_mangle] fn f(x:Result<&u32,u32>)->Result<&u32,u32>{x}",
        "#[no_mangle] extern \"C\" fn f(x:Option<*const u32>)->Option<*const u32>{x}",
        "#[no_mangle] extern \"C\" fn f(x:Option<&u32>)->Option<&u32>{x}",
    ] {
        let s = status(src, &[0x70, 0x47]);
        assert!(matches!(s, Status::Unsupported(_)), "{src} {s:?}");
    }
}

#[test]
fn optional_pointer_and_referenced_bytes_are_separate_secrets() {
    let check = |src: &str, code: &[u8], mark: &str| {
        let p = cverif::rust::parse_text("borrow.rs", src).unwrap();
        let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
        let mut options = cverif::verify::Options::default();
        options.ct.funcs.push(("f".into(), vec![mark.into()]));
        cverif::ct::validate(&p, &options.ct).unwrap();
        verify(&p, &image, &options).funcs.remove(0)
    };
    for ptr in ["&u32", "*const u32"] {
        let src = format!("#[no_mangle] fn f(x:Option<{ptr}>)->Option<{ptr}>{{x}}");
        for (mark, public) in [("x", false), ("*x", true)] {
            let f = check(&src, &[0x70, 0x47], mark);
            assert_eq!(f.status, Status::Proved, "{f:?}");
            assert_eq!(f.constant_time.as_ref().unwrap().public_return, public, "{f:?}");
        }
    }
    // Return zero for None, otherwise branch on the loaded word.
    let test = "#[no_mangle] fn f(x:Option<&u32>)->u32{
        match x { Some(p) => if *p==0 {0} else {1}, None => 0 }
    }";
    let code = [0, 0x28, 3, 0xd0, 0, 0x68, 0, 0x28, 0, 0xd0, 1, 0x20, 0x70, 0x47];
    let f = check(test, &code, "*x");
    assert!(matches!(f.status, Status::CtViolation(_)), "{f:?}");
    // The explicit Option tag arrives in r0, with the raw pointer in r1.
    // ldr r0,[r1] must see the secret behind the second word.
    let raw = test.replace("fn f", "unsafe fn f").replace("&u32", "*const u32");
    let code = [0, 0x28, 3, 0xd0, 8, 0x68, 0, 0x28, 0, 0xd0, 1, 0x20, 0x70, 0x47];
    for mark in ["x", "*x"] {
        let f = check(&raw, &code, mark);
        assert!(matches!(f.status, Status::CtViolation(_)), "{mark} {f:?}");
    }
}

#[test]
fn linked_option_method_checks_both_arms() {
    let helper = "_RNvMNtCshGx1OQvg5xJ_4core6optionINtB2_6OptionmE9unwrap_orB4_";
    let source = "#[no_mangle] fn f(x:Option<u32>,d:u32)->u32{x.unwrap_or(d)}";
    let p = cverif::rust::parse_text("unwrap.rs", source).unwrap();
    let check = |image: &Image| {
        verify(&p, image, &Default::default())
            .funcs
            .into_iter()
            .find(|f| f.name == "f")
            .unwrap()
            .status
    };
    let mut external = Image::from_raw(&[0xff, 0xe7], 0x1000, "00001000 T f\n").unwrap();
    external.externals.insert(0x1002, helper.into());
    assert!(matches!(check(&external), Status::Unsupported(_)));
    for (fallback, correct) in [(0x4610, true), (0x4608, false)] {
        // Tail call. Return r1 for Some and r2 for None. The changed
        // helper incorrectly returns the unspecified r1 for None.
        let bytes: Vec<_> = [0xe7ffu16, 0x2800, 0xd001, 0x4608, 0x4770, fallback, 0x4770]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        let symbols = format!("00001000 T f\n00001002 T {helper}\n");
        let linked = Image::from_raw(&bytes, 0x1000, &symbols).unwrap();
        let status = check(&linked);
        if correct {
            assert_eq!(status, Status::Proved);
        } else {
            assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
        }
    }
}

#[test]
fn rustc_raw_pointers_keep_their_tag() {
    let edits = [
        ("if live", "if !live"),
        ("{ 3 }", "{ 11 }"),
        ("x.unwrap_or(y)", "y"),
        ("wrapping_add(2)", "wrapping_add(1)"),
        ("n ^ 17", "n ^ 18"),
        ("x.ok()", "None"),
        ("Err(p) => Ok(p)", "Err(p) => Err(())"),
        ("e ^ 19", "e ^ 20"),
        ("^ 23", "^ 24"),
        ("if x { Ok(p)", "if x { Ok(q)"),
        ("if ready", "if !ready"),
        ("Pending => 37", "Pending => 38"),
        ("None => 53", "None => 54"),
    ];
    check_mutations("rust_raw_variants", include_str!("corpus/rust_raw_variants.rs"), &edits);
}

#[test]
fn raw_pointer_null_and_absent_are_distinct() {
    let src = "#[no_mangle] fn f()->Option<*const u32>{Some(0usize as *const u32)}";
    // movs r0,#1 ; movs r1,#0 ; bx lr. Some(null) uses two words.
    let some_null = &[1, 0x20, 0, 0x21, 0x70, 0x47];
    let absent = &[0, 0x20, 7, 0x21, 0x70, 0x47];
    assert_eq!(status(src, some_null), Status::Proved);
    assert!(matches!(status(src, absent), Status::Mismatch(_)));
    let src = "#[no_mangle] fn f()->Option<*const u32>{None}";
    assert!(matches!(status(src, some_null), Status::Mismatch(_)));
    assert_eq!(status(src, absent), Status::Proved);
}

#[test]
fn rustc_scalar_payload_patterns() {
    check_mutations(
        "rust_tagged_patterns",
        include_str!("corpus/rust_tagged_patterns.rs"),
        &[
            ("Some(Ordering::Greater) => 2", "Some(Ordering::Greater) => 8"),
            ("Some(Less | Greater) => 11", "Some(Less | Greater) => 12"),
            ("v != 32", "v != 33"),
            ("Err(0 | 9)", "Err(0 | 8)"),
            ("Err(255) => 23", "Err(255) => 24"),
            ("-7..=-1", "-6..=-1"),
            ("Ready(None) => 44", "Ready(None) => 46"),
            ("Some(Less | Equal)", "Some(Greater | Equal)"),
            ("v @ 7..=13", "v @ 7..=12"),
            ("v @ 2..=7", "v @ 3..=7"),
            ("Some(&0) => 71", "Some(&1) => 71"),
            ("None => 83", "None => 84"),
            ("*x ^= 7", "*x ^= 8"),
            ("count == 6", "count == 5"),
        ],
    );
}

#[test]
fn tagged_patterns_cover_each_variant_independently() {
    let one = &[1, 0x20, 0x70, 0x47];
    let check = |input: &str, arms: &str| {
        let src = format!("use core::task::Poll; #[no_mangle] fn f(x:{input})->u32 {{ match x {{ {arms} }} }}");
        status(&src, one)
    };
    for (input, arms) in [
        ("Option<u8>", "Some(..128) | Some(128..) => 1, None => 1"),
        ("Option<i64>", "Some(..=-1) => 1, Some(0..) => 1, None => 1"),
        (
            "Option<u64>",
            "Some(..=0x7fff_ffff_ffff_ffff) => 1, Some(0x8000_0000_0000_0000..) | None => 1",
        ),
        ("Result<i8,u8>", "Ok(-128..0) => 1, Ok(0..=127) => 1, Err(0..=255) => 1"),
        ("Poll<u8>", "Poll::Ready(..10 | 9..) => 1, Poll::Pending => 1"),
    ] {
        assert_eq!(check(input, arms), Status::Proved, "{input} {arms}");
    }
    for (input, arms) in [
        ("Option<u8>", "Some(..128) | Some(129..) => 1, None => 1"),
        ("Option<u8>", "Some(0 | 1 | 2) => 1, Some(3..) if true => 1, None => 1"),
        ("Option<u8>", "Some(1..1) => 1, _ => 1"),
        ("Option<u8>", "Some(3..=2) => 1, _ => 1"),
        ("Option<u8>", "Some(true) => 1, _ => 1"),
        ("Option<u8>", "Some(1u16) => 1, _ => 1"),
        ("Option<u8>", "Some(x @ 1 | 2) => 1, _ => 1"),
        ("Option<u8>", "Some(x) | None => 1"),
        ("Option<u8>", "Some(x @) => 1, _ => 1"),
        ("Option<u8>", "Some(&_) => 1, _ => 1"),
        ("Option<u8>", "Some(Ok(1)) => 1, _ => 1"),
        ("Option<i64>", "Some(..=-2) => 1, Some(0..) | None => 1"),
        ("Result<i8,u8>", "Ok(..=-1) => 1, Err(0..) => 1"),
        ("Result<i8,u8>", "Ok(_) => 1, Err(..255) => 1"),
        ("Result<u32,u32>", "Ok(..42) => 1, Err(42..) => 1"),
        ("Poll<u8>", "Poll::Ready(0..=255) => 1"),
        ("Poll<u8>", "Some(0..=255) | Poll::Pending => 1"),
    ] {
        let r = check(input, arms);
        assert!(matches!(r, Status::Unsupported(_)), "{input} {arms}: {r:?}");
    }
}

#[test]
fn tagged_patterns_validate_sparse_discriminants_and_unicode_scalars() {
    let one = &[1, 0x20, 0x70, 0x47];
    let src = r#"
        use core::cmp::Ordering::{Less, Equal, Greater};
        #[no_mangle] fn f(a:i32,b:i32)->u32 {
            match a.partial_cmp(&b) { Some(Less | Greater) => 1, Some(Equal) | None => 1 }
        }"#;
    assert_eq!(status(src, one), Status::Proved);
    for changed in [
        src.replace("Less | Greater", "Less | Less"),
        src.replace(" | None", ""),
        src.replace("Some(Equal) | None", "Some(Equal) if true => 1, None"),
        src.replace("Some(Equal)", "Some(0)"),
        src.replace("Less | Greater", "Less..=Greater"),
    ] {
        let r = status(&changed, one);
        assert!(matches!(r, Status::Unsupported(_)), "{changed}: {r:?}");
    }
    let chars = r#"#[no_mangle] fn f(c:char)->u32 {
        match Some(c) { Some(..='\u{d7ff}') => 1, Some('\u{e000}'..) => 1, None => 1 }
    }"#;
    assert_eq!(status(chars, one), Status::Proved);
    assert!(matches!(
        status(&chars.replace("e000", "e001"), one),
        Status::Unsupported(_)
    ));
}

#[test]
fn char_variants_use_only_the_declared_empty_word() {
    let minus_one = [1, 0x20, 0x40, 0x42, 0x70, 0x47]; // movs r0,#1 ; rsbs r0,r0,#0 ; bx lr
    let limit = [17, 0x20, 0, 4, 0x70, 0x47]; // movs r0,#17 ; lsls r0,r0,#16 ; bx lr
    for (empty, yes, no) in [("0x110000", limit, minus_one), ("0xffffffff", minus_one, limit)] {
        let mut opts = cverif::c::Options::default();
        assert!(opts.rust.set_char_empty("0x10ffff").is_err());
        assert!(opts.rust.set_char_empty("0xd800").is_err());
        opts.rust.set_char_empty(empty).unwrap();
        assert!(opts.rust.set_char_empty(empty).is_err());
        let check = |signature: &str, code: &[u8]| {
            let src = format!("use core::task::Poll; #[no_mangle] fn f{signature}");
            let p = cverif::c::parse_text("tagged.rs", &src, &opts).unwrap();
            let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
            verify(&p, &image, &Default::default()).funcs.remove(0)
        };
        for (ty, unit) in [
            ("Option<char>", "None"),
            ("Result<char,()>", "Err(())"),
            ("Result<(),char>", "Ok(())"),
            ("Poll<char>", "Poll::Pending"),
        ] {
            let sig = format!("()->{ty}{{{unit}}}");
            let f = check(&sig, &yes);
            assert_eq!(f.status, Status::Proved, "{sig} {f:?}");
            assert!(f.assumes.iter().any(|s| s.contains(empty)), "{f:?}");
            assert!(matches!(check(&sig, &no).status, Status::Mismatch(_)), "{sig}");
            let id = format!("(x:{ty})->{ty}{{x}}");
            assert_eq!(check(&id, &[0x70, 0x47]).status, Status::Proved);
        }
        // Surrogates never occur as live characters. Both a present NUL
        // and the empty word must remain possible on entry.
        let zero = &[0, 0x20, 0x70, 0x47];
        let sig = "(x:Option<char>)->bool{match x {Some(c)=>c as u32 == 55296, None=>false}}";
        assert_eq!(check(sig, zero).status, Status::Proved);
        for changed in [sig.replace("55296", "0"), sig.replace("false", "true")] {
            assert!(matches!(check(&changed, zero).status, Status::Mismatch(_)));
        }
        // An unrestricted u32 input to from_u32 can be a surrogate.
        let sig = "(x:u32)->Option<char>{char::from_u32(x)}";
        assert!(matches!(check(sig, &[0x70, 0x47]).status, Status::Mismatch(_)));
    }
}

#[test]
fn char_variant_input_domains_have_distinct_cache_entries() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rust-char-cache-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    let mut opts = cverif::verify::Options::default();
    opts.cache = Some(dir);
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let src = "#[no_mangle] fn f(x:Option<char>)->Option<char>{x}";
    for word in ["0xffffffff", "0x110000"] {
        let mut input = cverif::c::Options::default();
        input.rust.set_char_empty(word).unwrap();
        let p = cverif::c::parse_text("app.rs", src, &input).unwrap();
        for cached in [false, true] {
            let f = verify(&p, &image, &opts).funcs.remove(0);
            assert_eq!(f.status, Status::Proved, "{f:?}");
            assert_eq!(f.cached, cached, "{f:?}");
            assert!(f.assumes.iter().any(|s| s.contains(word)), "{f:?}");
        }
    }
}

fn probe_empty_variant(tag: &str, ty: &str) -> Option<String> {
    probe_variant(tag, &format!("#[no_mangle] pub fn missing()->Option<{ty}>{{ None }}"))
}

fn probe_variant(tag: &str, src: &str) -> Option<String> {
    use std::{path::Path, process::Command};
    let target = "thumbv7em-none-eabi";
    let libs = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libs.stdout).trim()).is_dir() {
        return None;
    }
    // Obtain the build fact from a separate crate compiled with the same
    // toolchain. The object being verified never determines its own ABI.
    let probe = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("empty_{tag}_{}.rs", std::process::id()));
    std::fs::write(&probe, format!("#![no_std]\n{src}")).unwrap();
    let out = Command::new("rustc")
        .args([
            "--target",
            target,
            "--crate-type=lib",
            "--emit=llvm-ir",
            "-O",
            "-o",
            "-",
        ])
        .arg(&probe)
        .output()
        .unwrap();
    std::fs::remove_file(probe).unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Some(String::from_utf8(out.stdout).unwrap())
}

#[test]
fn rustc_character_variants_from_an_independent_layout_probe() {
    let Some(ir) = probe_empty_variant("char", "char") else {
        return;
    };
    let word = match ir.lines().find_map(|line| line.trim().strip_prefix("ret i32 ")) {
        Some("1114112") => "0x110000",
        Some("-1") => "0xffffffff",
        other => panic!("unknown Option<char> encoding {other:?}"),
    };
    let mut opts = cverif::c::Options::default();
    opts.rust.set_char_empty(word).unwrap();
    let changed = include_str!("corpus/rust_char_variants.rs")
        .replace("from_u32(n)", "from_u32(n ^ 1)")
        .replace("unwrap_or('A')", "unwrap_or('B')")
        .replace("if b {", "if !b {")
        .replace("x.err()", "None")
        .replace("=> 41", "=> 42")
        .replace("^ 32", "^ 33")
        .replace("^ 7", "^ 8")
        .replace("c != 'z'", "c == 'z'");
    let p = cverif::c::parse_text("changed.rs", &changed, &opts).unwrap();
    rust_source::check_fixture_configured("rust_char_variants", 10, &opts, |image| {
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 10);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn rustc_fieldless_variants_from_an_independent_layout_probe() {
    let Some(ir) = probe_empty_variant("ordering", "core::cmp::Ordering") else {
        return;
    };
    let byte = match ir.lines().find_map(|line| line.trim().strip_prefix("ret i8 ")) {
        Some("-2") => "0xfe",
        Some("2") => "0x2",
        other => panic!("unknown Option<Ordering> encoding {other:?}"),
    };
    let mut opts = cverif::c::Options::default();
    opts.rust
        .add_enum_empty(&format!("core::cmp::Ordering={byte}"))
        .unwrap();
    opts.rust.add_enum_empty("rust_enum_niches::Code=0").unwrap();
    let changed = include_str!("corpus/rust_enum_niches.rs")
        .replacen("    None", "    Some(Ordering::Less)", 1)
        .replace("x.is_some()", "x.is_none()")
        .replace("unwrap_or(Ordering::Greater)", "unwrap_or(Ordering::Equal)")
        .replace("Some(x)", "Some(x.reverse())")
        .replace("unwrap_or(Code::Invalid)", "unwrap_or(Code::Stop)")
        .replace("=> 82", "=> 83")
        .replace("unwrap_or(Code::Start)", "unwrap_or(Code::Invalid)")
        .replace("unwrap_or(Code::Stop)", "unwrap_or(Code::Start)")
        .replace("if b {", "if !b {")
        .replace("None => 13", "None => 12")
        .replace("Ok(Code::Invalid) => 22", "Ok(Code::Invalid) => 21")
        .replace("Err(Code::Stop) => 33", "Err(Code::Stop) => 32")
        .replace("Poll::Pending => 43", "Poll::Pending => 41");
    let p = cverif::c::parse_text("rust_enum_niches.rs", &changed, &opts).unwrap();
    rust_source::check_fixture_configured("rust_enum_niches", 15, &opts, |image| {
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 15);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn rustc_qualified_option_enum_conversions() {
    let Some(ir) = probe_variant(
        "mode",
        "#[repr(i32)] pub enum Mode { Slow = 0, Fast = 1 }
         #[no_mangle] pub fn missing()->Option<Mode> { None }",
    ) else {
        return;
    };
    let word = ir
        .lines()
        .find_map(|line| line.trim().strip_prefix("ret i32 "))
        .unwrap()
        .parse::<i32>()
        .unwrap() as u32;
    let mut opts = cverif::c::Options::default();
    opts.rust
        .add_enum_empty(&format!("rust_qualified_option::Mode={word}"))
        .unwrap();
    let source = include_str!("corpus/rust_qualified_option.rs");
    let unknown_layout = cverif::rust::parse_text("rust_qualified_option.rs", source).unwrap();
    let changed = source
        .replace("Some(Mode::Fast)", "Some(Mode::Slow)")
        .replace("Some(Self::Slow)", "Some(Self::Fast)")
        .replace("=> 99", "=> 98");
    let wrong = cverif::c::parse_text("rust_qualified_option.rs", &changed, &opts).unwrap();
    rust_source::check_fixture_configured("rust_qualified_option", 3, &opts, |image| {
        let unknown = verify(&unknown_layout, image, &Default::default());
        let changed = verify(&wrong, image, &Default::default());
        assert_eq!(unknown.funcs.len(), 3);
        assert_eq!(changed.funcs.len(), 3);
        for f in unknown.funcs {
            assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
        }
        for f in changed.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn qualified_option_paths_must_resolve_to_the_library() {
    let none = [0, 0x20, 0x70, 0x47];
    for root in ["core", "std"] {
        let path = format!("::{root}::option::Option");
        let src = format!("#[no_mangle] fn f()->{path}<u32>{{{path}::None}}");
        assert_eq!(status(&src, &none), Status::Proved);
        assert_eq!(
            status(&format!("struct Option; struct None; {src}"), &none),
            Status::Proved
        );
        let nonzero = format!(
            r#"#[no_mangle] extern "C" fn f(x: {path}<core::num::NonZero<u32>>)->{path}<core::num::NonZero<u32>>{{x}}"#
        );
        assert_eq!(status(&nonzero, &[0x70, 0x47]), Status::Proved);
        for changed in [
            format!("mod {root} {{}} {src}"),
            format!("use other as {root}; {src}"),
            src.replace(&path, &format!("::other{path}")),
            src.replace(&format!("{path}::None"), "::other::option::Option::None"),
            src.replace("fn f", "extern \"C\" fn f"),
        ] {
            assert!(matches!(status(&changed, &none), Status::Unsupported(_)), "{changed}");
        }
    }
}

#[test]
fn rustc_qualified_result_constructors_and_patterns() {
    let wrong = include_str!("corpus/rust_qualified_result.rs")
        .replace("Err(value),", "Err(value ^ 2),")
        .replace("code as u32 ^ 42", "code as u32 ^ 43")
        .replace("Ok(7)", "Ok(9)")
        .replace("value? ^ 5", "value? ^ 4")
        .replace("code ^ 6", "code ^ 7")
        .replace("e ^ 15", "e ^ 16");
    let p = cverif::rust::parse_text("rust_qualified_result.rs", &wrong).unwrap();
    rust_source::check_fixture_with("rust_qualified_result", 6, |image| {
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 6);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn qualified_results_require_the_standard_owner_and_supported_layout() {
    let ok = [0, 0x20, 7, 0x21, 0x70, 0x47];
    for root in ["core", "std"] {
        let path = format!("::{root}::result::Result");
        let src = format!("#[no_mangle] fn f()->{path}<u32,u32>{{{path}::Ok(7)}}");
        assert_eq!(status(&src, &ok), Status::Proved);
        assert_eq!(status(&format!("struct Ok; struct Result; {src}"), &ok), Status::Proved);
        assert!(matches!(
            status(&src.replace("::Ok(", "::Err("), &ok),
            Status::Mismatch(_)
        ));
        for changed in [
            format!("mod {root} {{}} {src}"),
            format!("use other as {root}; {src}"),
            src.replace(&path, &format!("::other{path}")),
            src.replace(&format!("{path}::Ok"), "::foreign::result::Result::Ok"),
            src.replace("fn f", "extern \"C\" fn f"),
            src.replace("u32,u32", "u32,[u8; 3]"),
        ] {
            assert!(matches!(status(&changed, &ok), Status::Unsupported(_)), "{changed}");
        }
    }
    let shadow = r#"
        mod Result {
            pub fn Ok(x:u32) -> ::core::result::Result<u32,u32> { Err(x) }
        }
        #[no_mangle] fn f()->::core::result::Result<u32,u32> { Result::Ok(7) }
    "#;
    assert!(matches!(status(shadow, &ok), Status::Mismatch(_)));
}

#[test]
fn qualified_variants_need_a_binding_through_an_explicit_module() {
    let ok = [0, 0x20, 7, 0x21, 0x70, 0x47];
    let some = [1, 0x20, 7, 0x21, 0x70, 0x47];
    for (ty, variant, code) in [
        ("result::Result<u32,u32>", "result::Result::Ok", ok),
        ("option::Option<u32>", "option::Option::Some", some),
    ] {
        let src = format!("#[no_mangle] pub fn f()->core::{ty} {{core::{variant}(7)}}");
        assert_eq!(status(&format!("mod child {{ {src} }}"), &code), Status::Proved);
        let through_alias = format!("mod child {{ pub use core::{variant} as Build; }} {src}")
            .replace(&format!("{{core::{variant}(7)}}"), "{child::Build(7)}");
        assert_eq!(status(&through_alias, &code), Status::Proved);
        let explicit = src.replace("core::", "other::core::");
        for item in ["pub extern crate core;", "pub use core;"] {
            let source = format!("mod other {{ {item} }} {explicit}");
            assert_eq!(status(&source, &code), Status::Proved, "{source}");
        }
        for root in ["core", "std"] {
            let source = format!("mod other {{}} {src}").replace("core::", &format!("{root}::"));
            let local = if root == "core" { "std" } else { "core" };
            for invalid in [
                format!("mod {local} {{}} {src}").replace("core::", &format!("{local}::{root}::")),
                source.replacen(&format!("{root}::"), &format!("other::{root}::"), 1),
                source.replace(&format!("{root}::"), &format!("crate::{root}::")),
                source.replace(
                    &format!("{root}::{variant}"),
                    &format!("crate::other::{root}::{variant}"),
                ),
                format!(
                    "mod other {{}} use other::{root}::{variant} as Build; #[no_mangle] fn f()->{root}::{ty} {{Build(7)}}"
                ),
            ] {
                assert!(matches!(status(&invalid, &code), Status::Unsupported(_)), "{invalid}");
            }
        }
    }
}

#[test]
fn qualified_core_through_the_root_respects_the_edition() {
    let src = "#![no_std] #[unsafe(no_mangle)] pub fn f()->crate::core::option::Option<u32> {None}";
    let image = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for year in ["2015", "2024"] {
        let mut opts = cverif::c::Options::default();
        opts.rust.set_edition(year).unwrap();
        let p = cverif::c::parse_text("root.rs", src, &opts).unwrap();
        let f = verify(&p, &image, &Default::default()).funcs.remove(0);
        if year == "2015" {
            assert_eq!(f.status, Status::Proved);
        } else {
            assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
        }
    }
}

#[test]
fn fieldless_empty_patterns_are_build_facts() {
    let mut opts = cverif::c::Options::default();
    for fact in [
        "E=2",
        "t::E",
        "t::E=-1",
        "a::::b=2",
        "a::B=0x",
        "a::B=0x10000000000000000",
    ] {
        assert!(opts.rust.add_enum_empty(fact).is_err(), "{fact}");
    }
    let source = "#[repr(i8)] enum E { A=-1, B=4 } type Alias=E; #[no_mangle] fn f()->Option<E>{None}";
    assert!(matches!(status(source, &[2, 0x20, 0x70, 0x47]), Status::Unsupported(_)));
    for fact in [
        "t::E=255",
        "t::E=4",
        "t::E=256",
        "t::Alias=2",
        "missing::E=2",
        "t::Missing=2",
    ] {
        let mut input = opts.clone();
        input.rust.add_enum_empty(fact).unwrap();
        assert!(cverif::c::parse_text("t.rs", source, &input).is_err(), "{fact}");
    }
    // The empty encoding 2 also occurs for Option<bool>. Neither 4 nor
    // -1 is a valid bool, and both must still be possible for Some(E).
    opts.rust.add_enum_empty("t::E=2").unwrap();
    assert!(opts.rust.add_enum_empty("t::E=0").is_err());
    let check = |src: &str, immediate| {
        let p = cverif::c::parse_text("t.rs", src, &opts).unwrap();
        let i = Image::from_raw(&[immediate, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &i, &Default::default()).funcs.remove(0)
    };
    let f = check(source, 2);
    assert_eq!(f.status, Status::Proved, "{f:?}");
    assert!(
        f.assumes.iter().any(|s| s.contains("t::E") && s.contains("0x2")),
        "{f:?}"
    );
    assert!(!f.assumes.iter().any(|s| s.contains("bool")), "{f:?}");
    assert!(matches!(check(source, 4).status, Status::Mismatch(_)));
    let code = source.replace(
        "()->Option<E>{None}",
        "(v:Option<E>)->bool{match v{Some(x)=>x as i8 == 3,None=>false}}",
    );
    assert_eq!(check(&code, 0).status, Status::Proved);
    for changed in [
        code.replace("== 3", "== -1"),
        code.replace("== 3", "== 4"),
        code.replace("false", "true"),
    ] {
        assert!(matches!(check(&changed, 0).status, Status::Mismatch(_)), "{changed}");
    }
}

#[test]
fn ordering_storage_preserves_inputs_and_separates_cached_proofs() {
    let dir =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rust-order-cache-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    let mut opts = cverif::verify::Options::default();
    opts.cache = Some(dir);
    let passthrough = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let two = Image::from_raw(&[2, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for word in ["0x2", "0xfe"] {
        let mut input = cverif::c::Options::default();
        input
            .rust
            .add_enum_empty(&format!("core::cmp::Ordering={word}"))
            .unwrap();
        let parse = |sig| {
            let src = format!("use core::cmp::Ordering; #[no_mangle] fn f{sig}");
            cverif::c::parse_text("app.rs", &src, &input).unwrap()
        };
        let p = parse("(x:Option<Ordering>)->Option<Ordering>{x}");
        for cached in [false, true] {
            let f = verify(&p, &passthrough, &opts).funcs.remove(0);
            assert_eq!(f.status, Status::Proved, "{f:?}");
            assert_eq!(f.cached, cached, "{f:?}");
            assert!(
                f.assumes
                    .iter()
                    .any(|s| s.contains("core::cmp::Ordering") && s.contains(word)),
                "{f:?}"
            );
        }
        let p = parse("()->Option<Ordering>{None}");
        let f = verify(&p, &two, &opts).funcs.remove(0);
        if word == "0x2" {
            assert_eq!(f.status, Status::Proved, "{f:?}");
        } else {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    }
}

#[test]
fn rustc_result_with_character_error() {
    let Some(ir) = probe_variant(
        "char_result",
        "pub enum E{Bad{c:char,i:usize},Empty,Long}
         #[no_mangle] pub fn success(c:u8)->Result<u8,E>{Ok(c)}",
    ) else {
        return;
    };
    let word = if ir.contains("store i32 1114114,") {
        "0x110002"
    } else {
        assert!(ir.contains("store i32 -1,"), "{ir}");
        "0xffffffff"
    };
    let mut opts = cverif::c::Options::default();
    opts.rust
        .add_layout(&format!("Result<u8,rust_char_result::errors::Error> ok={word}"))
        .unwrap();
    let changed = include_str!("corpus/rust_char_result.rs")
        .replace("b'a' + 10", "b'a' + 11")
        .replace("Err(Error::Empty)", "Ok(1)")
        .replace("Err(Error::TooLong)", "Err(Error::Empty)")
        .replace("Invalid { c, index })", "Invalid { c, index: index ^ 1 })")
        .replace("=> 42,", "=> 43,")
        .replace("x? ^ 7", "x? ^ 8")
        .replace("x.is_err()", "x.is_ok()");
    let p = cverif::c::parse_text("rust_char_result.rs", &changed, &opts).unwrap();
    rust_source::check_fixture_configured("rust_char_result", 7, &opts, |image| {
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 7);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
            assert!(f.assumes.iter().any(|s| s.contains(word)), "{f:?}");
        }
    });
}

const INDEX_ERROR: &str = "enum E{Bad(char,usize),Empty,Long}";

fn char_result_options() -> cverif::c::Options {
    let mut options = cverif::c::Options::default();
    options.rust.add_layout("Result<u8,app::E> ok=0x110002").unwrap();
    options
}

fn char_result_status(src: &str, code: &[u8]) -> Status {
    let src = format!("{INDEX_ERROR} #[no_mangle] fn f{src}");
    let p = cverif::c::parse_text("app.rs", &src, &char_result_options()).unwrap();
    let mut image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    verify(&p, &image, &Default::default()).funcs.remove(0).status
}

#[test]
fn result_layout_checks_only_live_fields() {
    // Store the entire r1 at offset 4. Its upper 24 bits are unspecified.
    // Set the tag to 0x110002, change it to each unit error, then damage
    // only the success payload.
    let success = "(x:u8)->Result<u8,E>{Ok(x)}";
    let mut code = [2, 0x22, 0x41, 0x60, 0xc0, 0xf2, 0x11, 2, 2, 0x60, 0x70, 0x47];
    assert_eq!(char_result_status(success, &code), Status::Proved);
    for (tag, err) in [(0, "Empty"), (1, "Long")] {
        code[0] = tag;
        assert!(matches!(char_result_status(success, &code), Status::Mismatch(_)));
        assert_eq!(
            char_result_status(&format!("(x:u8)->Result<u8,E>{{Err(E::{err})}}"), &code),
            Status::Proved
        );
    }
    code[0] = 2;
    code[2] = 0x42; // str r2,[r0,#4]
    assert!(matches!(char_result_status(success, &code), Status::Mismatch(_)));
    // str r1,[r0]; str r2,[r0,#4]. Both error fields are observable.
    let data = "(c:char,i:usize)->Result<u8,E>{Err(E::Bad(c,i))}";
    let mut code = [1, 0x60, 0x42, 0x60, 0x70, 0x47];
    assert_eq!(char_result_status(data, &code), Status::Proved);
    code[2] = 0x41;
    assert!(matches!(char_result_status(data, &code), Status::Mismatch(_)));
    code[2] = 0x42;
    code[0] = 2;
    assert!(matches!(char_result_status(data, &code), Status::Mismatch(_)));
}

#[test]
fn result_inputs_exclude_surrogates_and_undeclared_tags() {
    // Return one if and only if the first word equals the literal.
    let mut code = vec![
        1, 0x68, 3, 0x4a, 0, 0x20, 0x91, 0x42, 8, 0xbf, 1, 0x20, 0x70, 0x47, 0, 0,
    ];
    for (word, valid) in [
        (0xd7ff_u32, true),
        (0xd800, false),
        (0xdfff, false),
        (0xe000, true),
        (0x10ffff, true),
        (0x110000, true),
        (0x110001, true),
        (0x110002, true),
        (0x110003, false),
        (u32::MAX, false),
    ] {
        code.truncate(16);
        code.extend(word.to_le_bytes());
        let status = char_result_status("(x:Result<u8,E>)->u32{0}", &code);
        if valid {
            assert!(matches!(status, Status::Mismatch(_)), "{word:#x}: {status:?}");
        } else {
            assert_eq!(status, Status::Proved, "{word:#x}");
        }
    }
}

#[test]
fn result_layout_needs_the_exact_unrepresented_error() {
    let mut opts = char_result_options();
    for invalid in [
        "Result<u8,app::E> ok=0xffffffff",
        "Result<u8,E> ok=0x110002",
        "Result<u8,app::Other> ok=0x110001",
        "Result<u8,app::Other> ok=0x110002 extra",
        "Result<u16,app::Other> ok=0x110002",
    ] {
        assert!(opts.rust.add_layout(invalid).is_err(), "{invalid}");
    }
    for source in [
        "enum E{Bad(u32,usize),Empty,Long}",
        "enum E{Bad(char,usize),Empty}",
        "enum E{Bad(char,usize),Empty,Long(u8)}",
        "enum E{Empty,Bad(char,usize),Long}",
        "#[repr(u8)] enum E{Bad(char,usize),Empty,Long}",
        "#[repr(C)] enum E{Bad(char,usize),Empty,Long}",
        "enum Other{Bad(char,usize),Empty,Long} type E=Other;",
        "mod m {enum E{Bad(char,usize),Empty,Long}}",
    ] {
        assert!(cverif::c::parse_text("app.rs", source, &opts).is_err(), "{source}");
    }
    let src = format!("{INDEX_ERROR} #[no_mangle] fn f()->Result<u8,E>{{Ok(7)}}");
    assert!(matches!(status(&src, &[0x70, 0x47]), Status::Unsupported(_)));
    for sig in [
        "fn f(x:E)->E{x}",
        "fn f()->Result<u16,E>{Ok(0)}",
        "fn f(x:&Result<u8,E>)->u8{1}",
    ] {
        let p = cverif::c::parse_text("app.rs", &format!("{INDEX_ERROR} #[no_mangle] {sig}"), &opts).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{sig}");
    }
}

#[test]
fn result_layout_applies_to_one_cargo_crate() {
    use std::{fs, path::Path};
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("result-layout-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let app = dir.join("app.rs");
    let extra = dir.join("extra.rs");
    fs::write(
        &app,
        format!("{INDEX_ERROR} #[no_mangle] fn f()->Result<u8,E>{{Ok(7)}}"),
    )
    .unwrap();
    fs::write(&extra, "unknown!();").unwrap();
    let mut messages = String::new();
    for (name, src) in [("app", &app), ("extra", &extra)] {
        let path = src.display().to_string().replace('\\', "\\\\");
        messages.push_str(&format!(r#"{{"reason":"compiler-artifact","package_id":"{name}","target":{{"kind":["lib"],"name":"{name}","src_path":"{path}"}},"features":[],"profile":{{"test":false,"debug_assertions":false,"overflow_checks":false}}}}
"#));
    }
    let mut opts = char_result_options();
    let paths = [extra.clone(), app];
    for late in [true, false] {
        let base = if late { Default::default() } else { opts.rust.clone() };
        opts.rust_targets = cverif::rust::project::parse(&messages, &base, None).unwrap();
        let (p, skipped) = cverif::c::parse_files_lenient(&paths, &opts).unwrap();
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].0, extra);
        assert!(p.funcs[0].unsupported.is_none());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rustc_unit_result_with_character_error() {
    let Some(ir) = probe_variant(
        "unit_result",
        "pub enum E{Bad(char,usize),Empty,Long}
        #[no_mangle] pub fn success()->Result<(),E>{Ok(())}",
    ) else {
        return;
    };
    let word = if ir.contains("ret { i32, i32 } { i32 1114114,") {
        "0x110002"
    } else {
        assert!(ir.contains("ret { i32, i32 } { i32 -1,"), "{ir}");
        "0xffffffff"
    };
    let mut opts = cverif::c::Options::default();
    opts.rust
        .add_layout(&format!("Result<(),rust_unit_result::Fault> ok={word}"))
        .unwrap();
    let changed = include_str!("corpus/rust_unit_result.rs")
        .replacen("    Ok(())", "    Err(Fault::Long)", 1)
        .replace("if long", "if !long")
        .replace("Err(Fault::Bad(c, i))", "Err(Fault::Bad(c, i ^ 1))")
        .replace("Ok(()) => 3,", "Ok(()) => 4,")
        .replace("x.is_err()", "x.is_ok()");
    let p = cverif::c::parse_text("rust_unit_result.rs", &changed, &opts).unwrap();
    rust_source::check_fixture_configured("rust_unit_result", 5, &opts, |image| {
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 5);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
            assert!(f.assumes.iter().any(|s| s.contains(word)), "{f:?}");
        }
    });
}

#[test]
fn result_layout_keeps_unit_and_byte_success_distinct() {
    let mut opts = char_result_options();
    let src = format!("{INDEX_ERROR} #[no_mangle] fn f()->Result<(),E>{{Ok(())}}");
    let run = |opts: &cverif::c::Options| {
        let p = cverif::c::parse_text("app.rs", &src, opts).unwrap();
        // movs r0,#0; mvns r0,r0; movs r1,#20; bx lr
        let img = Image::from_raw(&[0, 0x20, 0xc0, 0x43, 20, 0x21, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &img, &Default::default()).funcs.remove(0).status
    };
    assert!(matches!(run(&opts), Status::Unsupported(_)));
    opts.rust.add_layout("Result<(),app::E> ok=0xffffffff").unwrap();
    assert_eq!(run(&opts), Status::Proved);
    assert!(opts.rust.add_layout("Result<(),app::E> ok=0x110002").is_err());
    let mut wrong = char_result_options();
    wrong.rust.add_layout("Result<(),app::E> ok=0x110002").unwrap();
    assert!(matches!(run(&wrong), Status::Mismatch(_)));
}
