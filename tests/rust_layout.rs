//! Layout is an independent build input. No choice of offsets is tried
//! against the machine code to decide which representation to use.
#[path = "support/rust_source.rs"]
mod rust_source;

use cverif::c::{Options as SourceOptions, parse_text};
use cverif::image::Image;
use cverif::verify::{Options, Status, verify};
use std::{fs, path::Path, process::Command};

const SRC: &str = r#"
mod buffer {
    pub struct Header { pub size: u32, pub align: u32 }
    #[unsafe(no_mangle)]
    pub fn load(h: &Header) -> u32 { h.align }
}
"#;
const FACT: &str = "app::buffer::Header size=8 align=4 size@4 align@0";
// ldr r0, [r0] ; bx lr
const LOAD: &[u8] = &[0, 0x68, 0x70, 0x47];
const SYMBOL: &str = "00001000 T load\n";

fn options(fact: &str) -> SourceOptions {
    let mut opts = SourceOptions::default();
    opts.rust.add_layout(fact).unwrap();
    opts
}

#[test]
fn supplied_offsets_control_proof_and_cache() {
    let image = Image::from_raw(LOAD, 0x1000, SYMBOL).unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-layout-cache");
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    let mut opts = Options::default();
    opts.cache = Some(dir);
    let check = |source: &SourceOptions| {
        let p = parse_text("app.rs", SRC, source).unwrap();
        verify(&p, &image, &opts).funcs.remove(0)
    };
    assert!(matches!(check(&Default::default()).status, Status::Unsupported(_)));
    let correct = options(FACT);
    let f = check(&correct);
    assert_eq!(f.status, Status::Proved, "{f:?}");
    assert!(f.assumes.iter().any(|a| a == &format!("Rust layout {FACT}")));
    assert!(check(&correct).cached);
    let swapped = check(&options("app::buffer::Header size=8 align=4 size@0 align@4"));
    assert!(!swapped.cached);
    assert!(matches!(swapped.status, Status::Mismatch(_)), "{swapped:?}");
    let padded = check(&options("app::buffer::Header size=12 align=4 size@4 align@0"));
    assert!(!padded.cached);
    assert!(padded.assumes.iter().any(|s| s.contains("size=12")));
}

#[test]
fn borrowed_vecdeque_uses_relative_offsets_and_preserves_the_buffer() {
    const QUEUE: &str = r#"
        extern crate alloc;
        use alloc::collections::VecDeque;
        struct Queue { limit: usize, items: VecDeque<u8> }
        #[no_mangle] pub fn load(q:&Queue) -> usize { q.items.len() }
    "#;
    const LAYOUT: &str = "app::Queue size=20 align=4 limit@0 items@4 items.buf@0 items.head@8 items.len@12";
    // ldr r0,[r0,#16] ; bx lr
    const LEN: &[u8] = &[0, 0x69, 0x70, 0x47];
    // movs r1,#0 ; str r1,[r0,#16] ; str r1,[r0,#12] ; bx lr
    const CLEAR: &[u8] = &[0, 0x21, 1, 0x61, 0xc1, 0x60, 0x70, 0x47];
    let check = |source: &str, opts: &SourceOptions, bytes: &[u8]| {
        let p = parse_text("app.rs", source, opts).unwrap();
        let i = Image::from_raw(bytes, 0x1000, SYMBOL).unwrap();
        verify(&p, &i, &Options::default()).funcs.remove(0)
    };
    assert!(matches!(
        check(QUEUE, &Default::default(), LEN).status,
        Status::Unsupported(_)
    ));
    let opts = options(LAYOUT);
    let count = check(QUEUE, &opts, LEN);
    assert_eq!(count.status, Status::Proved, "{count:?}");
    assert!(count.assumes.iter().any(|s| s.contains(LAYOUT)));
    let other = options(&LAYOUT.replace("head@8 items.len@12", "head@12 items.len@8"));
    assert!(matches!(check(QUEUE, &other, LEN).status, Status::Mismatch(_)));
    let empty = QUEUE.replace("q.items.len()", "if q.items.is_empty() { 0 } else { q.items.len() }");
    assert_eq!(check(&empty, &opts, LEN).status, Status::Proved);
    assert!(matches!(
        check(&empty.replace("is_empty()", "is_empty() == false"), &opts, LEN).status,
        Status::Mismatch(_)
    ));
    let clear = QUEUE
        .replace("q:&Queue) -> usize", "q:&mut Queue)")
        .replace("len()", "clear()");
    for elem in ["u8", "[u8;64]", "u32"] {
        let status = check(&clear.replace("<u8>", &format!("<{elem}>")), &opts, CLEAR).status;
        assert_eq!(status, Status::Proved, "{elem}");
    }
    let mut clobber = CLEAR.to_vec();
    clobber[4] = 0x41; // str r1,[r0,#4] overwrites the buffer
    assert!(matches!(check(&clear, &opts, &clobber).status, Status::Mismatch(_)));
    // The buffer can itself follow the indices. Here the capacity
    // is at queue offset 4 + buffer offset 8 + word offset 4.
    let raw = options(
        "app::Queue size=20 align=4 limit@0 items@4 items.buf@8 items.buf.cap@4 items.buf.ptr@0 items.head@0 items.len@4",
    );
    let capacity = QUEUE.replace("len()", "capacity()");
    let result = check(&capacity, &raw, LEN);
    assert_eq!(result.status, Status::Proved, "{result:?}");
    assert!(
        result
            .assumes
            .iter()
            .any(|s| s.contains("items.buf.cap@4 items.buf.ptr@0"))
    );
    let owned = capacity.replace("q:&Queue", "q:Queue");
    assert!(matches!(check(&owned, &raw, LEN).status, Status::Unsupported(_)));
    for invalid in [
        LAYOUT.replace("items.buf@0", ""),
        LAYOUT.replace("items.head@8", "items.head@0"),
        LAYOUT.replace("items.len@12", "items.len@10"),
        LAYOUT.replace("items@4", ""),
        format!("{LAYOUT} items.len@12"),
        format!("{LAYOUT} items.buf.cap@0"),
        format!("{LAYOUT} items.buf.ptr@4"),
        format!("{LAYOUT} items.buf.cap@0 items.buf.ptr@0"),
        format!("{LAYOUT} items.buf.cap@0 items.buf.ptr@8"),
        format!("{LAYOUT} items.buf.cap@0 items.buf.ptr@4 items.buf.cap@0"),
    ] {
        assert!(SourceOptions::default().rust.add_layout(&invalid).is_err(), "{invalid}");
    }
    for invalid in [
        QUEUE.replace("<u8>", "<String>"),
        QUEUE.replace("<u8>", "<[u8;0]>"),
        QUEUE.replace("alloc::collections", "other::collections"),
        QUEUE.replace("items: VecDeque<u8>", "items: u32"),
    ] {
        assert!(parse_text("app.rs", &invalid, &opts).is_err(), "{invalid}");
    }
    for invalid in [
        QUEUE.replace("q:&Queue", "q:Queue"),
        QUEUE.replace("len()", "capacity()"),
        QUEUE.replace("q.items.len()", "q.items.head"),
    ] {
        assert!(
            matches!(check(&invalid, &opts, LEN).status, Status::Unsupported(_)),
            "{invalid}"
        );
    }
}

#[test]
fn tuple_struct_layout_uses_declaration_indices() {
    let source = "struct Pair(u32, u32); #[no_mangle] fn load(p: &Pair) -> u32 { p.1 }";
    let layout = "app::Pair size=8 align=4 0@4 1@0";
    let image = Image::from_raw(LOAD, 0x1000, SYMBOL).unwrap();
    let check = |src: &str, fact| {
        let p = parse_text("app.rs", src, &options(fact)).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0)
    };
    let f = check(source, layout);
    assert_eq!(f.status, Status::Proved, "{f:?}");
    assert!(f.assumes.iter().any(|a| a.contains(layout)));
    let swapped = "app::Pair size=8 align=4 0@0 1@4";
    assert!(matches!(check(source, swapped).status, Status::Mismatch(_)));
    let owned = source.replace("&Pair", "Pair");
    assert!(matches!(check(&owned, layout).status, Status::Unsupported(_)));
    for invalid in ["00", "+0", "-1", "1.0", "0u8", "1"] {
        let fact = layout.replace("0@4", &format!("{invalid}@4"));
        assert!(SourceOptions::default().rust.add_layout(&fact).is_err(), "{fact}");
    }
    let future = "app::task::<future> size=8 align=4 0@4 <state>@0";
    assert!(SourceOptions::default().rust.add_layout(future).is_err());
    for decl in [
        "struct Pair;",
        "struct Pair<T>(T, u32);",
        "#[repr(C)] struct Pair(u32, u32);",
    ] {
        assert!(parse_text("app.rs", decl, &options(layout)).is_err(), "{decl}");
    }
    for invalid in ["0@4 2@0", "0@4 x@0", "0@4 1@4", "0@4"] {
        let fact = layout.replace("0@4 1@0", invalid);
        assert!(parse_text("app.rs", source, &options(&fact)).is_err(), "{fact}");
    }
}

#[test]
fn blocks_and_closure_calls_copy_a_place_before_mutation() {
    // movs r1, #7; str r1, [r0]; movs r0, #7; bx lr
    let store = &[7, 0x21, 1, 0x60, 7, 0x20, 0x70, 0x47];
    let check = |decl: &str, body: &str, opts: &SourceOptions, writes_input: bool| {
        let src = format!("{decl} #[unsafe(no_mangle)] fn load(p: &mut Pair) -> u32 {{ {body} }}");
        let program = parse_text("app.rs", &src, opts).unwrap();
        for (code, writes) in [(LOAD, false), (store.as_slice(), true)] {
            let image = Image::from_raw(code, 0x1000, SYMBOL).unwrap();
            let f = verify(&program, &image, &Default::default()).funcs.remove(0);
            if writes == writes_input {
                assert_eq!(f.status, Status::Proved, "{body}: {f:?}");
            } else {
                assert!(matches!(f.status, Status::Mismatch(_)), "{body}: {f:?}");
            }
        }
    };
    let pair = "#[derive(Copy, Clone)] struct Pair(u32, u32);";
    let opts = options("app::Pair size=8 align=4 0@0 1@4");
    for body in [
        "{ *p }.0 = 7; p.0",
        "let Pair(ref mut a, _) = { *p }; *a = 7; p.0",
        "let a = &mut { *p }.0; *a = 7; p.0",
        "let f = || *p; f().0 = 7; p.0",
        "(|| *p)().0 = 7; p.0",
    ] {
        check(pair, body, &opts, false);
    }
    // Parentheses preserve the place. Copying a reference also keeps
    // its referent, so a later dereference can still change the input.
    check(pair, "(*p).0 = 7; p.0", &opts, true);
    check(pair, "let Pair(ref mut a, _) = (*p); *a = 7; p.0", &opts, true);
    check(pair, "let r = { p }; r.0 = 7; r.0", &opts, true);
    check(
        "type Pair = u32;",
        "let ref mut a = { *p }; *a = 7; *p",
        &Default::default(),
        false,
    );
    check(
        "type Pair = [u32; 2];",
        "let a = &mut { *p }[0]; *a = 7; p[0]",
        &Default::default(),
        false,
    );
}

#[test]
fn nullable_handle_borrows_a_queue_and_checks_its_length() {
    let source = r#"
        extern crate alloc;
        use alloc::collections::VecDeque;
        #[repr(C)] struct Handle { private: [u8; 0] }
        struct Queue { items: VecDeque<u8>, limit: usize }
        impl Queue {
            fn count(&self) -> u32 { u32::try_from(self.items.len()).unwrap() }
        }
        unsafe fn get<'a>(p: *const Handle) -> Option<&'a Queue> {
            if p.is_null() { return None; }
            Some(unsafe { &*(p.cast::<Queue>()) })
        }
        #[no_mangle] pub unsafe extern "C" fn load(p: *const Handle) -> u32 {
            let Some(q) = (unsafe { get(p) }) else { return 0; };
            q.count()
        }
    "#;
    // cmp r0,#0 ; beq return ; ldr r0,[r0,#12] ; return: bx lr
    let image = Image::from_raw(&[0, 0x28, 0, 0xd0, 0xc0, 0x68, 0x70, 0x47], 0x1000, SYMBOL).unwrap();
    let layout = "app::Queue size=20 align=4 items@0 items.buf@0 items.head@8 items.len@12 limit@16";
    let check = |source: &str, fact: &str| {
        let p = parse_text("app.rs", source, &options(fact)).unwrap();
        verify(&p, &image, &Options::default()).funcs.remove(0)
    };
    let count = check(source, layout);
    assert_eq!(count.status, Status::Proved, "{count:?}");
    assert!(count.assumes.iter().any(|s| s.contains(layout)));
    let swapped = layout.replace("head@8 items.len@12", "head@12 items.len@8");
    assert!(matches!(check(source, &swapped).status, Status::Mismatch(_)));
    assert!(matches!(
        check(&source.replace("return 0", "return 1"), layout).status,
        Status::Mismatch(_)
    ));
}

#[test]
fn layouts_require_exact_paths_and_valid_field_ranges() {
    for fact in [
        "Header size=8 align=4 size@4 align@0",
        "app::::Header size=8 align=4 size@4 align@0",
        "app::buffer::Header size=8 align=0 size@4 align@0",
        "app::buffer::Header size=8 align=3 size@4 align@0",
        "app::buffer::Header size=10 align=4 size@4 align@0",
        "app::buffer::Header size=8 align=4 size@4 size@0",
        "app::buffer::Header size=8 align=4 size@-1 align@0",
        "app::buffer::Header size=4294967296 align=4 size@0 align@4",
        "app::buffer::Header size=8 align=4",
    ] {
        assert!(SourceOptions::default().rust.add_layout(fact).is_err(), "{fact}");
    }
    assert!(options(FACT).rust.add_layout(FACT).is_err());
    for fact in [
        "other::buffer::Header size=8 align=4 size@4 align@0",
        "app::other::Header size=8 align=4 size@4 align@0",
        "app::buffer::Header size=8 align=4 size@4",
        "app::buffer::Header size=8 align=4 size@4 width@0",
        "app::buffer::Header size=8 align=4 size@4 align@0 other@0",
        "app::buffer::Header size=8 align=2 size@4 align@0",
        "app::buffer::Header size=8 align=4 size@2 align@0",
        "app::buffer::Header size=8 align=4 size@0 align@0",
        "app::buffer::Header size=8 align=4 size@8 align@0",
    ] {
        assert!(parse_text("app.rs", SRC, &options(fact)).is_err(), "{fact}");
    }
    let opts = options(FACT);
    for decl in [
        "#[repr(C)] struct Header {size:u32,align:u32}",
        "struct Header<T> {size:T,align:u32}",
        "struct Header<const N:usize> {size:u32,align:u32}",
        "struct Header(u32,u32);",
        "struct Header {size:u32,size:u32}",
        "struct Header {size:u32,align:u32} struct Header {size:u32,align:u32}",
        "struct Record {size:u32,align:u32} type Header=Record;",
    ] {
        let src = format!("mod buffer {{ {decl} }}");
        assert!(parse_text("app.rs", &src, &opts).is_err(), "{decl}");
    }
    assert!(cverif::rust::project::parse("", &opts.rust, None).is_err());
}

#[test]
fn a_borrow_layout_does_not_select_a_calling_convention() {
    let image = Image::from_raw(LOAD, 0x1000, SYMBOL).unwrap();
    for src in [
        SRC.replace("&Header", "Header"),
        SRC.replace("&Header", "*const Header")
            .replace("h.align", "unsafe { (*h).align }"),
        SRC.replace("-> u32 { h.align }", "-> Header { loop {} }"),
        SRC.replace("pub fn load(h: &Header)", "pub extern \"C\" fn load(h: Header)"),
    ] {
        let p = parse_text("app.rs", &src, &options(FACT)).unwrap();
        let r = verify(&p, &image, &Default::default());
        assert!(matches!(r.funcs[0].status, Status::Unsupported(_)), "{src}: {r:?}");
    }
}

#[test]
fn cli_rejects_a_layout_without_its_defining_crate() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-layout-cli");
    fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("probe.bin");
    let sym = dir.join("probe.sym");
    let src = dir.join("app.rs");
    fs::write(&bin, LOAD).unwrap();
    fs::write(&sym, SYMBOL).unwrap();
    fs::write(&src, SRC).unwrap();
    let run = |fact: &str| {
        Command::new(env!("CARGO_BIN_EXE_cverif"))
            .arg(&bin)
            .args(["--base", "1000", "--symbols"])
            .arg(&sym)
            .arg(&src)
            .args(["--rust-layout", fact])
            .output()
            .unwrap()
    };
    let out = run(FACT);
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("PROVED") && text.contains(FACT), "{text}");
    let out = run(&FACT.replace("app::", "another::"));
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("another::buffer::Header"));
}

#[test]
fn same_named_structs_in_other_modules_keep_separate_assumptions() {
    let src = format!(
        r#"{SRC}
        mod other {{
            pub struct Header {{ pub size:u32, pub align:u32 }}
            #[unsafe(no_mangle)]
            pub fn load2(h:&Header) -> u32 {{ h.size }}
        }}
        #[unsafe(no_mangle)]
        pub fn unchanged(x:u32)->u32 {{ x }}
    "#
    );
    let image = Image::from_raw(
        &[LOAD, LOAD, &[0x70, 0x47]].concat(),
        0x1000,
        "00001000 T load\n00001004 T load2\n00001008 T unchanged\n",
    )
    .unwrap();
    let mut opts = options(FACT);
    let check = |opts: &SourceOptions| {
        let p = parse_text("app.rs", &src, opts).unwrap();
        verify(&p, &image, &Default::default()).funcs
    };
    let partial = check(&opts);
    assert!(matches!(
        partial.iter().find(|f| f.name == "load2").unwrap().status,
        Status::Unsupported(_)
    ));
    opts.rust
        .add_layout("app::other::Header size=8 align=4 size@0 align@4")
        .unwrap();
    let complete = check(&opts);
    assert_eq!(complete.len(), 3);
    for f in complete {
        assert_eq!(f.status, Status::Proved, "{f:?}");
        assert_eq!(
            f.assumes.iter().any(|a| a.contains("app::buffer::Header")),
            f.name == "load"
        );
        assert_eq!(
            f.assumes.iter().any(|a| a.contains("app::other::Header")),
            f.name == "load2"
        );
    }
}

#[test]
fn async_layout_checks_construction_without_executing_the_body() {
    // lsls r0, r0, #8 ; bx lr
    let construct = &[0x00, 0x02, 0x70, 0x47];
    let src = "mod tasks { #[no_mangle] pub async fn load(x:u8)->u8 { x.wrapping_add(3) } }";
    let fact = "app::tasks::load::<future> size=2 align=1 x@1 <state>@0";
    let check = |layout: &SourceOptions, source: &str, bytes: &[u8]| {
        let p = parse_text("app.rs", source, layout).unwrap();
        let i = Image::from_raw(bytes, 0x1000, SYMBOL).unwrap();
        verify(&p, &i, &Options::default()).funcs.remove(0)
    };
    assert!(matches!(
        check(&SourceOptions::default(), src, construct).status,
        Status::Unsupported(_)
    ));
    let report = check(&options(fact), src, construct);
    assert_eq!(report.status, Status::Proved);
    assert!(
        report
            .assumes
            .iter()
            .any(|s| s.contains(fact) && s.contains("unresumed state byte 0"))
    );
    assert_eq!(
        check(&options(fact), &src.replace("3)", "7)"), construct).status,
        Status::Proved
    );
    let swapped = options(&fact.replace("x@1 <state>@0", "x@0 <state>@1"));
    assert!(matches!(check(&swapped, src, construct).status, Status::Mismatch(_)));
    // Set the state byte to 1 instead of 0.
    let resumed = &[0x00, 0x02, 0x01, 0x30, 0x70, 0x47];
    assert!(matches!(
        check(&options(fact), src, resumed).status,
        Status::Mismatch(_)
    ));
}

#[test]
fn returned_future_checks_each_live_field_in_its_own_buffer() {
    // movs r2,#0 ; str r1,[r0] ; strb r2,[r0,#4] ; bx lr
    let construct = [0x00, 0x22, 0x01, 0x60, 0x02, 0x71, 0x70, 0x47];
    let src = "#[no_mangle] pub async fn load(x:u32)->u32 { x ^ 5 }";
    let fact = "app::load::<future> size=8 align=4 x@0 <state>@4";
    let p = parse_text("app.rs", src, &options(fact)).unwrap();
    let check = |bytes: &[u8]| {
        let i = Image::from_raw(bytes, 0x1000, SYMBOL).unwrap();
        verify(&p, &i, &Options::default()).funcs.remove(0).status
    };
    assert_eq!(check(&construct), Status::Proved);
    let mut wrong = construct;
    wrong[0] = 2;
    assert!(matches!(check(&wrong), Status::Mismatch(_)));
    let mut wrong = construct;
    wrong[2] = 2;
    assert!(matches!(check(&wrong), Status::Mismatch(_)));
    for bad in [
        fact.replace("x@0", "y@0"),
        fact.replace("x@0", "x@4"),
        fact.replace(" <state>@4", ""),
        fact.replace("load", "other"),
        fact.replace("@4", "@8"),
        fact.replace("app", "lib"),
    ] {
        assert!(parse_text("app.rs", src, &options(&bad)).is_err(), "{bad}");
    }
    assert!(parse_text("app.rs", &src.replace("async ", ""), &options(fact)).is_err());
}

#[test]
fn exported_poll_needs_the_owner_layout_and_an_exact_standard_trait() {
    let source = r#"
        use core::{future::Future, pin::Pin, task::{Poll, Context}};
        struct Counter { value: u32 }
        impl Future for Counter {
            type Output = u32;
            fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
                self.value = self.value.wrapping_add(1);
                Poll::Ready(self.value)
            }
        }
    "#;
    // ldr r1,[r0] ; adds r1,#1 ; str r1,[r0] ; movs r0,#0 ; bx lr
    let code = [1, 0x68, 1, 0x31, 1, 0x60, 0, 0x20, 0x70, 0x47];
    let sym = "00001000 T _RNvXC3appNtB2_7CounterNtNtNtC4core6future6future6Future4poll\n";
    let opts = options("app::Counter size=4 align=4 value@0");
    let check = |opts: &SourceOptions, bytes: &[u8], names: &str| {
        let prog = parse_text("app.rs", source, opts).unwrap();
        let image = Image::from_raw(bytes, 0x1000, names).unwrap();
        verify(&prog, &image, &Options::default()).funcs
    };
    assert!(matches!(
        check(&SourceOptions::default(), &code, sym)[0].status,
        Status::Unsupported(_)
    ));
    let report = check(&opts, &code, sym).remove(0);
    assert_eq!(report.status, Status::Proved);
    assert!(report.assumes.iter().any(|a| a.contains("value@0")));
    assert!(report.assumes.iter().any(|a| a.contains("Pin<&mut Self>")));
    for (index, byte) in [(2, 2), (4, 2), (6, 1)] {
        let mut wrong = code;
        wrong[index] = byte;
        assert!(matches!(check(&opts, &wrong, sym)[0].status, Status::Mismatch(_)));
    }
    for (from, to) in [
        ("4core", "4user"),
        ("6Future", "6FuturQ"),
        ("4poll", "4drop"),
        ("4poll", "4poll.llvm"),
    ] {
        assert!(check(&opts, &code, &sym.replace(from, to)).is_empty(), "{from}");
    }
}

#[test]
fn generic_async_layouts_match_only_instances_reached_from_source() {
    let src = "use core::{future::Future, pin::pin, task::{Context,Poll}};
        async fn load<T,const FIRST:bool>(x:T, y:T) -> T { if FIRST {x} else {y} }
        #[no_mangle] fn call8(x:u8, y:u8, cx:&mut Context<'_>) -> u8 {
            match pin!(load::<_,false>(x,y)).poll(cx) {Poll::Ready(v)=>v, _=>0}
        }
        #[no_mangle] fn call32(x:u32, y:u32, cx:&mut Context<'_>) -> u32 {
            match pin!(load::<_,true>(x,y)).poll(cx) {Poll::Ready(v)=>v, _=>0}
        }";
    let byte = "app::load::<u8,false>::<future> size=3 align=1 x@1 y@2 <state>@0";
    let word = "app::load::<u32,true>::<future> size=12 align=4 x@0 y@4 <state>@8";
    // uxtb r0,r0 ; lsls r0,#8 ; lsls r1,#16 ; orrs r0,r1 ; bx lr
    // str r1,[r0] ; str r2,[r0,#4] ; movs r3,#0 ; strb r3,[r0,#8] ; bx lr
    let constructors = [
        0xc0, 0xb2, 0, 2, 9, 4, 8, 0x43, 0x70, 0x47, 1, 0x60, 0x42, 0x60, 0, 0x23, 3, 0x72, 0x70, 0x47,
    ];
    let syms = "00001000 T _RINvC3app4loadhKb0_EB2_\n0000100a T _RINvC3app4loadmKb1_EB2_\n";
    let check = |opts: &SourceOptions, code: &[u8], syms: &str| {
        let p = parse_text("app.rs", src, opts).unwrap();
        let i = Image::from_raw(code, 0x1000, syms).unwrap();
        verify(&p, &i, &Options::default()).funcs
    };
    let mut opts = options(byte);
    let partial = check(&opts, &constructors, syms);
    assert_eq!(partial.len(), 2);
    for f in partial {
        if f.name.ends_with("::<u8,false>") {
            assert_eq!(f.status, Status::Proved, "{f:?}");
            assert!(f.assumes.iter().any(|a| a.contains(byte)));
        } else {
            assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
        }
    }
    opts.rust.add_layout(word).unwrap();
    let complete = check(&opts, &constructors, syms);
    assert_eq!(complete.len(), 2);
    for f in complete {
        assert_eq!(f.status, Status::Proved, "{f:?}");
        assert_eq!(
            f.name.ends_with("::<u32,true>"),
            f.assumes.iter().any(|a| a.contains(word))
        );
    }
    let swapped = options(&word.replace("x@0 y@4", "x@4 y@0"));
    assert!(
        check(&swapped, &constructors, syms)
            .iter()
            .any(|f| matches!(f.status, Status::Mismatch(_)))
    );
    let mut wrong = constructors;
    wrong[2] = 0x40;
    wrong[14] = 1;
    assert!(
        check(&opts, &wrong, syms)
            .iter()
            .all(|f| matches!(f.status, Status::Mismatch(_)))
    );
    for (from, to) in [("Kb1_", "Kb0_"), ("loadh", "loadt"), ("loadm", "loadj")] {
        assert_eq!(check(&opts, &constructors, &syms.replace(from, to)).len(), 1);
    }
    for bad in [
        word.replace("true", "false"),
        word.replace("u32", "usize"),
        word.replace("::<u32,true>", ""),
    ] {
        assert!(parse_text("app.rs", src, &options(&bad)).is_err(), "{bad}");
    }
    assert!(parse_text("app.rs", &src.replace("_,true", "_,false"), &opts).is_err());
}

#[test]
fn opaque_handles_can_borrow_a_struct_with_a_supplied_layout() {
    const HEADER: &str = "rust_layout_cast::Header size=4 align=4 len@0";
    let opts = options(HEADER);
    let source = include_str!("corpus/rust_layout_cast.rs").replace("\r\n", "\n");
    let source = source.as_str();
    rust_source::check_fixture_configured("rust_layout_cast", 2, &opts, |image| {
        let check = |src: &str, options: &SourceOptions| {
            let prog = parse_text("rust_layout_cast.rs", src, options).unwrap();
            verify(&prog, image, &Options::default()).funcs
        };
        for f in check(source, &opts) {
            assert!(f.assumes.iter().any(|a| a == &format!("Rust layout {HEADER}")), "{f:?}");
        }
        for f in check(source, &SourceOptions::default()) {
            assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
        }
        for f in check(source, &options("rust_layout_cast::Header size=8 align=4 len@4")) {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
        for (name, from, to) in [
            ("read_len", "h.len\n", "h.len.wrapping_add(1)\n"),
            ("read_len", "return 0", "return 1"),
            ("clear_len", "h.len = 0", "h.len = 1"),
        ] {
            let src = source.replace(from, to);
            assert_ne!(src, source, "missing mutation target {from:?} in {name}");
            let report = check(&src, &opts);
            let f = report.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn a_supplied_borrow_layout_does_not_expose_a_cast_pointer() {
    let image = Image::from_raw(LOAD, 0x1000, SYMBOL).unwrap();
    for body in [
        "let raw = p.cast::<Header>(); (*raw).len",
        "let value = *p.cast::<Header>(); value.len",
        "let raw = &raw const *p.cast::<Header>(); (*raw).len",
        "let h = &*p.cast::<Header>().add(0); h.len",
        "let h = &*(p.cast::<Header>()).add(0); h.len",
        "let h = &*p.cast::<Header>(); let raw = h as *const Header; (*raw).len",
    ] {
        let src = format!(
            "struct Header {{ len: usize }}
             #[unsafe(no_mangle)]
             pub unsafe fn load(p: *const u8) -> usize {{ unsafe {{ {body} }} }}"
        );
        let prog = parse_text("app.rs", &src, &options("app::Header size=4 align=4 len@0")).unwrap();
        let report = verify(&prog, &image, &Options::default());
        assert!(
            matches!(report.funcs[0].status, Status::Unsupported(_)),
            "{src}: {report:?}"
        );
    }
}

#[test]
fn borrowed_fieldless_enum_checks_tag_reads_and_replacement() {
    const TAG: &str = "rust_borrowed_enum::Mode size=1 align=1 <variant>@0";
    let source = include_str!("corpus/rust_borrowed_enum.rs");
    let opts = options(TAG);
    rust_source::check_fixture_configured("rust_borrowed_enum", 2, &opts, |image| {
        let check = |text: &str, opts: &SourceOptions| {
            let p = parse_text("rust_borrowed_enum.rs", text, opts).unwrap();
            verify(&p, image, &Default::default()).funcs
        };
        for f in check(source, &opts) {
            assert!(f.assumes.iter().any(|a| a == &format!("Rust layout {TAG}")), "{f:?}");
        }
        for f in check(source, &Default::default()) {
            assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
        }
        let changed = source
            .replace("=> 23", "=> 24")
            .replace("else { Mode::Loud }", "else { Mode::Normal }");
        for f in check(&changed, &opts) {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn borrowed_enum_layout_requires_implicit_unit_variants() {
    let tag = options("app::Mode size=1 align=1 <variant>@0");
    for declaration in [
        "enum Mode { A }",
        "enum Mode { A, B(u8) }",
        "enum Mode { A, B() }",
        "enum Mode { A, B {} }",
        "enum Mode { A, B = 4 }",
        "#[repr(u8)] enum Mode { A, B }",
        "struct Mode { tag: u8 }",
        "enum Other { A, B } type Mode = Other;",
    ] {
        let src = format!("{declaration} #[no_mangle] fn load() -> u32 {{ 1 }}");
        assert!(parse_text("app.rs", &src, &tag).is_err(), "{declaration}");
    }
    for spec in [
        "size=8 align=8 <variant>@0",
        "size=2 align=1 <variant>@0",
        "size=1 align=1 <variant>@1",
        "size=2 align=2 <variant>@0 x@1",
        "size=1 align=1 <variant>@0 <variant>@0",
    ] {
        assert!(
            SourceOptions::default()
                .rust
                .add_layout(&format!("app::Mode {spec}"))
                .is_err(),
            "{spec}"
        );
    }
    // No calling convention follows from a tag in memory.
    let by_value = "enum Mode { A, B } #[no_mangle] fn load(x: Mode) -> u32 { 0 }";
    let p = parse_text("app.rs", by_value, &tag).unwrap();
    let image = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, SYMBOL).unwrap();
    let f = verify(&p, &image, &Default::default()).funcs.remove(0);
    assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
}

#[test]
fn supplied_enum_width_controls_the_store() {
    const SOURCE: &str = "enum Mode { A, B, C } #[no_mangle] fn load(x: &mut Mode) { *x = Mode::B; }";
    for (size, store) in [(1, 0x70), (2, 0x80), (4, 0x60)] {
        let fact = format!("app::Mode size={size} align={size} <variant>@0");
        let p = parse_text("app.rs", SOURCE, &options(&fact)).unwrap();
        let check = |value| {
            // movs r1,#value; strb/strh/str r1,[r0]; bx lr
            let image = Image::from_raw(&[value, 0x21, 1, store, 0x70, 0x47], 0x1000, SYMBOL).unwrap();
            verify(&p, &image, &Default::default()).funcs.remove(0)
        };
        let f = check(1);
        assert_eq!(f.status, Status::Proved, "{f:?}");
        assert!(f.assumes.iter().any(|a| a == &format!("Rust layout {fact}")), "{f:?}");
        assert!(matches!(check(2).status, Status::Mismatch(_)));
    }
}
