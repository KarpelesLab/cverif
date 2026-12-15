use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_local_enums() {
    rust_source::check_fixture("rust_variants", 8);
}

fn check(function: &str) -> Status {
    let src = format!("enum V {{ Pair(u32,u32), Empty }} #[no_mangle] pub fn f{function}");
    let p = cverif::rust::parse_text("variants.rs", &src).unwrap();
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &image, &Default::default()).funcs.remove(0).status
}

#[test]
fn selector_and_active_fields_matter() {
    let src = "(x:u32)->u32 { let v = if x==0 { V::Empty } else { V::Pair(x, 8) };
        match v { V::Empty => 0, V::Pair(a,b) => a } }";
    assert_eq!(check(src), Status::Proved);
    assert!(matches!(check(&src.replace("=> a", "=> b")), Status::Mismatch(_)));
    assert!(matches!(check(&src.replace("x==0", "x==1")), Status::Mismatch(_)));
    assert!(matches!(
        check(&src.replace("V::Empty => 0,", "")),
        Status::Unsupported(_)
    ));
}

#[test]
fn private_layout_cannot_cross_an_abi() {
    assert!(matches!(check("(v:V)->u32 { 42 }"), Status::Unsupported(_)));
    assert!(matches!(check("(v:&V)->u32 { 42 }"), Status::Unsupported(_)));
    assert!(matches!(
        check("(n:u32)->u32 { let v = V::Pair(n,0); match v { V::Pair(ref first, _) => *first, _ => 0 } }"),
        Status::Unsupported(_)
    ));
    assert!(matches!(
        check("(v:u32)->u32 { core::mem::size_of::<V>() as u32 }"),
        Status::Unsupported(_)
    ));
}

#[test]
fn enum_globs_respect_explicit_imports_and_variant_identity() {
    let src = r#"
        mod first { #[repr(u8)] pub enum State { Done = 7 } }
        mod second { #[repr(u8)] pub enum State { Done = 4, Empty = 12 } }
        use crate::first::State::*;
        use crate::second::State::Done;
        #[no_mangle] pub fn f(x:u32)->u32 { x + Done as u32 }
    "#;
    let image = Image::from_raw(&[4, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |s: &str| {
        let p = cverif::rust::parse_text("variants.rs", s).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(check(src), Status::Proved);
    assert!(matches!(
        check(&src.replace("Done = 4", "Done = 5")),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        check(&src.replace("use crate::second::State::Done;", "")),
        Status::Mismatch(_)
    ));
}

#[test]
fn enum_globs_reject_private_ambiguous_and_unknown_variants() {
    for src in [
        "mod m { enum Kind { A } } use m::Kind::*;",
        "enum A { Value } enum B { Value } use A::*; use B::*;",
        "enum A { #[cfg(maybe)] Value, Known } use A::*;",
        "enum A { u32 } use A::*;",
    ] {
        assert!(cverif::rust::parse_text("variants.rs", src).is_err(), "{src}");
    }
}

#[test]
fn cfg_variants_change_following_discriminants() {
    let src = r#"
        #[repr(u8)]
        enum Kind {
            Initial = 2,
            #[cfg_attr(all(), cfg(feature = "fast"))]
            Optional = (1 << 2),
            #[doc = "Selected after cfg"]
            Next,
        }
        use Kind::*;
        #[no_mangle] pub fn f(x:u32)->u32 { x + Next as u32 }
    "#;
    let image = Image::from_raw(&[5, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |s: &str, opts: &cverif::c::Options| {
        let p = cverif::c::parse_text("variants.rs", s, opts).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    let mut opts = cverif::c::Options::default();
    assert!(cverif::c::parse_text("variants.rs", src, &opts).is_err());
    let qualified = src.replace("use Kind::*;", "").replace("+ Next", "+ Kind::Next");
    assert!(matches!(check(&qualified, &opts), Status::Unsupported(_)));
    opts.rust.complete = true;
    assert!(matches!(check(src, &opts), Status::Mismatch(_)));
    opts.rust.add_cfg("feature=\"fast\"").unwrap();
    assert_eq!(check(src, &opts), Status::Proved);
}

#[test]
fn rustc_explicit_enum_layouts() {
    rust_source::check_fixture("rust_enum_refs", 11);
}

fn report(src: &str, code: &[u8]) -> cverif::verify::FuncReport {
    let program = cverif::rust::parse_text("borrowed.rs", src).unwrap();
    let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    verify(&program, &image, &Default::default()).funcs.remove(0)
}

fn borrowed(src: &str, code: &[u8]) -> Status {
    let f = report(src, code);
    if f.status == Status::Proved {
        assert!(f.assumes.iter().any(|s| s.contains("valid discriminants")));
    }
    f.status
}

#[test]
fn inactive_bool_never_restricts_a_byte() {
    // ldrb r0, [r0, #1]; bx lr
    let load = &[0x40, 0x78, 0x70, 0x47];
    for body in [
        "match *v { V::Flag(b) => b as u8, V::Byte(n) => n }",
        "match *v { V::Flag(b) if b => 1, V::Byte(n) => n, _ => 0 }",
        "if let V::Flag(b) = *v { b as u8 } else if let V::Byte(n) = *v { n } else { 0 }",
    ] {
        let src = format!(
            "#[repr(u8)] enum V {{ Flag(bool), Byte(u8) }}
             #[no_mangle] pub fn f(v:&V)->u8 {{ {body} }}"
        );
        assert_eq!(borrowed(&src, load), Status::Proved);
        let wrong = src.replace("=> n", "=> n & 1").replace("{ n }", "{ n & 1 }");
        assert!(matches!(borrowed(&wrong, load), Status::Mismatch(_)), "{wrong}");
    }
}

#[test]
fn sparse_tags_and_payload_offsets_matter() {
    // ldrb r0, [r0]; bx lr
    let load_tag = &[0x00, 0x78, 0x70, 0x47];
    let src = "#[repr(u8)] enum V { Byte(u8) = 3, Word(u32) = 17 }
        #[no_mangle] pub fn f(v:&V)->u8 { match v { V::Byte(_) => 3, V::Word(_) => 17 } }";
    assert_eq!(borrowed(src, load_tag), Status::Proved);
    assert!(matches!(
        borrowed(&src.replace("= 17", "= 18"), load_tag),
        Status::Mismatch(_)
    ));

    // In repr(u8) the Byte payload follows the tag. In repr(C, u8)
    // the shared payload union starts at offset 4 for both variants.
    let src = "#[repr(u8)] enum V { Byte(u8), Word(u32) }
        #[no_mangle] pub fn f(v:&V)->u8 { match v { V::Byte(b) => *b, V::Word(_) => 0 } }";
    // ldrb r1,[r0]; cmp r1,#0; bne 1f; ldrb r0,[r0,#1]; bx lr; 1: movs r0,#0; bx lr
    let load = &[
        0x01, 0x78, 0x00, 0x29, 0x01, 0xd1, 0x40, 0x78, 0x70, 0x47, 0x00, 0x20, 0x70, 0x47,
    ];
    assert_eq!(borrowed(src, load), Status::Proved);
    assert!(matches!(
        borrowed(&src.replace("repr(u8)", "repr(u8, C)"), load),
        Status::Mismatch(_)
    ));
}

#[test]
fn enum_layout_does_not_imply_a_calling_convention() {
    for function in [
        "fn f(v: V) -> u32 { 42 }",
        "extern \"C\" fn f(v: V) -> u32 { 42 }",
        "fn f(v: &V) -> V { V::Byte(7) }",
        "fn f(v: &V) -> u8 { match v { V::Byte(mut n) => n, _ => 0 } }",
        "fn f(v: &V) -> u8 { match v { V::Byte(ref n) => *n, _ => 0 } }",
    ] {
        let src = format!("#[repr(C, u8)] enum V {{ Byte(u8), Word(u32) }} #[no_mangle] pub {function}");
        assert!(matches!(borrowed(&src, &[0x70, 0x47]), Status::Unsupported(_)), "{src}");
    }
}

#[test]
fn borrowed_payload_writes_are_observable() {
    let src = "#[repr(u8)] enum V { Byte(u8), Empty }
        #[no_mangle] pub fn f(v:&mut V) { if let V::Byte(n) = v { *n ^= 1; } }";
    for pattern in [
        "V::Byte(n) = v",
        "V::Byte(ref mut n) = *v",
        "&mut V::Byte(ref mut n) = v",
    ] {
        let src = src.replace("V::Byte(n) = v", pattern);
        assert!(
            matches!(borrowed(&src, &[0x70, 0x47]), Status::Mismatch(_)),
            "{pattern}"
        );
    }
}

#[test]
fn invalid_discriminants_and_unrepresented_borrows_are_rejected() {
    for decl in [
        "#[repr(u8)] enum V { Byte(u8) = 255, Empty }",
        "#[repr(i8)] enum V { Byte(u8) = 127, Empty }",
        "#[repr(u8)] enum V { Byte(u8) = 3, Empty = 3 }",
        "#[repr(C)] enum V { Byte(u8), Empty }",
        "#[repr(C, u8, i16)] enum V { Byte(u8), Empty }",
    ] {
        let src = format!("{decl} #[no_mangle] pub fn f(v:&V) {{}}");
        assert!(
            matches!(borrowed(&src, &[0x70, 0x47]), Status::Unsupported(_)),
            "{decl}"
        );
    }
}

#[test]
fn rustc_enum_assignments() {
    rust_source::check_fixture("rust_enum_writes", 12);
}

fn store(src: &str, code: &[u8]) -> Status {
    let src = format!(
        "#[repr(u8)] enum V {{ Byte(u8) = 1, Word(u32) = 4, Idle = 9 }}
         #[no_mangle] pub fn f(v:&mut V, n:u32) {{ {src} }}"
    );
    report(&src, code).status
}

#[test]
fn assignment_compares_only_the_new_tag_and_active_payload() {
    let byte = "*v = V::Byte(n as u8);";
    // movs r2,#1; strb r2,[r0]; strb r1,[r0,#1]; bx lr
    let narrow = &[1, 0x22, 2, 0x70, 0x41, 0x70, 0x70, 0x47];
    assert_eq!(store(byte, narrow), Status::Proved);
    // A pair of word stores can change every inactive or padding byte.
    let wide = &[1, 0x22, 2, 0x60, 0x41, 0x70, 0x42, 0x60, 0x70, 0x47];
    assert_eq!(store(byte, wide), Status::Proved);
    for (index, change) in [(0, 4), (4, 0x42), (6, 0x82)] {
        // Wrong tag, wrong active byte, store beyond the object.
        let mut bad = *wide;
        bad[index] = change;
        assert!(matches!(store(byte, &bad), Status::Mismatch(_)), "{index}");
    }
    assert!(matches!(store(byte, &[0x70, 0x47]), Status::Mismatch(_)));
    assert!(matches!(store("*v = V::Word(n);", narrow), Status::Mismatch(_)));
    // A replacement can invalidate bytes that were initialized earlier.
    assert_eq!(store("*v = V::Word(n); *v = V::Byte(n as u8);", narrow), Status::Proved);
}

#[test]
fn assignment_checks_word_payload_and_ignores_internal_padding() {
    // Store the tag as a whole word, clearing the padding before Word.
    let wide = &[4, 0x22, 2, 0x60, 0x41, 0x60, 0x70, 0x47];
    let word = "*v = V::Word(n);";
    assert_eq!(store(word, wide), Status::Proved);
    let mut narrow = *wide;
    narrow[3] = 0x70;
    assert_eq!(store(word, &narrow), Status::Proved);
    // Keep the low two bytes, omit the high two.
    narrow[5] = 0x80;
    narrow[4] = 0x81;
    assert!(matches!(store(word, &narrow), Status::Mismatch(_)));
    // A unit variant can leave all previous payload bytes untouched.
    let idle = &[9, 0x22, 2, 0x70, 0x70, 0x47];
    assert_eq!(store("*v = V::Idle;", idle), Status::Proved);
    assert!(matches!(store("*v = V::Idle;", &[0x70, 0x47]), Status::Mismatch(_)));
}

#[test]
fn every_named_field_is_observable() {
    let src = "#[repr(u8)] enum V { Frame { kind:u8, count:u16, data:u32 } = 7, Idle = 12 }
        #[no_mangle] pub fn f(v:&mut V, kind:u8, count:u16, data:u32) {
            *v = V::Frame { data, kind, count };
        }";
    // strb r1,[r0,#1]; strh r2,[r0,#2]; str r3,[r0,#4]; movs r1,#7; strb r1,[r0]; bx lr
    let code = [0x41, 0x70, 0x42, 0x80, 0x43, 0x60, 7, 0x21, 1, 0x70, 0x70, 0x47];
    let f = report(src, &code);
    assert_eq!(f.status, Status::Proved);
    assert!(f.assumes.iter().all(|s| !s.contains("valid discriminants")));
    for offset in [0, 2, 4, 8] {
        let mut bad = code;
        bad[offset..offset + 2].copy_from_slice(&[0, 0x46]); // mov r0,r0
        assert!(matches!(report(src, &bad).status, Status::Mismatch(_)), "{offset}");
    }
}

#[test]
fn copying_reads_only_active_fields() {
    let src = "#[derive(Clone,Copy)] #[repr(u8)] enum V { Flag(bool), Byte(u8) }
        #[no_mangle] pub fn f(dst:&mut V, src:&V) { *dst = *src; }";
    // ldrb r2,[r1]; ldrb r3,[r1,#1]; strb r2,[r0]; strb r3,[r0,#1]; bx lr
    let copy = &[0x0a, 0x78, 0x4b, 0x78, 0x02, 0x70, 0x43, 0x70, 0x70, 0x47];
    assert_eq!(borrowed(src, copy), Status::Proved);
    // lsls r3,#31; lsrs r3,#31 keeps only the low bit of the payload.
    let mask = &[
        0x0a, 0x78, 0x4b, 0x78, 0xdb, 0x07, 0xdb, 0x0f, 0x02, 0x70, 0x43, 0x70, 0x70, 0x47,
    ];
    assert!(matches!(borrowed(src, mask), Status::Mismatch(_)));
    let flag = src.replace("Flag(bool), Byte(u8)", "Flag(bool) = 13");
    assert_eq!(borrowed(&flag, mask), Status::Proved);
    assert!(matches!(borrowed(&flag, &[0x70, 0x47]), Status::Mismatch(_)));
}

#[test]
fn enum_copy_does_not_require_reproducing_source_padding() {
    let src = "#[derive(Clone,Copy)] #[repr(u8)] enum V { Word(u32) = 4 }
        #[no_mangle] pub fn f(dst:&mut V, src:&V) { *dst = *src; }";
    // Copy only the payload and clear the padding in the tag word.
    let code = [0x4a, 0x68, 0x42, 0x60, 4, 0x22, 0x02, 0x60, 0x70, 0x47];
    assert_eq!(borrowed(src, &code), Status::Proved);
    let mut bad = code;
    bad[4] = 5;
    assert!(matches!(borrowed(src, &bad), Status::Mismatch(_)));
    assert!(matches!(borrowed(src, &code[4..]), Status::Mismatch(_)));
}

#[test]
fn mixed_representation_checks_all_tag_bytes_and_the_shared_offset() {
    let src = "#[repr(C, u16)] enum V { Number(u32), Error(u8) = 513 }
        #[no_mangle] pub fn f(v:&mut V, n:u8) { *v = V::Error(n); }";
    // movs r2,#2; lsls r2,#8; adds r2,#1; strh r2,[r0]; strb r1,[r0,#4]; bx lr
    let code = [2, 0x22, 0x12, 2, 1, 0x32, 2, 0x80, 1, 0x71, 0x70, 0x47];
    assert_eq!(report(src, &code).status, Status::Proved);
    for (index, replacement) in [(0, 1), (4, 2), (7, 0x70), (8, 0x41)] {
        let mut bad = code;
        bad[index] = replacement;
        assert!(matches!(report(src, &bad).status, Status::Mismatch(_)), "{index}");
    }
}
