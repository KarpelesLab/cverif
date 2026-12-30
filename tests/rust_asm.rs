//! Rust asm! templates execute independently of the image's register choice.
use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn real_thumb_templates() {
    rust_source::check_fixture("rust_asm", 12);
    rust_source::check_fixture("rust_asm_memory", 8);
    rust_source::check_fixture("rust_naked", 6);
}

#[test]
fn svc_local_arrays_and_registers() {
    let source = include_str!("corpus/rust_svc.rs");
    rust_source::check_fixture_with("rust_svc", 2, |image| {
        for (name, altered) in [
            ("svc_pair", source.replace("[x, 7u32]", "[x, 8u32]")),
            ("svc_pair", source.replace("pair[1]", "7")),
            ("svc_pair", source.replace("svc #2", "svc #4")),
            ("svc_interior", source.replace("x => result", "x ^ 1 => result")),
            ("svc_interior", source.replace("result ^ pair[0]", "x ^ pair[0]")),
            ("svc_interior", source.replace("add(1)", "add(0)")),
        ] {
            let p = cverif::rust::parse_text("svc.rs", &altered).unwrap();
            let r = verify(&p, image, &Default::default());
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{altered} -> {:?}", f.status);
        }
    });
}

fn raw(source: &str, code: &[u8]) -> Status {
    let p = cverif::rust::parse_text("asm.rs", source).unwrap();
    let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    let r = verify(&p, &image, &Default::default());
    assert!(r.asm_lints.is_empty());
    assert_eq!(r.funcs.len(), 1);
    if r.funcs[0].status == Status::Proved {
        assert!(r.funcs[0].assumes.iter().any(|s| s.contains("standard core library")));
    }
    r.funcs[0].status.clone()
}

#[test]
fn check_operands_and_instruction_effects() {
    let code = &[0, 0xba, 0x70, 0x47]; // rev r0,r0; bx lr
    let source = r#"
        use core::arch::asm;
        #[no_mangle] unsafe fn f(mut x:u32, y:u32) -> u32 {
            asm!("rev {0}, {0}", inout(reg) x, options(pure, nomem, nostack));
            x
        }
    "#;
    assert_eq!(raw(source, code), Status::Proved);
    for altered in [
        source.replace("rev ", "rev16 "),
        source.replace("inout(reg) x", "inout(reg) y => x"),
    ] {
        let status = raw(&altered, code);
        assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    }
    let barrier = r#"#[no_mangle] unsafe fn f() { core::arch::asm!("dmb sy") }"#;
    let dmb = &[0xbf, 0xf3, 0x5f, 0x8f, 0x70, 0x47];
    assert_eq!(raw(barrier, dmb), Status::Proved);
    assert!(matches!(raw(&barrier.replace("dmb", "dsb"), dmb), Status::Mismatch(_)));
    assert!(matches!(raw(barrier, &[0x70, 0x47]), Status::Mismatch(_)));
}

#[test]
fn memory_operands_preserve_address_width_and_effects() {
    let load = r#"
        #[no_mangle] unsafe fn f(p:*const u32) -> u32 {
            let x: u32;
            core::arch::asm!("ldr {0}, [{1}, #{2}]", lateout(reg) x, in(reg) p, const 4,
                options(pure, readonly, nostack));
            x
        }
    "#;
    let ldr = &[0x40, 0x68, 0x70, 0x47]; // ldr r0, [r0, #4]; bx lr
    assert_eq!(raw(load, ldr), Status::Proved);
    for altered in [load.replace("const 4", "const 0"), load.replace("ldr ", "ldrb ")] {
        let status = raw(&altered, ldr);
        assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    }
    for altered in [
        load.replace("readonly", "nomem"),
        load.replace("*const u32", "&u32"),
        load.replace("*const u32", "fn()"),
        load.replace("in(reg) p", "in(reg) (0x40000000usize as *const u32)"),
        load.replace("const 4", "const (4 as *const u32)"),
    ] {
        let status = raw(&altered, ldr);
        assert!(matches!(status, Status::Unsupported(_)), "{status:?}");
    }

    let store = r#"
        #[no_mangle] unsafe fn f(p:*mut u16, x:u32) {
            core::arch::asm!("strh {0}, [{1}]", in(reg) x, in(reg) p, options(nostack));
        }
    "#;
    let strh = &[0x01, 0x80, 0x70, 0x47]; // strh r1, [r0]; bx lr
    assert_eq!(raw(store, strh), Status::Proved);
    // A narrower store, a different destination, and an omitted store.
    for code in [&[1, 0x70, 0x70, 0x47][..], &[0x41, 0x80, 0x70, 0x47], &[0x70, 0x47]] {
        let status = raw(store, code);
        assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    }
}

#[test]
fn reject_unavailable_or_clobbered_registers_and_unknown_constraints() {
    for body in [
        r#""rev {0}, r0", inout(reg) x"#,
        r#""rev {0}, {0}", out(reg) x"#,
        r#""rev {0}, {0}", in(reg) x"#,
        r#""mov r1, r0", in("r0") x"#,
        r#""mov r1, r0", out("r1") x"#,
        r#""add {0}, {0}, #1", inout("r0") x, out("r0") _"#,
        r#""rev {0}, {1}", "eor {0}, {0}, {1}", lateout(reg) x, in(reg) y"#,
        r#""adds {0}, {0}, #1", inout(reg) x, options(preserves_flags)"#,
        r#""ldr {0}, [{0}]", inout(reg) x, options(nomem)"#,
        r#""b 2f", "2: nop""#,
        r#""svc #2", in("r4") x"#,
        r#""mov r0, {0}", "svc #2", in(reg) x, out("r0") _"#,
        r#""svc #2", in("r0") x, options(nomem)"#,
        r#""svc #2", in("r0") x, options(readonly)"#,
        r#""nop", clobber_abi("C")"#,
        r#""", inout("r0") x => y"#,
        r#""nop", options(noreturn)"#,
        r#""nop", options(readonly, nomem)"#,
        r#""str {0}, [{1}]", in(reg) x, in(reg) y, options(readonly)"#,
        r#""str {0}, [{1}]", in(reg) x, in(reg) y, options(nomem)"#,
        r#""ldr {0}, [{1}]", out(reg) x, out(reg) y"#,
        r#""ldr {0}, [{1}, r2]", out(reg) x, in(reg) y"#,
        r#""ldr {0}, [{1}], #4", out(reg) x, inout(reg) y"#,
        r#""ldr {0}, [sp]", out(reg) x"#,
        r#""ldr {0}, [{1}]", "str {0}, [{1}]", lateout(reg) x, in(reg) y"#,
        r#""nop", options(pure, nomem)"#,
        r#""rev {0}, {0}", inout(sreg) x"#,
        r#""rev {name}, {name}", inout(reg) x"#,
        r#""rev {0:r}, {0:r}", inout(reg) x"#,
        r#""add {0}, {0}, #{1}", inout(reg) x, const y"#,
        r#""mov {0}, {1}", out(reg) x, sym other"#,
    ] {
        let source = format!("#[no_mangle] unsafe fn f(mut x:u32,y:u32)->u32 {{ core::arch::asm!({body}); x }}");
        let status = raw(&source, &[0x70, 0x47]);
        assert!(matches!(status, Status::Unsupported(_)), "{body}: {status:?}");
    }
}

#[test]
fn unresolved_macros_never_become_core_assembly() {
    let function = |header: &str| format!(r#"{header} #[no_mangle] fn f() {{ asm!("nop") }}"#);
    let src = function("use core::arch::asm; macro_rules! asm { (foo) => { 0 } }");
    let status = raw(&src, &[0x70, 0x47]);
    assert!(matches!(status, Status::Unsupported(_)), "{src}: {status:?}");
    // A name that is no macro of core is a macro that is not read, and
    // what it adds to the crate is unknown.
    for header in ["mod core {} use core::arch::asm;", "use external::core::arch::asm;", ""] {
        let src = function(header);
        let refused = cverif::rust::parse_text("asm.rs", &src).err().unwrap();
        assert!(refused.contains("'asm!' on line 1 may add items"), "{src}: {refused}");
    }
}

#[test]
fn naked_identity_and_timing_are_separate() {
    let source = r#"
        use core::arch::naked_asm as body;
        #[unsafe(no_mangle)]
        #[unsafe(naked)]
        pub extern "C" fn f(x: u32) -> u32 {
            body!("adds r0, #{0}", "bx lr", const 7);
        }
    "#;
    let code = &[7, 0x30, 0x70, 0x47]; // adds r0, #7; bx lr
    let p = cverif::rust::parse_text("asm.rs", source).unwrap();
    let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    let r = verify(&p, &image, &Default::default());
    let f = &r.funcs[0];
    assert_eq!(f.status, Status::Proved);
    assert_eq!(f.note.as_deref(), Some("by identity with the asm text"));
    assert!(f.assumes.iter().any(|s| s.contains("standard core library")));
    assert!(r.asm_lints.is_empty());
    assert!(p.funcs[0].opaque);
    let mut opts = cverif::verify::Options::default();
    opts.ct.funcs.push(("f".into(), vec!["x".into()]));
    let r = verify(&p, &image, &opts);
    assert!(matches!(&r.funcs[0].status, Status::Inconclusive(s) if s.contains("constant time")));
    // (Its timing is not checked, and the claim says so: none is established.)
    let claim = r.funcs[0].constant_time.as_ref().map(|c| c.claim);
    assert!(
        matches!(claim, None | Some("inconclusive" | "unsupported")),
        "{claim:?}"
    );
    for altered in [
        source.replace("adds", "subs"),
        source.replace("const 7", "const 8"),
        source.replace("bx lr", "bx r3"),
        source.replace("adds r0", "add r0"),
    ] {
        let result = raw(&altered, code);
        assert!(matches!(result, Status::Mismatch(_)), "{altered} -> {result:?}");
    }
}

#[test]
fn naked_requires_one_standard_macro() {
    let code = &[0, 0xba, 0x70, 0x47];
    let function = |header: &str, body: &str| {
        format!(r#"{header} #[unsafe(naked)] #[no_mangle] extern "C" fn f(x:u32)->u32 {{ {body} }}"#)
    };
    // A macro that is not the standard one is not read at all.
    for (header, body) in [
        ("", r#"naked_asm!("rev r0,r0", "bx lr")"#),
        ("mod core {}", r#"core::arch::naked_asm!("rev r0,r0", "bx lr")"#),
        ("mod std {}", r#"std::arch::naked_asm!("rev r0,r0", "bx lr")"#),
        (
            "use other::core::arch::naked_asm;",
            r#"naked_asm!("rev r0,r0", "bx lr")"#,
        ),
    ] {
        let source = function(header, body);
        let refused = cverif::rust::parse_text("asm.rs", &source).err().unwrap();
        assert!(
            refused.contains("naked_asm!' on line 1 may add items"),
            "{source}: {refused}"
        );
    }
    for (header, body) in [
        (
            "use core::arch::naked_asm; macro_rules! naked_asm { (yes) => { 0 } }",
            r#"naked_asm!("rev r0,r0", "bx lr")"#,
        ),
        (
            "",
            r#"core::arch::naked_asm!("rev r0,r0"); core::arch::naked_asm!("bx lr")"#,
        ),
        ("", r#"core::arch::naked_asm!("rev r0,r0", "bx lr"); x"#),
        ("", r#"core::arch::asm!("rev r0,r0", "bx lr")"#),
        ("", r#"core::arch::naked_asm!("rev r0,r0", "bx lr", options(nostack))"#),
        ("", r#"core::arch::naked_asm!("rev r0,r0", "bx lr", in("r0") x)"#),
        ("", r#"core::arch::naked_asm!("rev r0,r0", "bx lr", const x)"#),
        ("", r#"core::arch::naked_asm!("rev r0,r0", "bx lr", sym other)"#),
        (
            "",
            r#"core::arch::naked_asm!("rev r0,r0", "bx lr", const 1, options(raw))"#,
        ),
        ("", "x.swap_bytes()"),
    ] {
        let source = function(header, body);
        let result = raw(&source, code);
        assert!(matches!(result, Status::Unsupported(_)), "{source} -> {result:?}");
    }
    assert!(matches!(
        raw(
            r#"#[no_mangle] extern "C" fn f() { core::arch::naked_asm!("rev r0,r0","bx lr") }"#,
            code
        ),
        Status::Unsupported(_)
    ));
}

#[test]
fn naked_symbol_branch_uses_exported_name() {
    let source = r#"
        use core::arch::naked_asm;
        unsafe extern "C" {
            #[link_name = "first"]
            fn one();
            fn other();
        }
        #[unsafe(naked)]
        #[unsafe(no_mangle)]
        pub extern "C" fn f() {
            naked_asm!("b {go}", go = sym one)
        }
    "#;
    let code = &[0, 0xe0, 0, 0xbf, 0x70, 0x47, 0x70, 0x47];
    let image = Image::from_raw(code, 0x1000, "00001000 T f\n00001004 T first\n00001006 T other\n").unwrap();
    let verify_image = |source: &str, image: &Image| {
        let p = cverif::rust::parse_text("asm.rs", source).unwrap();
        let r = verify(&p, image, &Default::default());
        r.funcs.into_iter().find(|f| f.name == "f").unwrap().status
    };
    let check = |src: &str| verify_image(src, &image);
    assert_eq!(check(source), Status::Proved);
    for symbols in ["00001004 t first\n00001006 T first", "00001004 T other"] {
        let ambiguous = Image::from_raw(code, 0x1000, &format!("00001000 T f\n{symbols}\n")).unwrap();
        let status = verify_image(source, &ambiguous);
        assert!(matches!(status, Status::Unsupported(_)), "{status:?}");
    }
    let p = cverif::rust::parse_text("asm.rs", source).unwrap();
    assert!(p.file_asm.iter().any(|(_, text)| text.contains("b first")));
    assert!(matches!(
        check(&source.replace("sym one", "sym other")),
        Status::Mismatch(_)
    ));
    for altered in [
        source.replace("sym one", "sym unknown"),
        source.replace("b {go}", "ldr r0, ={go}"),
        source.replace("b {go}", "b {go} + 2"),
        source.replace("b {go}", "b {go}\\nfirst: bx lr"),
        source.replace("first", "bad-symbol"),
    ] {
        assert!(matches!(check(&altered), Status::Unsupported(_)), "{altered}");
    }
}

#[test]
fn naked_literal_preserves_symbol_kind_and_address() {
    let source = r#"
        #[unsafe(naked)]
        #[unsafe(no_mangle)]
        pub extern "C" fn f() -> u32 {
            core::arch::naked_asm!("ldr r0, =target", "bx lr")
        }
    "#;
    let p = cverif::rust::parse_text("asm.rs", source).unwrap();
    for (kind, address, expected) in [("D", 0x1008, 0x1008u32), ("D", 0x1009, 0x1009), ("T", 0x1008, 0x1009)] {
        let symbols = format!("00001000 T f\n{address:08x} {kind} target\n");
        for word in [expected, expected ^ 1] {
            let mut code = [0, 0x48, 0x70, 0x47, 0, 0, 0, 0, 0x70, 0x47, 0, 0];
            code[4..8].copy_from_slice(&word.to_le_bytes());
            let image = Image::from_raw(&code, 0x1000, &symbols).unwrap();
            let r = verify(&p, &image, &Default::default());
            let status = &r.funcs[0].status;
            if word == expected {
                assert_eq!(status, &Status::Proved, "{symbols}");
            } else {
                assert!(matches!(status, Status::Mismatch(_)), "{symbols} {word:#x} {status:?}");
            }
        }
    }
}
