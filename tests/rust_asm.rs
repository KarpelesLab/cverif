//! Rust asm! templates execute independently of the image's register choice.
use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn real_thumb_templates() {
    rust_source::check_fixture("rust_asm", 12);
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
        r#""nop", clobber_abi("C")"#,
        r#""", inout("r0") x => y"#,
        r#""nop", options(noreturn)"#,
        r#""nop", options(readonly)"#,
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
    for header in [
        "mod core {} use core::arch::asm;",
        "use external::core::arch::asm;",
        "use core::arch::asm; macro_rules! asm { (foo) => { 0 } }",
        "",
    ] {
        let src = format!(r#"{header} #[no_mangle] fn f() {{ asm!("nop") }}"#);
        let status = raw(&src, &[0x70, 0x47]);
        assert!(matches!(status, Status::Unsupported(_)), "{src}: {status:?}");
    }
}
