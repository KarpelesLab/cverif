use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_option_and_result_callbacks() {
    rust_source::check_fixture("rust_combinators", 25);
}

fn check(body: &str) -> Status {
    check_with_items("", body)
}

fn check_with_items(items: &str, body: &str) -> Status {
    let src = format!("{items} #[no_mangle] pub fn f(mut x:u32)->u32 {{ {body} }}");
    let p = cverif::rust::parse_text("callbacks.rs", &src).unwrap();
    let i = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn execute_only_the_selected_callback() {
    let body = "let r: Result<u32,u32> = Ok(x); r.map_or_else(|e| 1 / e, |n| n)";
    assert_eq!(check(body), Status::Proved);
    assert!(matches!(
        check(&body.replace("Ok(x)", "Err(x)")),
        Status::Unsupported(_)
    ));
    assert!(matches!(
        check(&body.replace("|n| n", "|n| n ^ 1")),
        Status::Mismatch(_)
    ));
    let body = "let r: Result<u32,u32> = Ok(x); r.map_err(|e| { x ^= e; e }); x";
    assert_eq!(check(body), Status::Proved);
    assert!(matches!(check(&body.replace("Ok(x)", "Err(x)")), Status::Mismatch(_)));
}

#[test]
fn eager_defaults_precede_move_capture() {
    let body = "Some(7u32).map_or({ x ^= 7; x }, move |n| n ^ x)";
    assert_eq!(check(body), Status::Proved);
    assert!(matches!(check(&body.replace("x ^= 7", "x ^= 8")), Status::Mismatch(_)));
    assert!(matches!(check("Some(x).map_or(7/x, |v| v)"), Status::Unsupported(_)));
    assert_eq!(check("Some(x).map_or_else(|| 7/x, |v| v)"), Status::Proved);
}

#[test]
fn messages_run_after_the_receiver_even_on_success() {
    let body = r#"let y = {x ^= 5; Some(x)}.expect({ x = x.wrapping_add(1); "present" });
                  y ^ 5 ^ (x ^ y.wrapping_add(1))"#;
    assert_eq!(check(body), Status::Proved);
    assert!(matches!(
        check(&body.replacen("add(1)", "add(2)", 1)),
        Status::Mismatch(_)
    ));
    for (receiver, method, other) in [
        ("let a:Option<u32> = Some(x);", "expect", "None"),
        ("let a:Result<u32,u32> = Ok(x);", "expect", "Err(x)"),
        ("let a:Result<u32,u32> = Err(x);", "expect_err", "Ok(x)"),
    ] {
        let body = format!(r#"{receiver} a.{method}("message")"#);
        assert_eq!(check(&body), Status::Proved);
        let failure = format!(
            "{} = {other}; a.{method}(\"message\")",
            receiver.split_once(" = ").unwrap().0
        );
        assert!(matches!(check(&failure), Status::Unsupported(ref msg) if msg.contains("may panic")));
        let division = body.replace("\"message\"", "{ x = 1 / x; \"message\" }");
        assert!(matches!(check(&division), Status::Unsupported(_)));
    }
}

#[test]
fn boolean_options_distinguish_values_from_callbacks() {
    assert_eq!(check("false.then(|| 1 / x).unwrap_or(x)"), Status::Proved);
    assert!(matches!(
        check("false.then_some(1 / x).unwrap_or(x)"),
        Status::Unsupported(_)
    ));
    let body = "let a = {x ^= 3; true}.then(move || x ^ 3); a.unwrap()";
    assert_eq!(check(body), Status::Proved);
    assert!(matches!(check(&body.replace("x ^= 3", "x ^= 4")), Status::Mismatch(_)));
    assert_eq!(check("Some(x).or_else(|| Some(1 / x)).unwrap()"), Status::Proved);
    assert!(matches!(
        check("false.then_some(x).or_else(|| Some(1 / x)).unwrap()"),
        Status::Unsupported(_)
    ));
    assert_eq!(
        check("let a:Option<u32> = false.then_some({ x ^= 1; 3 }); a.unwrap_or(x ^ 1)"),
        Status::Proved
    );
}

#[test]
fn eager_and_lazy_errors_preserve_order_and_panic_paths() {
    let eager = "Some(x).ok_or({ x ^= 3; () }).unwrap()";
    assert_eq!(check(eager), Status::Proved);
    let effect = "let _ = Some(x).ok_or({ x ^= 3; () }); x ^ 3";
    assert_eq!(check(effect), Status::Proved);
    assert!(matches!(
        check(&effect.replace("ok_or(", "ok_or_else(|| ")),
        Status::Mismatch(_)
    ));
    let fallback = "Some(x).ok_or_else(|| 1/x).unwrap()";
    assert_eq!(check(fallback), Status::Proved);
    assert!(matches!(
        check(&fallback.replace("ok_or_else(|| ", "ok_or(")),
        Status::Unsupported(_)
    ));
    let missing = "false.then_some(1u32).ok_or_else(|| x).unwrap_err()";
    assert_eq!(check(missing), Status::Proved);
    assert!(matches!(
        check(&missing.replace("|| x", "|| x ^ 1")),
        Status::Mismatch(_)
    ));
}

#[test]
fn rustc_eager_combinators_and_borrowed_callbacks() {
    rust_source::check_fixture_with("rust_eager", 15, |image| {
        let source = include_str!("corpus/rust_eager.rs");
        check_mutations(
            image,
            source,
            &[
                ("either", "a.or(b)", "a.xor(b)"),
                ("both", "a.and(b)", "a.and(b.map(|v| v ^ 1))"),
                ("exclusive", "a.xor(b)", "a.or(b)"),
                ("xor_niche", "a.xor(b)", "a.and(b)"),
                ("and_unit", "a.and(b)", "b"),
                ("or_default", "Some(7)", "Some(6)"),
                ("any_result", "x.or(y)", "y"),
                ("second", "x.and(y)", "y"),
                ("constant", "7i32", "8i32"),
                ("other", "8u32", "9u32"),
                ("ordered", "*p += 5", "*p += 4"),
                ("inspect", "|n| *p = *n", "|n| *p = *n ^ 1"),
                ("select", "n > limit", "n >= limit"),
                ("check", "*p = *err", "*p = *err ^ 1"),
                ("pass", "|&n| *p = n", "|&n| *p = n ^ 1"),
            ],
        );
    });
}

#[test]
fn eager_arguments_run_even_when_discarded() {
    for body in [
        "let _ = Some(7u32).or({x ^= 3; None}); x ^ 3",
        "let a:Option<u32> = None; let _ = a.and(Some({x ^= 3; x})); x ^ 3",
        "let a:Result<u32,i32> = Err(7); let _ = a.and(Ok({x ^= 3; x})); x ^ 3",
        "let a:Result<u32,i32> = Ok(7); let _ = a.or(Err({x ^= 3; x})); x ^ 3",
    ] {
        assert_eq!(check(body), Status::Proved, "{body}");
        assert!(
            matches!(check(&body.replace("^= 3", "^= 5")), Status::Mismatch(_)),
            "{body}"
        );
    }
    for body in [
        "Some(x).or(Some(1/x)).unwrap()",
        "let a:Option<u32> = None; a.and(Some(1/x)).unwrap_or(x)",
        "let a:Result<u32,u32> = Ok(x); a.or(Err(1/x)).unwrap()",
        "let a:Result<u32,u32> = Err(x); a.and(Ok(1/x)).unwrap_err()",
    ] {
        assert!(
            matches!(check(body), Status::Unsupported(ref msg) if msg.contains("panic")),
            "{body}"
        );
    }
}

#[test]
fn inactive_variants_do_not_lend_their_payload() {
    for body in [
        "let a:Option<u32> = None; a.inspect(|n| x = 1 / *n); x",
        "let a:Option<u32> = None; a.filter(|&n| { x ^= 7; n > 0 }); x",
        "let a:Result<u32,u32> = Ok(0); a.inspect_err(|e| x = 1 / *e); x",
        "let a:Result<u32,u32> = Err(0); a.inspect(|n| x = 1 / *n); x",
    ] {
        assert_eq!(check(body), Status::Proved, "{body}");
    }
    for body in [
        "Some(x).or(Some(7i32)).unwrap()",
        "Some(x).xor(x).unwrap()",
        "Some(x).filter(|n| *n).unwrap()",
        "Some(x).inspect(|n| *n).unwrap()",
        "let a:Result<u32,i32> = Ok(x); let b:Result<u32,u32> = Ok(x); a.and(b).unwrap()",
        "let a:Result<i32,u32> = Err(x); let b:Result<u32,u32> = Ok(x); a.or(b).unwrap()",
    ] {
        assert!(matches!(check(body), Status::Unsupported(_)), "{body}");
    }
}

fn check_mutations(image: &Image, source: &str, changes: &[(&str, &str, &str)]) {
    for &(name, from, to) in changes {
        let changed = source.replace(from, to);
        let p = cverif::rust::parse_text("combinators.rs", &changed).unwrap();
        let mut opts = cverif::verify::Options::default();
        opts.only.push(name.into());
        let status = verify(&p, image, &opts).funcs.remove(0).status;
        assert!(matches!(status, Status::Mismatch(_)), "{name} {status:?}");
    }
}

#[test]
fn rustc_nested_and_zipped_options() {
    rust_source::check_fixture_with("rust_local_options", 9, |image| {
        let source = include_str!("corpus/rust_local_options.rs");
        check_mutations(
            image,
            source,
            &[
                ("flat", "enabled.then_some", "(!enabled).then_some"),
                ("checked", "checked_add", "checked_sub"),
                ("distinguish", "Some(None) => 7", "Some(None) => 19"),
                ("distinguish", "Some(Some(n)) => n", "Some(Some(n)) => n ^ 1"),
                ("fallback", "x.unwrap_or_default()", "x.unwrap_or(Some(false))"),
                ("niche", "b.then_some", "(!b).then_some"),
                ("pair", "(a as u32) ^ b", "(a as u32) | b"),
                ("split", "a.unwrap_or(9)", "a.unwrap_or(10)"),
                ("split", "b.unwrap_or(2)", "b.unwrap_or(3)"),
                ("tup", "Some((x, y))", "Some((x, y ^ 1))"),
                ("zipped", "*p = 9", "*p = 8"),
            ],
        );
    });
}

#[test]
fn local_option_methods_check_active_payloads_and_argument_types() {
    assert_eq!(
        check("let a:Option<u32>=None; let _=a.zip({x^=3; Some(x)}); x^3"),
        Status::Proved
    );
    assert_eq!(
        check("let a:Option<(u32,u32)>=Some((x,0)); a.unwrap().0"),
        Status::Proved
    );
    assert_eq!(
        check("let a:Option<Option<u32>>=Some(None); a.flatten().unwrap_or(x)"),
        Status::Proved
    );
    for body in [
        "let a:Option<u32>=None; let _=a.zip(Some(1/x)); x",
        "let _=Some(x).flatten(); x",
        "let _=Some(x).zip(x); x",
        "let _=Some((x,x,x)).unzip(); x",
        "let a:Option<Option<u32>>=Some(None); match a {None=>x,Some(Some(v))=>v}",
    ] {
        assert!(matches!(check(body), Status::Unsupported(_)), "{body}");
    }
}

#[test]
fn rustc_option_exchanges() {
    let changed = include_str!("corpus/rust_option_exchange.rs")
        .replace("unwrap_or(17)", "unwrap_or(16)")
        .replace("unwrap_or(31)", "unwrap_or(30)")
        .replace("slot.replace(5)", "slot.replace(6)")
        .replace("*head = 41", "*head = 40")
        .replace("split_at_checked(4)", "split_at_checked(3)");
    let p = cverif::rust::parse_text("rust_option_exchange.rs", &changed).unwrap();
    rust_source::check_fixture_with("rust_option_exchange", 5, |image| {
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 5);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{} {:?}", f.name, f.status);
        }
    });
}

#[test]
fn option_exchanges_keep_local_place_identity() {
    for body in [
        "let mut a=Some(x); (a).take().unwrap() ^ (a.is_some() as u32)",
        "let mut a=None; a.replace({ x ^= 7; x }); a.take().unwrap() ^ 7",
        "let mut a:Option<u32>=None; a.take().unwrap_or(x)",
    ] {
        assert_eq!(check(body), Status::Proved, "{body}");
    }
    for body in [
        "let a=Some(x); { a }.take(); a.unwrap()",
        "let a=Some(x); ({ a }).replace(x); a.unwrap()",
        "let mut a=Some(x); a.take(); a.unwrap()",
        "let mut a=Some(x); a.replace(3u8); x",
        "let mut a=Some(x); a.take(x); x",
        "let mut a=Some(x); a.replace(); x",
    ] {
        assert!(matches!(check(body), Status::Unsupported(_)), "{body}");
    }
}

#[test]
fn rustc_mutable_option_slots() {
    rust_source::check_fixture_with("rust_option_slot", 8, |image| {
        let source = include_str!("corpus/rust_option_slot.rs");
        check_mutations(
            image,
            source,
            &[
                ("conditional", "*n ^= 3", "*n ^= 4"),
                ("conditional", "*n < limit", "*n <= limit"),
                ("counted", "wrapping_add(1)", "wrapping_add(2)"),
                ("counted", "*n ^= 7", "*n ^= 6"),
                ("replace", "*p ^= 31", "*p ^= 32"),
                ("eager", "x ^= 37", "x ^= 38"),
                ("lazy", "x ^= 43", "x ^= 44"),
                ("defaulted", "^= 53", "^= 54"),
                ("borrowed", "*n ^= 59", "*n ^= 60"),
                ("borrowed", "unwrap_or(61)", "unwrap_or(62)"),
                ("niche", "*v = !*v", "*v = *v"),
            ],
        );
    });
}

#[test]
fn option_slot_effects_and_local_identity() {
    for body in [
        "let mut a=None; *a.insert(x)^=7; a.unwrap()^7",
        "let mut a=None; *a.get_or_insert_with(|| x)^=7; a.unwrap()^7",
        "let mut a=None; *a.get_or_insert(x)^=7; a.unwrap()^7",
        "let mut a=Some(x); a.get_or_insert_with(||1/x); a.unwrap()",
        "let mut a=Some(x); a.get_or_insert({x^=7; x}); a.unwrap()",
        "let mut a:Option<u32>=None; a.take_if(|_|1/x==0); a.unwrap_or(x)",
        "let mut a=Some(x); a.take_if(|n|{*n ^= 1; false}); a.unwrap() ^ 1",
        "let mut a=Some(x); let b=a.take_if(|n|{*n ^= 2; true}); b.unwrap() ^ 2 ^ (a.is_some() as u32)",
        "let mut a=Some(x); *a.as_mut().unwrap()^=3; *a.as_ref().unwrap()^3",
    ] {
        assert_eq!(check(body), Status::Proved, "{body}");
    }
    for body in [
        "let mut a=Some(x); a.get_or_insert(1/x); x",
        "let mut a:Option<u32>=None; a.get_or_insert_with(||1/x); x",
        "let mut a=Some(x); a.take_if(|n|1 / *n==0); x",
        "let mut a=Some(x); a.take_if(|n|*n); x",
        "let mut a=Some(x); {a}.take_if(|_|true); x",
        "let mut a=Some(x); ({a}).insert(3); x",
        "let mut a=Some(x); a.get_or_insert_with(||5u8); x",
        "let mut a=Some(x); a.insert(3u8); x",
    ] {
        assert!(matches!(check(body), Status::Unsupported(_)), "{body}");
    }
}

#[test]
fn rustc_and_then_function_items() {
    rust_source::check_fixture_with("rust_and_then_items", 3, |image| {
        let source = include_str!("corpus/rust_and_then_items.rs");
        check_mutations(
            image,
            source,
            &[
                ("peek", "self.byte ^ 3", "self.byte ^ 2"),
                ("peek", "self.byte == 0", "self.byte == 1"),
                ("pull", "wrapping_add(1)", "wrapping_add(2)"),
                ("pull", "unwrap_or(17)", "unwrap_or(18)"),
                ("read", "q.byte ^ 7", "q.byte ^ 6"),
            ],
        );
    });
}

#[test]
fn and_then_item_resolution_and_laziness() {
    let callback = "fn keep(n:u32)->Option<u32>{Some(n)}";
    let body = "Some(x).and_then(keep).unwrap_or(0)";
    assert_eq!(check_with_items(callback, body), Status::Proved);
    let shadow = format!("let keep = |v:u32| Some(v ^ 1); {body}");
    assert!(matches!(check_with_items(callback, &shadow), Status::Mismatch(_)));
    assert_eq!(
        check_with_items(callback, &shadow.replace("(keep)", "(crate::keep)")),
        Status::Proved
    );
    let alias = "mod nested { pub fn keep(n:u32)->Option<u32>{Some(n)} } use nested::keep as selected;";
    assert_eq!(
        check_with_items(alias, &body.replace("(keep)", "((selected),)")),
        Status::Proved
    );
    let divide = "fn divide(n:u32)->Option<u32>{Some(1/n)}";
    let skipped = "let a:Option<u32>=None; a.and_then(divide).unwrap_or(x)";
    assert_eq!(check_with_items(divide, skipped), Status::Proved);
    assert!(matches!(
        check_with_items(divide, &skipped.replace("None", "Some(x)")),
        Status::Unsupported(_)
    ));
    for prefix in ["let keep=x;", "const keep:u32=0;"] {
        assert!(
            matches!(
                check_with_items(callback, &format!("{prefix} {body}")),
                Status::Unsupported(_)
            ),
            "{prefix}"
        );
    }
    for item in [
        "fn keep(n:u8)->Option<u32>{Some(n as u32)}",
        "fn keep(n:u32, m:u32)->Option<u32>{Some(n)}",
        "fn keep(n:u32)->u32{n}",
        "fn keep<T>(n:T)->Option<T>{Some(n)}",
        "fn keep(n:u32)->Option<u32>{Some(unknown(n))}",
        "#[track_caller] fn keep(n:u32)->Option<u32>{Some(n)}",
    ] {
        assert!(matches!(check_with_items(item, body), Status::Unsupported(_)), "{item}");
    }
}

#[test]
fn and_then_does_not_fall_back_to_another_method() {
    let items = "#[repr(C)] struct Queue { value:u32 }
        trait Read { fn peek(&self)->Option<u32>; }
        impl Read for Queue { fn peek(&self)->Option<u32>{Some(self.value ^ 1)} }
        impl Queue { fn peek(&self)->Option<u32>{Some(self.value)} }";
    let body = "let q=Queue{value:x}; Some(&q).and_then(Queue::peek).unwrap_or(0)";
    assert_eq!(check_with_items(items, body), Status::Proved);
    for method in [
        "fn peek<T>(&self)->Option<u32>{Some(self.value)}",
        "fn peek(&self)->Option<u32>{Some(missing(self.value))}",
        "fn peek(&self,n:u32)->Option<u32>{Some(n)}",
    ] {
        let items = items.replace("fn peek(&self)->Option<u32>{Some(self.value)}", method);
        assert!(
            matches!(check_with_items(&items, body), Status::Unsupported(_)),
            "{method}"
        );
    }
}

fn arm_options() -> cverif::c::Options {
    let mut opts = cverif::c::Options::default();
    for flag in ["target_arch=\"arm\"", "target_os=\"none\"", "target_abi=\"eabi\""] {
        opts.rust.add_cfg(flag).unwrap();
    }
    opts
}

#[test]
fn rustc_cstr_pointer_callbacks() {
    let opts = arm_options();
    rust_source::check_fixture_configured("rust_cstr_callbacks", 5, &opts, |image| {
        let src = include_str!("corpus/rust_cstr_callbacks.rs")
            .replace("if active", "if !active")
            .replace("wrapping_add(1)", "wrapping_add(2)");
        let p = cverif::c::parse_text("rust_cstr_callbacks.rs", &src, &opts).unwrap();
        let report = verify(&p, image, &Default::default());
        assert_eq!(report.funcs.len(), 5);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn cstr_callbacks_and_inferred_null_require_exact_types() {
    let image = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let status = |src: &str, opts: &cverif::c::Options| {
        let p = cverif::c::parse_text("callback.rs", src, opts).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    let opts = arm_options();
    let src = r#"use core::ffi::CStr;
        #[no_mangle] fn f()->*const u8 { Some(c"X").map_or(core::ptr::null(), CStr::as_ptr) }"#;
    assert!(matches!(status(src, &Default::default()), Status::Unsupported(_)));
    for wrong in [
        src.replace("CStr::as_ptr", "other::ffi::CStr::as_ptr"),
        src.replace("use core::ffi::CStr;", "struct CStr;"),
        src.replace(r#"Some(c"X")"#, "Some(1u8)"),
        src.replace("null()", "null::<u16>()"),
    ] {
        assert!(matches!(status(&wrong, &opts), Status::Unsupported(_)), "{wrong}");
    }
    for ty in ["u32", "&'static u32", "core::ptr::NonNull<u32>"] {
        let wrong = format!("#[no_mangle] fn f()->{ty} {{ core::ptr::null_mut() }}");
        assert!(matches!(status(&wrong, &opts), Status::Unsupported(_)), "{wrong}");
    }
}
