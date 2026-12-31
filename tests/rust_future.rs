use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_poll() {
    let source = include_str!("corpus/rust_poll.rs");
    check_mutations(
        "rust_poll",
        source,
        &[
            ("if y != 0 => y.reverse_bits()", "if y != 0 => y.swap_bytes()"),
            ("x == 4", "x == 8"),
            ("return 9;", "return 10;"),
            ("x ^= 1;", "x ^= 3;"),
            ("Pending => 13", "Pending => 14"),
            ("Pending => 5", "Pending => 6"),
            ("ok_or(12u32)", "ok_or(10u32)"),
            ("e ^ 127", "e ^ 126"),
            ("count ^= 13;", "count ^= 9;"),
        ],
    );
}

fn check_mutations(fixture: &str, source: &str, edits: &[(&str, &str)]) {
    // include_str! preserves CRLF from Windows checkouts. Keep multiline
    // edit patterns independent of the checkout's line endings.
    let source = source.replace("\r\n", "\n");
    let mut changed = source.clone();
    for &(from, to) in edits {
        assert_eq!(source.matches(from).count(), 1, "{from}");
        changed = changed.replace(from, to);
    }
    let mutant = cverif::rust::parse_text(&format!("{fixture}.rs"), &changed).unwrap();
    rust_source::check_fixture_with(fixture, edits.len(), |image| {
        let report = verify(&mutant, image, &Default::default());
        assert_eq!(report.funcs.len(), edits.len());
        for result in report.funcs {
            assert!(
                matches!(result.status, Status::Mismatch(_)),
                "{}: {:?}",
                result.name,
                result.status
            );
        }
    });
}

fn check(src: &str) -> Status {
    let p = cverif::rust::parse_text("futures.rs", src).unwrap();
    let i = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn ready_and_pending_are_distinct() {
    let src = "use std::task::Poll as P; #[no_mangle] pub fn f(x:u32)->u32 {
        let p = if x == 3 { P::Pending } else { P::Ready(x) };
        if let P::Ready(y) = p { y } else { 3 }
    }";
    assert_eq!(check(src), Status::Proved);
    assert!(matches!(
        check(&src.replace("else { 3 }", "else { 4 }")),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        check(&src.replace("if let P::Ready", "if let Some")),
        Status::Unsupported(_)
    ));
}

#[test]
fn unknown_poll_path_is_never_standard() {
    let src = "use other::task::Poll; #[no_mangle] pub fn f(x:u32)->u32 {
        if let Poll::Ready(y) = Poll::Ready(x) { y } else { 1 }
    }";
    assert!(matches!(check(src), Status::Unsupported(_)));
}

#[test]
fn rustc_async() {
    let source = include_str!("corpus/rust_async.rs");
    // Change one observable choice in each executor. This includes
    // argument order, callback state, and both ready and pending paths.
    check_mutations(
        "rust_async",
        source,
        &[
            ("task::fun(!x)", "task::fun(x)"),
            ("v.swap_bytes()", "v.reverse_bits()"),
            ("Poll::Pending => 11", "Poll::Pending => 12"),
            ("once = false;", "once = true;"),
            ("a ^ b\n    });", "a ^ b ^ 1\n    });"),
            ("x ^= 0x123", "x ^= 0x122"),
            ("combine(x, {", "combine(x ^ 2, {"),
            ("rotate_left(5)", "rotate_left(6)"),
            ("x.wrapping_add(3)", "x.wrapping_add(4)"),
            ("left ^ right", "left ^ right ^ 1"),
            ("x ^= 3;", "x ^= 2;"),
            ("result.unwrap_or(29)", "result.unwrap_or(28)"),
            ("r.unwrap_or(1)", "r.unwrap_or(2)"),
            ("|(a, b)| a ^ b", "|(a, b)| a ^ b ^ 1"),
            ("e.reverse_bits(),", "e.swap_bytes(),"),
            ("Poll::Ready(x.checked_add(4))", "Poll::Ready(x.checked_add(5))"),
            ("let c = ready(value);", "let c = ready(value ^ 2);"),
            ("v ^ 33", "v ^ 45"),
            ("greater(n, 19u32)", "greater(n, 20u32)"),
        ],
    );
}

fn executor(body: &str) -> Status {
    check(&format!(
        "use core::{{future::{{ready,pending,poll_fn,Future}},pin::pin,task::{{Context,Poll,Waker}}}};
        #[no_mangle] pub fn f(mut x:u32)->u32 {{
          let mut cx=Context::from_waker(Waker::noop());
          {body}
        }}"
    ))
}

#[test]
fn async_poll_defers_evaluation() {
    assert_eq!(executor("let _f=pin!(async { x ^= 1; }); x"), Status::Proved);
    assert!(matches!(
        executor("let f=pin!(async { x ^= 1; }); let _=f.poll(&mut cx); x"),
        Status::Mismatch(_)
    ));
    assert_eq!(
        executor("let f=pin!(async move { x }); x = 0; match f.poll(&mut cx) {Poll::Ready(v)=>v, _=>0}"),
        Status::Proved
    );
}

#[test]
fn repeated_poll_keeps_state() {
    let body = "let mut f=pin!(async {
        let mut first=true;
        x ^= 3;
        let y = poll_fn(move |_| { if first { first=false; Poll::Pending } else { Poll::Ready(3u32) }}).await;
        x ^ y
    });
    if f.as_mut().poll(&mut cx).is_ready() { return 0; }
    match f.poll(&mut cx) {Poll::Ready(v)=>v, _=>0}";
    assert_eq!(executor(body), Status::Proved);
    assert!(matches!(executor(&body.replace("x ^ y", "x ^ 1")), Status::Mismatch(_)));
}

#[test]
fn unsupported_future_uses() {
    for body in [
        "let f=pin!(async {x}); f",
        "let f=pin!(custom(x)); let _=f.poll(&mut cx); x",
        "let f=pin!(async {x}); let cx=x; let _=f.poll(&mut cx); x",
        "let mut f=pin!(async {x}); let _=f.as_mut().poll(&mut cx); let _=f.poll(&mut cx); x",
    ] {
        let status = executor(body);
        assert!(matches!(status, Status::Unsupported(_)), "{body} {status:?}");
    }
    assert!(matches!(
        check("#[no_mangle] pub async fn f(x:u32)->u32 { x }"),
        Status::Unsupported(_)
    ));
}

#[test]
fn constructing_a_future_and_pinning_it_are_separate() {
    let src = "let f = async move {x}; x = 8; let mut f = pin!(f);
        match f.as_mut().poll(&mut cx) {Poll::Ready(y)=>y, _=>0}";
    assert_eq!(executor(src), Status::Proved);
    assert!(matches!(executor(&src.replace("{x}", "{x^3}")), Status::Mismatch(_)));
    assert_eq!(executor("let _f=ready({x ^= 3; x}); x ^ 3"), Status::Proved);
    assert!(matches!(executor("let _f=ready({x ^= 3; x}); x"), Status::Mismatch(_)));
    assert!(matches!(
        executor("let f=async{x}; let _p=f.poll(&mut cx); x"),
        Status::Unsupported(_)
    ));
}

#[test]
fn polling_context_stays_opaque() {
    let src = "use core::task::Context; #[no_mangle] pub fn f(x:u32, cx:&mut Context<'_>)->u32 { cx as u32 }";
    assert!(matches!(check(src), Status::Unsupported(_)));
    assert!(matches!(
        check(&src.replace("core::", "other::").replace("cx as u32", "x")),
        Status::Unsupported(_)
    ));
}

#[test]
fn pending_does_not_load_an_inactive_enum_field() {
    let body = "use core::task::Poll;
        #[repr(u8)] enum E { V = 3, W = 7 }
        #[no_mangle] pub fn f(x:u32)->u32 {
            let p = if x == 0 {Poll::Pending} else {Poll::Ready(E::V)};
            if let Poll::Ready(e) = p { x } else { 4 }
        }";
    let matched = body.replace(
        "if let Poll::Ready(e) = p { x } else { 4 }",
        "match p { Poll::Ready(e) => x, Poll::Pending => 4 }",
    );
    for source in [body, &matched] {
        let status = check(source);
        assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
        assert_eq!(check(&source.replace(" 4 }", " 0 }")), Status::Proved);
    }
}

#[test]
fn mapping_skips_the_inactive_poll_arm() {
    let source = "use core::task::Poll;
        #[no_mangle] pub fn f(mut x:u32)->u32 {
            let p=if x==3 { Poll::Pending } else { Poll::Ready(x) };
            let _ = p.map(|v| { x = v; v });
            x
        }";
    assert_eq!(check(source), Status::Proved);
    assert_eq!(check(&source.replace("x = v;", "if x == 3 { x = 7; }")), Status::Proved);
    assert!(matches!(
        check(&source.replace("x = v;", "x = v ^ 7;")),
        Status::Mismatch(_)
    ));
}

#[test]
fn nested_result_checks_each_variant() {
    let source = "use core::task::Poll;
        #[no_mangle] pub fn f(x:u32)->u32 {
            let p: Poll<Result<u32,u32>> = if x==2 { Poll::Pending }
                else if x==4 { Poll::Ready(Err(4)) } else { Poll::Ready(Ok(x)) };
            match p { Poll::Ready(Ok(v))=>v, Poll::Ready(Err(e))=>e, Poll::Pending=>2 }
        }";
    assert_eq!(check(source), Status::Proved);
    for (from, to) in [("=>v,", "=>v^1,"), ("=>e,", "=>e^1,"), ("=>2 ", "=>3 ")] {
        assert!(matches!(check(&source.replace(from, to)), Status::Mismatch(_)));
    }
    assert!(matches!(
        check(&source.replace("Poll::Ready(Err(e))=>e,", "")),
        Status::Unsupported(_)
    ));
}

#[test]
fn deferred_futures_keep_their_capture_scope() {
    let body = "let f=pin!(async {
        let one = ready(x);
        let two = async move {x};
        x ^= 1;
        let x=42u32;
        one.await ^ two.await ^ x
    });
    let Poll::Ready(y) = f.poll(&mut cx) else {return 0;};
    x ^ 1 ^ y ^ 42";
    assert_eq!(executor(body), Status::Proved);
    for (a, b) in [("ready(x)", "ready(x^1)"), ("move {x}", "move {x^1}")] {
        assert!(matches!(executor(&body.replace(a, b)), Status::Mismatch(_)));
    }
    assert!(matches!(
        executor(&body.replace("one.await ^ two.await", "two.await ^ two.await")),
        Status::Unsupported(_)
    ));
}

#[test]
fn unpolled_async_local_should_not_suspend_parent() {
    let body = "let f=pin!(async { let _later=async {pending::<u32>().await}; x });
        match f.poll(&mut cx) {Poll::Ready(v)=>v,_=>0}";
    assert_eq!(executor(body), Status::Proved);
}

#[test]
fn qualified_poll_checks_the_receiver_and_context() {
    let body =
        "match Future::poll(pin!(ready(x)), &mut Context::from_waker(Waker::noop())) { Poll::Ready(y)=>y, _=>0 }";
    assert_eq!(executor(body), Status::Proved);
    for changed in [
        body.replace("Waker::noop()", "custom()"),
        body.replace("Future::poll", "other::Future::poll"),
        body.replace("pin!(ready(x))", "x"),
    ] {
        assert!(matches!(executor(&changed), Status::Unsupported(_)));
    }
}

#[test]
fn pending_is_a_value_for_try_and_an_exit_for_ready() {
    let src = "use core::task::{ready, Poll};
        #[no_mangle] pub fn f(mut x:u32)->u32 {
            let mut step = || -> Poll<Result<u32, u32>> {
                let p: Poll<Result<u32,u32>> = if x == 3 {Poll::Pending}
                    else if x == 4 {Poll::Ready(Err(x))} else {Poll::Ready(Ok(x))};
                let q = p?;
                x ^= 1;
                let y = ready!(q);
                Poll::Ready(Ok(y))
            };
            match step() { Poll::Ready(Ok(y))=>y, Poll::Ready(Err(e))=>e, Poll::Pending=>x^1 }
        }";
    assert_eq!(check(src), Status::Proved);
    for (a, b) in [
        ("x ^= 1;", "x ^= 2;"),
        ("Err(x)", "Err(x^1)"),
        ("Ok(y))\n", "Ok(y^1))\n"),
    ] {
        let result = check(&src.replace(a, b));
        assert!(matches!(result, Status::Mismatch(_)), "{a} {result:?}");
    }
    // The macro of another crate is not read, and it could add an item.
    let other = src.replace("ready!(q)", "other::task::ready!(q)");
    let refused = cverif::rust::parse_text("futures.rs", &other).err().unwrap();
    assert!(
        refused.contains("'other::task::ready!' on line 8 may add items"),
        "{refused}"
    );
    for (a, b) in [
        ("ready!(q)", "ready!(x)"),
        ("let q = p?;", "let q = Poll::Ready(x)?;"),
        ("-> Poll<Result<u32, u32>>", "-> Poll<Result<u32, i32>>"),
    ] {
        assert!(matches!(check(&src.replace(a, b)), Status::Unsupported(_)), "{a}");
    }
}

#[test]
fn stream_results_keep_all_four_outcomes_distinct() {
    let src = "use core::task::Poll::{self, Pending, Ready};
        #[no_mangle] pub fn f(x:u32)->u32 {
            let mut count=0u32;
            let p: Poll<Option<Result<u32,u32>>> = if x==2 {Pending}
                else if x==3 {Ready(None)}
                else if x==4 {Ready(Some(Err(x)))}
                else {Ready(Some(Ok(x)))};
            let q = p.map_ok(|y| {count ^= 1; y}).map_err(|e| {count ^= 2; e});
            let n = match q {
                Ready(Some(Ok(v))) if v==5 => 4,
                Ready(Some(Ok(v))) => v^1,
                Ready(Some(Err(e))) => e^2,
                Ready(None) => 3,
                Pending => 2,
            };
            n ^ count
        }";
    assert_eq!(check(src), Status::Proved);
    for (a, b) in [
        ("=> 4,", "=> 8,"),
        ("v^1", "v^3"),
        ("e^2", "e^1"),
        ("=> 3,", "=> 1,"),
        ("=> 2,", "=> 7,"),
    ] {
        assert!(matches!(check(&src.replace(a, b)), Status::Mismatch(_)), "{a}");
    }
    for arm in [
        "Ready(Some(Ok(v))) => v^1,",
        "Ready(Some(Err(e))) => e^2,",
        "Ready(None) => 3,",
        "Pending => 2,",
    ] {
        assert!(matches!(check(&src.replace(arm, "")), Status::Unsupported(_)), "{arm}");
    }
    assert!(matches!(
        check(&src.replace("Ready(Some(Err(e)))", "Ready(Err(e))")),
        Status::Unsupported(_)
    ));
}

#[test]
fn rustc_borrowed_await() {
    check_mutations(
        "rust_borrowed_await",
        include_str!("corpus/rust_borrowed_await.rs"),
        &[
            ("step.value ^= 37;", "step.value ^= 38;"),
            ("step.value ^= 89;", "step.value ^= 90;"),
            // The return is constant. Only writes through the reborrow
            // can distinguish the changed source, even on Pending.
            ("step.value ^= 19;", "step.value ^= 20;"),
            ("x ^ 43", "x ^ 42"),
        ],
    );
}

#[test]
fn borrowed_await_preserves_the_object_and_requires_a_known_future() {
    let src = r#"
        use core::{future::Future, pin::{Pin, pin}, task::{Context, Poll, Waker}};
        #[repr(C)] struct Step(u32, bool);
        impl Future for Step {
            type Output = u32;
            fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<u32> {
                self.0 ^= 3;
                if self.1 { return Poll::Ready(self.0); }
                self.1 = true;
                Poll::Pending
            }
        }
        #[no_mangle] pub fn f(x: u32) -> u32 {
            let mut cx = Context::from_waker(Waker::noop());
            let mut f = pin!(async {
                let mut step = Step(x, false);
                let saved = Pin::new(&mut step);
                saved.await
            });
            if f.as_mut().poll(&mut cx).is_ready() { return 0; }
            match f.poll(&mut cx) { Poll::Ready(y) => y, _ => 1 }
        }
    "#;
    let body = "let saved = Pin::new(&mut step);\n                saved.await";
    let src = src.replace("\r\n", "\n");
    assert!(src.contains(body));
    assert_eq!(check(&src), Status::Proved);
    for replacement in [
        "(&mut step).await",
        "Pin::new(&mut step,).await",
        "let ptr = &mut step; (&mut *ptr).await",
        "let ptr = &mut step; Pin::new(&mut *ptr).await",
        "let _unused = Pin::new(&mut step); (&mut step).await",
    ] {
        assert_eq!(check(&src.replace(body, replacement)), Status::Proved, "{replacement}");
    }
    for changed in [
        src.replace("self.1 = true", "self.1 = false"),
        src.replace("if self.1", "if !self.1"),
        src.replace("Ready(self.0)", "Ready(self.0 ^ 1)"),
    ] {
        assert!(matches!(check(&changed), Status::Mismatch(_)), "{changed}");
    }
    for bad in [
        src.replace("#[repr(C)]", ""),
        src.replace("saved.await", "saved.await ^ saved.await"),
        src.replace("Pin::new", "other::Pin::new"),
        src.replace(body, "(&step).await"),
        src.replace(body, "(&mut step,).await"),
        src.replace(body, "Pin::new(&step).await"),
        src.replace(body, "let step = x; (&mut step).await"),
        src.replace(body, "let p = &mut step as *mut Step; unsafe { (&mut *p).await }"),
    ] {
        assert!(matches!(check(&bad), Status::Unsupported(_)), "{bad}");
    }
}

#[test]
fn a_shared_pin_can_have_a_different_into_future() {
    let src = r#"
        use core::{future::Future, pin::{Pin, pin}, task::{Context, Poll}};
        #[repr(C)] pub struct Step(pub u32);
        impl Future for Step {
            type Output = u32;
            fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<u32> { Poll::Ready(self.0) }
        }
        impl core::future::IntoFuture for Pin<&Step> {
            type Output = u32;
            type IntoFuture = core::future::Ready<u32>;
            fn into_future(self) -> core::future::Ready<u32> { core::future::ready(7) }
        }
        #[no_mangle] pub fn f(step: &Step, cx: &mut Context<'_>) -> u32 {
            let f = pin!(async { Pin::new(step).await });
            match Future::poll(f, cx) { Poll::Ready(y) => y, _ => 0 }
        }
    "#;
    assert!(matches!(check(src), Status::Unsupported(_)));
    let stored = src.replace("Pin::new(step).await", "let p = Pin::new(step); p.await");
    assert!(matches!(check(&stored), Status::Unsupported(_)));
}

#[test]
fn rustc_custom_future() {
    check_mutations(
        "rust_custom_future",
        include_str!("corpus/rust_custom_future.rs"),
        &[
            ("x ^ 3", "x ^ 4"),
            ("a ^ b ^ 27", "a ^ b ^ 22"),
            ("STEP: u32 = 13", "STEP: u32 = 14"),
            ("a ^ b ^ 123", "a ^ b ^ 124"),
            ("wrapping_add(1)", "wrapping_add(2)"),
            ("work.word ^= 31", "work.word ^= 30"),
            ("work.word ^= 17", "work.word ^= 16"),
            ("x ^ 53", "x ^ 51"),
        ],
    );
}

#[test]
fn custom_poll_checks_state_across_calls_and_keeps_context_opaque() {
    let source = r#"
        use core::{future::Future, task::{Context, Poll, Waker}, pin::{pin, Pin}};
        struct Delay { state: u32, first: bool }
        impl Future for Delay {
            type Output = u32;
            fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
                if self.first {
                    self.first = false;
                    self.state ^= 7;
                    return Poll::Pending;
                }
                Poll::Ready(self.state ^ 7)
            }
        }
        #[no_mangle] pub fn f(x:u32) -> u32 {
            let mut cx = Context::from_waker(Waker::noop());
            let mut f = pin!(Delay {state:x, first:true});
            if f.as_mut().poll(&mut cx).is_ready() { return 0; }
            match f.poll(&mut cx) { Poll::Ready(v)=>v, Poll::Pending=>9 }
        }
    "#;
    assert_eq!(check(source), Status::Proved);
    for (from, to) in [
        ("self.first = false;", "self.first = true;"),
        ("self.state ^= 7;", "self.state ^= 3;"),
        ("state:x", "state:x^1"),
        ("self.state ^ 7", "self.state ^ 5"),
    ] {
        let status = check(&source.replace(from, to));
        assert!(matches!(status, Status::Mismatch(_)), "{from} {status:?}");
    }
    for (from, to) in [
        ("impl Future", "impl other::future::Future"),
        ("Pin<&mut Self>", "other::pin::Pin<&mut Self>"),
        ("self.state ^= 7;", "self.state ^= cx as u32;"),
        ("self.state ^= 7;", "cx.waker().wake_by_ref();"),
        ("self.state ^ 7", "self.get_mut().state ^ 7"),
        ("self.state ^ 7", "self as u32"),
    ] {
        let status = check(&source.replace(from, to));
        assert!(matches!(status, Status::Unsupported(_)), "{from} {status:?}");
    }
}

#[test]
fn rustc_native_poll() {
    check_mutations(
        "rust_poll_abi",
        include_str!("corpus/rust_poll_abi.rs"),
        &[
            ("x ^ 2", "x ^ 8"),
            ("x == 12", "x == 17"),
            ("x ^ 4", "x ^ 6"),
            ("x == 14", "x == 16"),
            ("Pending => 3", "Pending => 9"),
            ("Pending => 4", "Pending => 9"),
            ("Pending => 5", "Pending => 9"),
            ("p.is_pending()", "p.is_ready()"),
            ("n.reverse_bits()", "n.swap_bytes()"),
        ],
    );
}

#[test]
fn native_poll_requires_an_exact_tag_and_only_compares_a_live_payload() {
    let check = |arm: &str, code: &[u8]| {
        let src = format!("use core::task::Poll; #[no_mangle] pub fn f()->Poll<u32>{{Poll::{arm}}}");
        let p = cverif::rust::parse_text("app.rs", &src).unwrap();
        let i = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &i, &Default::default()).funcs.remove(0)
    };
    // movs r0, #tag; movs r1, #payload; bx lr
    let code = |tag, payload| [tag, 0x20, payload, 0x21, 0x70, 0x47];
    let r = check("Ready(17)", &code(0, 17));
    assert_eq!(r.status, Status::Proved);
    assert!(r.assumes.iter().any(|s| s.contains("tag 0 for Ready")));
    for payload in [0, 17, 42] {
        assert_eq!(check("Pending", &code(1, payload)).status, Status::Proved);
    }
    for (arm, tag, payload) in [
        ("Ready(17)", 1, 17),
        ("Ready(17)", 0, 14),
        ("Pending", 0, 0),
        ("Pending", 3, 1),
    ] {
        assert!(matches!(check(arm, &code(tag, payload)).status, Status::Mismatch(_)));
    }
    for src in [
        "use other::task::Poll; #[no_mangle] pub fn f(p:Poll<u32>)->u32{0}",
        "use core::task::Poll; #[no_mangle] pub fn f(p:Poll<char>)->u32{0}",
        "use core::task::Poll; #[no_mangle] pub extern \"C\" fn f(p:Poll<u32>)->u32{0}",
    ] {
        let p = cverif::rust::parse_text("app.rs", src).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{src}");
    }
}

#[test]
fn new_pins_reuse_state_and_require_a_mutable_future() {
    let src = "let mut r=ready(x);
        let p = core::pin::Pin::new(&mut r);
        match p.poll(&mut cx) {Poll::Ready(y)=>y, _=>0}";
    assert_eq!(executor(src), Status::Proved);
    assert!(matches!(
        executor(&src.replace("ready(x)", "ready(x ^ 1)")),
        Status::Mismatch(_)
    ));
    for changed in [
        src.replace("core::pin", "other::pin"),
        src.replace("&mut r", "&r"),
        src.replace("&mut r", "&mut x"),
        src.replace("ready(x)", "async {x}"),
        src.replace("let p =", "let _ = core::pin::Pin::new(&mut r).poll(&mut cx); let p ="),
    ] {
        assert!(matches!(executor(&changed), Status::Unsupported(_)), "{changed}");
    }
}

#[test]
fn borrowed_poll_writes_are_observable_even_with_a_constant_return() {
    let src = r#"
        use core::{future::Future, pin::Pin, task::{Context, Poll}};
        #[repr(C)] struct Step(u32);
        impl Future for Step {
            type Output=u32;
            fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
                self.0 ^= 13;
                Poll::Pending
            }
        }
        #[no_mangle] pub fn f(s:&mut Step, cx:&mut Context<'_>) {
            let _ = Pin::new(s).poll(cx);
        }
    "#;
    // bx lr returns unit but omits the store, even on Pending.
    assert!(matches!(check(src), Status::Mismatch(_)));
    assert_eq!(check(&src.replace("^= 13", "^= 0")), Status::Proved);
    for changed in [
        src.replace("#[repr(C)]", ""),
        src.replace("Pin::new(s)", "other::Pin::new(s)"),
        src.replace("Pin::new(s)", "Pin::new(cx)"),
    ] {
        assert!(matches!(check(&changed), Status::Unsupported(_)), "{changed}");
    }
}

#[test]
fn concrete_future_signatures_must_agree_with_the_impl() {
    let source = r#"
        use core::{future::Future, pin::{Pin,pin}, task::{Context,Poll,Waker}};
        struct Step(u32);
        struct Other(u32);
        impl Future for Step {
            fn poll(self: Pin<&mut Step>, _: &mut Context<'_>) -> Poll<Result<u32,u32>> {
                if self.0 == 5 { return Poll::Ready(Err(5)); }
                Poll::Ready(Ok(self.0))
            }
            type Output = Result<u32,u32>;
        }
        #[no_mangle] pub fn f(x:u32) -> u32 {
            let mut cx=Context::from_waker(Waker::noop());
            let next=pin!(Step(x));
            match next.poll(&mut cx) {
                Poll::Ready(Ok(v)) => v,
                Poll::Ready(Err(e)) => e,
                Poll::Pending => 0,
            }
        }
    "#;
    assert_eq!(check(source), Status::Proved);
    for changed in [
        source.replace("Err(5)", "Err(6)"),
        source.replace("Ok(self.0)", "Ok(self.0^1)"),
    ] {
        assert!(matches!(check(&changed), Status::Mismatch(_)));
    }
    for changed in [
        source.replace("&mut Step", "&mut Other"),
        source.replace("Poll<Result<u32,u32>>", "Poll<Result<i32,u32>>"),
        source.replace("type Output = Result<u32,u32>", "type Output = u32"),
        source.replace("Poll<Result<u32,u32>>", "Poll<Self::Other>"),
    ] {
        assert!(matches!(check(&changed), Status::Unsupported(_)), "{changed}");
    }
}

#[test]
fn an_out_of_line_ready_poll_must_execute_the_actual_helper() {
    let source = "use core::{future::{ready,Future}, pin::pin, task::{Context,Poll,Waker}};
        #[no_mangle] pub fn f(x:u32)->u32 {
            let mut cx = Context::from_waker(Waker::noop());
            match pin!(ready(x)).poll(&mut cx) {Poll::Ready(v)=>v, _=>0}
        }";
    let prog = cverif::rust::parse_text("app.rs", source).unwrap();
    for helper in [
        "_RNvXs_NtNtCs77lLW6x7EPN_4core6future5readyINtB4_5ReadymENtNtB6_6future6Future4pollC3app",
        "_ZN84_$LT$core..future..ready..Ready$LT$T$GT$$u20$as$u20$core..future..future..Future$GT$4poll17hf8cdb31fc4b3b6bdE",
        "_ZN3app1f28_$u7b$$u7b$closure$u7d$$u7d$17h0123456789abcdefE",
    ] {
        let symbols = format!("00001000 T f\n00001008 t {helper}\n");
        // The caller saves LR, calls the helper and returns its result.
        // The helper can return its input in r0 under its private convention.
        let check = |delta: u8| {
            let bytes = [0x10, 0xb5, 0, 0xf0, 1, 0xf8, 0x10, 0xbd, delta, 0x30, 0x70, 0x47];
            let image = Image::from_raw(&bytes, 0x1000, &symbols).unwrap();
            verify(&prog, &image, &Default::default()).funcs.remove(0).status
        };
        assert_eq!(check(0), Status::Proved, "{helper}");
        assert!(matches!(check(1), Status::Mismatch(_)), "{helper}");
    }
}

#[test]
fn rustc_generic_future() {
    check_mutations(
        "rust_generic_future",
        include_str!("corpus/rust_generic_future.rs"),
        &[
            ("x ^ 73", "x ^ 72"),
            ("x ^ 37", "x ^ 36"),
            ("a ^ 127", "a ^ 126"),
            ("self.tick < N", "self.tick <= N"),
            ("self.tick += 1", "self.tick += 3"),
        ],
    );
}

#[test]
fn future_impl_bindings_follow_the_owner_and_module() {
    let source = r#"
        use core::{future::Future, pin::pin, task::{Context,Poll,Waker}};
        mod task {
            use core::{future::Future as Work, pin::Pin, task::{Context,Poll}};
            pub struct Slot<T, const N:usize> { pub value: T, pub tick: usize }
            impl<const WAIT:usize, V> Work for Slot<V, WAIT> where V: Copy + Unpin {
                type Output = V;
                fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<V> {
                    if self.tick < WAIT {
                        self.tick += 1;
                        return Poll::Pending;
                    }
                    Poll::Ready(self.value)
                }
            }
        }
        #[no_mangle] pub fn f(x:u32) -> u32 {
            let mut cx = Context::from_waker(Waker::noop());
            let WAIT = 3usize;
            let mut slot = pin!(task::Slot::<u32, 1> {value:x, tick:0});
            if slot.as_mut().poll(&mut cx).is_ready() {return 0;}
            match slot.poll(&mut cx) { Poll::Ready(y)=>y, _=>WAIT as u32 }
        }"#;
    assert_eq!(check(source), Status::Proved);
    for (from, to) in [
        ("u32, 1", "u32, 0"),
        ("u32, 1", "u32, 2"),
        ("+= 1", "+= 0"),
        ("value:x", "value:x^1"),
    ] {
        assert!(
            matches!(check(&source.replace(from, to)), Status::Mismatch(_)),
            "{from}"
        );
    }
    for (from, to) in [
        ("Slot<V, WAIT>", "Slot<V, 2>"),
        ("type Output = V", "type Output = u16"),
        ("u32, 1", "u32, UNKNOWN"),
        ("core::{future::Future as Work", "other::{future::Future as Work"),
        ("self.value)", "self.value.reverse_bits())"),
    ] {
        assert!(
            matches!(check(&source.replace(from, to)), Status::Unsupported(_)),
            "{from}"
        );
    }
}

#[test]
fn rustc_generic_poll() {
    check_mutations(
        "rust_generic_poll",
        include_str!("corpus/rust_generic_poll.rs"),
        &[
            ("if which { x }", "if which { y }"),
            ("else { y }", "else { x }"),
            ("n ^ 21", "n ^ 23"),
            ("either(x, y, which)", "either(x, x, which)"),
            ("(x, y, !which)", "(y, y, !which)"),
            ("State::Ready(v) => v", "State::Ready(v) => other"),
        ],
    );
}

#[test]
fn poll_generic_arguments_preserve_word_names_and_the_native_abi() {
    let src = "use core::task::Poll as P;
        fn pick<T>(x:T)->T { x }
        #[no_mangle] fn f(x:P<usize>)->P<usize>{ pick(x) }
        #[no_mangle] fn g(x:P<u32>)->P<u32>{ pick(x) }
        #[no_mangle] fn h(x:P<()>)->P<()>{ pick(x) }";
    let p = cverif::rust::parse_text("sample.rs", src).unwrap();
    for ty in ["usize", "u32", "()"] {
        let name = format!("sample::pick::<::core::task::poll::Poll<{ty}>>");
        assert!(
            p.funcs.iter().any(|f| *f.name == name && f.unsupported.is_none()),
            "{name}"
        );
    }
    assert!(matches!(
        check(&src.replace("fn pick", "extern \"C\" fn pick")),
        Status::Unsupported(_)
    ));
}

#[test]
fn rustc_async_generic() {
    check_mutations(
        "rust_async_generic",
        include_str!("corpus/rust_async_generic.rs"),
        &[
            ("x ^ 31", "x ^ 30"),
            ("first = false;", "first = true;"),
            ("47u8", "48u8"),
        ],
    );
}

#[test]
fn async_specializations_bind_at_the_definition_and_save_arguments_once() {
    let source = "use core::{future::Future, pin::pin, task::{Context,Poll,Waker}};
        mod work {
            const MASK: u32 = 3;
            pub async fn select<T, const FIRST: bool>(a: T, b: T) -> T {
                if FIRST { a } else { b }
            }
            pub async fn masked<const PICK: bool>(x: u32) -> u32 {
                select::<_, PICK>(x ^ MASK, x).await
            }
        }
        #[no_mangle] fn f(mut x:u32)->u32 {
            const MASK: u32 = 7;
            let PICK = false;
            let mut cx=Context::from_waker(Waker::noop());
            let task = work::masked::<true>({x ^= 3; x});
            x ^= 3;
            match pin!(task).poll(&mut cx) {
                Poll::Ready(y) if x == y => y, _=> MASK
            }
        }";
    let result = check(source);
    assert_eq!(result, Status::Proved);
    for (from, to) in [
        ("masked::<true>", "masked::<false>"),
        ("MASK: u32 = 3", "MASK: u32 = 5"),
        ("x ^= 3; x", "x ^= 2; x"),
        ("x ^= 3;\n", "x ^= 1;\n"),
    ] {
        let result = check(&source.replace(from, to));
        assert!(matches!(result, Status::Mismatch(_)), "{from} {result:?}");
    }
    for (from, to) in [
        ("masked::<true>", "masked"),
        ("masked::<true>", "masked::<PICK>"),
        ("_, PICK", "u16, PICK"),
        ("_, PICK", "_, PICK, PICK"),
        ("x ^ MASK, x", "x ^ MASK"),
        ("if FIRST { a }", "if FIRST { a.reverse_bits() }"),
    ] {
        let result = check(&source.replace(from, to));
        assert!(matches!(result, Status::Unsupported(_)), "{to} {result:?}");
    }
}

#[test]
fn generic_futures_respect_local_shadowing_and_completion() {
    let source = "use core::{future::Future, pin::pin, task::{Context,Poll,Waker}};
        async fn identity<T>(a: T) -> T {a}
        #[no_mangle] fn f(x:u32)->u32 {
            let mut cx=Context::from_waker(Waker::noop());
            let mut task = pin!(identity::<u32>(x));
            match task.poll(&mut cx) {Poll::Ready(y) => y, _ => 0}
        }";
    assert_eq!(check(source), Status::Proved);
    for changed in [
        source.replace("let mut task", "let identity = x; let mut task"),
        source.replace("match task", "let _ = task.as_mut().poll(&mut cx); match task"),
    ] {
        let result = check(&changed);
        assert!(matches!(result, Status::Unsupported(_)), "{result:?}");
    }
}
