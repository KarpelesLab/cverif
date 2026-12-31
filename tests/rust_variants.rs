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
    let expected = src.replace("Done =", "#[expect(missing_docs)] Done =");
    assert_eq!(check(&expected), Status::Proved);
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
        "enum A { #[expect::attribute] Value, Known } use A::*;",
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

fn check_enum_mutations(image: &Image, src: &str, changes: &[(&str, &str, &str)]) {
    check_mutations_with(image, src, &Default::default(), changes)
}

fn check_mutations_with(image: &Image, src: &str, options: &cverif::c::Options, changes: &[(&str, &str, &str)]) {
    for &(function, old, new) in changes {
        assert!(src.contains(old), "{function} missing {old}");
        let p = cverif::c::parse_text("abi.rs", &src.replace(old, new), options).unwrap();
        let mut opts = cverif::verify::Options::default();
        opts.only.push(function.into());
        let r = verify(&p, image, &opts).funcs.remove(0);
        assert!(
            matches!(r.status, Status::Mismatch(_)),
            "{function} {new} {:?}",
            r.status
        );
    }
}

#[test]
fn rustc_data_enum_abi() {
    rust_source::check_fixture_with("rust_enum_abi", 12, |image| {
        let src = include_str!("corpus/rust_enum_abi.rs");
        check_enum_mutations(
            image,
            src,
            &[
                ("native_word", "n ^ x", "n ^ x ^ 2"),
                ("word_on_stack", "c ^ n", "b ^ n"),
                ("c_word", "wrapping_add(x)", "wrapping_sub(x)"),
                ("native_byte", "=> n,", "=> n & 1,"),
                ("c_byte", "=> Byte::Empty", "=> Byte::Number(0)"),
                ("reverse_three", "Triple::Values(b, a)", "Triple::Values(a, b)"),
                ("native_shared", "value ^ 7", "value ^ 8"),
                ("native_shared", "Shared::Byte(b ^ 2)", "Shared::Byte(b)"),
                ("c_shared", "value ^ b", "value ^ a"),
                ("native_wide", "n ^ x as u64", "n ^ x as u64 ^ 0x100000000"),
                ("c_wide", "=> x as u64", "=> 3u64"),
                ("long_tag", "0x1_0000_0000", "0x1_0000_0001"),
                ("float_sample", "Value(-x)", "Value(x)"),
            ],
        );
    });
}

#[test]
fn borrowed_pattern_modifiers_still_need_an_explicit_dereference() {
    for function in [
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

#[test]
fn native_enum_tag_and_payload_are_independent() {
    let src = "#[repr(u8)] enum V { Empty, Number(u8) }
        #[no_mangle] pub fn f(v:V)->V { v }";
    let unchanged = &[0x70, 0x47]; // bx lr
    let plus_two = &[2, 0x30, 0x70, 0x47]; // adds r0, #2
    let plus_one = &[1, 0x30, 0x70, 0x47];
    let changed_payload = &[1, 0x31, 0x70, 0x47];
    let r = report(src, unchanged);
    assert_eq!(r.status, Status::Proved);
    assert!(r.assumes.iter().any(|s| s.contains("native data enums")));
    assert!(r.assumes.iter().any(|s| s.contains("valid discriminants")));
    // Only the low bit of a returned native u8 tag in 0..=1 matters.
    assert_eq!(report(src, plus_two).status, Status::Proved);
    for code in [plus_one, changed_payload] {
        assert!(matches!(report(src, code).status, Status::Mismatch(_)));
    }
    for src in [src.replace("repr(u8)", "repr(i8)"), src.replace("Empty,", "Empty = 3,")] {
        assert!(matches!(report(&src, plus_two).status, Status::Mismatch(_)));
    }
    // An inactive payload may contain anything, even if the caller passed a value.
    let empty = src.replace("{ v }", "{ V::Empty }");
    assert_eq!(report(&empty, &[0, 0x20, 0x70, 0x47]).status, Status::Proved);
}

#[test]
fn c_enum_returns_the_packed_tag_and_payload() {
    let src = "#[repr(u8)] enum V { Empty, Number(u8) }
        #[no_mangle] pub extern \"C\" fn f(v:V)->V { v }";
    // Changing r1 does nothing. Changing bit 1 of r0 corrupts the
    // tag, bit 8 alters a live payload and bit 16 is beyond the value.
    let r = report(src, &[1, 0x31, 0x70, 0x47]);
    assert_eq!(r.status, Status::Proved);
    assert!(r.assumes.iter().any(|s| s.contains("AAPCS aggregates")));
    assert!(matches!(
        report(src, &[2, 0x30, 0x70, 0x47]).status,
        Status::Mismatch(_)
    ));
    // movs r1,#1; lsls r1,r1,#8 or #16; eors r0,r1; bx lr
    let toggle = |shift| report(src, &[1, 0x21, 0x09, shift, 0x48, 0x40, 0x70, 0x47]).status;
    assert!(matches!(toggle(2), Status::Mismatch(_)));
    assert_eq!(toggle(4), Status::Proved);
}

#[test]
fn native_enum_checks_only_active_input_restrictions() {
    // mov r0,r1; bx lr
    let byte = &[8, 0x46, 0x70, 0x47];
    let src = "#[repr(u8)] enum V { Flag(bool), Byte(u8) }
        #[no_mangle] pub fn f(v:V)->u8 {
            match v { V::Flag(b) => b as u8, V::Byte(n) => n }
        }";
    assert_eq!(report(src, byte).status, Status::Proved);
    let wrong = src.replace("=> n", "=> n & 1");
    assert!(matches!(report(&wrong, byte).status, Status::Mismatch(_)));
    // A bool payload in a scalar pair still uses all eight bits of r1.
    let src = "#[repr(u8)] enum V { Empty, Flag(bool) }
        #[no_mangle] pub fn f(v:V)->V { v }";
    assert!(matches!(
        report(src, &[2, 0x31, 0x70, 0x47]).status,
        Status::Mismatch(_)
    ));
}

#[test]
fn native_enum_float_payload_register_depends_on_float_abi() {
    let src = "#[repr(u8)] enum V { Empty, Number(f32) }
        #[no_mangle] pub fn f(v:V)->V { v }";
    let p = cverif::rust::parse_text("abi.rs", src).unwrap();
    let mut image = Image::from_raw(&[1, 0x31, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |image: &Image| verify(&p, image, &Default::default()).funcs.remove(0).status;
    assert!(matches!(check(&image), Status::Mismatch(_)));
    image.hard_float = true;
    assert_eq!(check(&image), Status::Proved);
}

#[test]
fn unsupported_enum_signature_shapes_stay_rejected() {
    for src in [
        "#[repr(u8)] enum V { A(), B{} }",
        "#[repr(C)] enum V { A(u32), B }",
        "#[repr(u8)] enum V { A([u8; 0]), B }",
        "struct S(u8); #[repr(u8)] enum V { A(S), B }",
        "#[repr(C, align(16))] struct S(u16); #[repr(u8)] enum V { A(S), B }",
        "#[repr(C)] struct S(*const u8); #[repr(u8)] enum V { A(S), B }",
    ] {
        let src = format!("{src} #[no_mangle] pub fn f(v:V)->V {{ v }}");
        assert!(
            matches!(report(&src, &[0x70, 0x47]).status, Status::Unsupported(_)),
            "{src}"
        );
    }
}

#[test]
fn identity_assumes_only_the_declared_tags_and_live_values() {
    let src = "#[repr(u8)] enum V { Flag(bool), Byte(u8) }
        #[no_mangle] pub fn f(v:V)->V { v }";
    // cmp r0,#0; bne 1f; movs r2,#1; ands r1,r2; 1: bx lr
    // There is no match (or other typed field read) in this source.
    let mut binary = [0, 0x28, 1, 0xd1, 1, 0x22, 0x11, 0x40, 0x70, 0x47];
    assert_eq!(report(src, &binary).status, Status::Proved);
    binary[3] = 0xd0; // beq, now incorrectly masks the Byte field
    assert!(matches!(report(src, &binary).status, Status::Mismatch(_)));

    let src = src.replace("Flag(bool), Byte(u8)", "Flag(bool) = 4, Byte(u8) = 6");
    // movs r2,#6; ands r0,r2; bx lr
    let mask = |m| report(&src, &[m, 0x22, 0x10, 0x40, 0x70, 0x47]).status;
    assert_eq!(mask(6), Status::Proved);
    assert!(matches!(mask(4), Status::Mismatch(_)));
}

#[test]
fn indirect_return_requires_only_the_active_bytes_within_the_buffer() {
    for abi in ["", "extern \"C\""] {
        let src = format!(
            "#[repr(C, u8)] enum V {{ Byte(u8), Word(u32) }}
             #[no_mangle] pub {abi} fn f(x:u32)->V {{ V::Byte(x as u8) }}"
        );
        // movs r2,#0; strb r2,[r0]; strb r1,[r0,#4]; bx lr
        let code = [0, 0x22, 2, 0x70, 1, 0x71, 0x70, 0x47];
        assert_eq!(report(&src, &code).status, Status::Proved);
        let mut wrong = code;
        wrong[4] = 0x41; // missing the active byte at offset 4
        assert!(matches!(report(&src, &wrong).status, Status::Mismatch(_)));
        // An extra store right after the 8-byte buffer.
        let mut outside = code.to_vec();
        outside.splice(6..6, [1, 0x72]);
        assert!(matches!(report(&src, &outside).status, Status::Mismatch(_)));
    }
}

#[test]
fn rustc_aggregate_enum_payloads() {
    rust_source::check_fixture_with("rust_enum_aggregates", 13, |image| {
        let src = include_str!("corpus/rust_enum_aggregates.rs");
        check_enum_mutations(
            image,
            src,
            &[
                ("flip", "[bytes[1], bytes[0]]", "[bytes[0], bytes[1]]"),
                ("sample", "bytes[4]", "bytes[3]"),
                ("sample", "data[0] ^ data[1]", "data[1] ^ data[1]"),
                ("packet", "[x, 42]", "[x, 43]"),
                ("change", "data[1] ^=", "data[0] ^="),
                ("decode", "record.1[1]", "record.1[2]"),
                ("adjust", "r.0.kind ^= x", "r.0.kind ^= 0"),
                ("write_header", "[3, b, 17]", "[3, b, 18]"),
                ("get_single", "=> s.0", "=> s.0 ^ 1"),
                ("get_word", "=> w.0", "=> w.0 ^ 2"),
                ("get_array", "=> a[0]", "=> a[0] ^ 4"),
                ("local_array", "=> a[1]", "=> a[0]"),
                ("packed", "=> p.0 as u32", "=> p.0 as u32 ^ 1"),
                ("aligned", "x ^ a.0", "x ^ a.0 ^ 3"),
            ],
        );
    });
}

#[test]
fn nested_bool_array_validity_is_guarded_by_the_discriminant() {
    for abi in ["", "extern \"C\""] {
        let src = format!(
            "#[repr(C)] struct Flags([bool; 2]);
             #[repr(u8)] enum V {{ Flags(Flags), Raw([u8; 2]) }}
             #[no_mangle] pub {abi} fn f(v:V)->V {{ v }}"
        );
        // lsls r2,r0,#31; bmi 1f; movs r1,#2; lsls r1,r1,#16; bics r0,r1; 1: bx lr
        // Bit 17 is always zero for a bool and unrestricted for a raw byte.
        let mut code = [0xc2, 7, 2, 0xd4, 2, 0x21, 9, 4, 0x88, 0x43, 0x70, 0x47];
        assert_eq!(report(&src, &code).status, Status::Proved);
        code[3] = 0xd5; // bpl, mask the raw byte instead
        assert!(matches!(report(&src, &code).status, Status::Mismatch(_)));
    }
}

#[test]
fn nested_struct_assignment_and_return_leave_padding_unobserved() {
    let decl = "#[repr(C)] #[derive(Copy, Clone)] struct Header(u8,u16);
        #[repr(u8)] #[derive(Copy, Clone)] enum V { Data(Header), Empty }";
    // Copy the tag at 0, the byte at 2 and halfword at 4. The
    // enclosing enum has padding at 1 and Header has padding at 3.
    for function in ["fn f(v:V)->V { v }", "fn f(d:&mut V,s:&V) { *d = *s; }"] {
        let src = format!("{decl} #[no_mangle] pub {function}");
        let mut code = [
            0x0a, 0x78, 2, 0x70, 0x8a, 0x78, 0x82, 0x70, 0x8a, 0x88, 0x82, 0x80, 0x70, 0x47,
        ];
        assert_eq!(report(&src, &code).status, Status::Proved, "{function}");
        code[4] = 0xca; // copy the padding byte instead of the first field
        assert!(matches!(report(&src, &code).status, Status::Mismatch(_)));
    }
    // A direct constructor can also receive an existing padded record.
    let src = format!("{decl} #[no_mangle] pub fn f(d:&mut V,s:&Header) {{ *d = V::Data(*s); }}");
    let code = [
        0x0a, 0x78, 0x4b, 0x88, 0x82, 0x70, 0x83, 0x80, 0, 0x22, 2, 0x70, 0x70, 0x47,
    ];
    assert_eq!(report(&src, &code).status, Status::Proved);
}

#[test]
fn exclusive_record_borrows_apply_only_to_explicit_inputs() {
    let zero = &[0, 0x20, 0x70, 0x47];
    let src = "#[no_mangle] pub fn f(a:&mut u128,b:&u128)->bool {
        core::ptr::from_mut(a).addr().wrapping_sub(core::ptr::from_ref(b).addr()) == 8
    }";
    for src in [
        src.to_owned(),
        src.replace("a:&mut u128,b:&u128", "a:&u128,b:&mut u128")
            .replace("from_mut(a)", "from_ref(a)")
            .replace("from_ref(b)", "from_mut(b)"),
        src.replace("u128", "[u32;4]"),
    ] {
        let f = report(&src, zero);
        assert_eq!(f.status, Status::Proved, "{src}: {f:?}");
        assert!(f.assumes.iter().any(|s| s.contains("disjoint byte ranges")), "{f:?}");
    }
    for changed in [
        src.replace("&mut u128", "&u128").replace("from_mut", "from_ref"),
        src.replace("b:&u128", "b:*const u128")
            .replace("core::ptr::from_ref(b)", "b"),
        src.replace("== 8", "== 16"),
        src.replace("&mut u128", "&u128")
            .replace("from_mut", "from_ref")
            .replace("b:&u128", "b:&u128,c:&mut u128"),
    ] {
        let f = report(&changed, zero);
        assert!(matches!(f.status, Status::Mismatch(_)), "{changed}: {f:?}");
    }
}

#[test]
fn exclusive_array_borrows_use_each_arguments_byte_length() {
    let zero = &[0, 0x20, 0x70, 0x47];
    let src = "#[no_mangle] pub fn f(a:&mut [u8;3], b:&[u16;3])->bool {
        core::ptr::from_mut(a).addr().wrapping_sub(core::ptr::from_ref(b).addr()) == 5
    }";
    let reverse = src.replace("== 5", "== 0xfffffffe");
    for source in [src, &reverse] {
        let f = report(source, zero);
        assert_eq!(f.status, Status::Proved, "{f:?}");
        assert!(f.assumes.iter().any(|s| s.contains("fixed numeric arrays")), "{f:?}");
    }
    // Exactly adjacent arrays, shared references, raw pointers and empty
    // arrays must not lose possible inputs. A byte distance of three
    // before the larger array is valid, as is six bytes after it.
    for changed in [
        src.replace("== 5", "== 6"),
        reverse.replace("0xfffffffe", "0xfffffffd"),
        src.replace("&mut ", "&").replace("from_mut", "from_ref"),
        src.replace("b:&[u16;3]", "b:*const [u16;3]")
            .replace("core::ptr::from_ref(b)", "b"),
        "#[no_mangle] fn f(a:&mut [u8;0], b:&[u8;3])->bool { a.as_ptr() == b.as_ptr() }".into(),
    ] {
        let f = report(&changed, zero);
        assert!(matches!(f.status, Status::Mismatch(_)), "{changed}: {f:?}");
    }
}

#[test]
fn enum_payloads_cannot_hide_a_destructor() {
    for repr in ["", "#[repr(u8)]"] {
        let src = format!(
            "#[repr(C)] struct Guard(u8);
             impl Drop for Guard {{ fn drop(&mut self) {{}} }}
             {repr} enum V {{ Empty, Data(Guard) }}"
        );
        assert!(cverif::rust::parse_text("drop.rs", &src).is_err());
    }
}

#[test]
fn packed_payload_validity_spans_three_input_words() {
    let src = "#[repr(u64)] enum Key { A = 1, B = 0x8000000000000001 }
        #[repr(C, packed)] struct Packed(Key);
        #[repr(u8)] enum V { Key(Packed), Bytes([u8; 8]) }
        #[no_mangle] pub fn f(v:V)->V { v }";
    // Copy bytes 0..8 from r1 to r0, then retain only bit 7 in byte 8
    // on the Key path. That byte contains the top bits of the u64 at 1.
    let check = |branch, mask| {
        let mut code = Vec::new();
        for off in 0..8u16 {
            code.extend((0x780a | (off << 6)).to_le_bytes()); // ldrb r2,[r1,#off]
            code.extend((0x7002 | (off << 6)).to_le_bytes()); // strb r2,[r0,#off]
        }
        code.extend([
            0x0a, 0x7a, 0x0b, 0x78, 0, 0x2b, 1, branch, mask, 0x23, 0x1a, 0x40, 2, 0x72, 0x70, 0x47,
        ]);
        report(src, &code).status
    };
    assert_eq!(check(0xd1, 128), Status::Proved);
    // Discarding bit 7 loses a valid Key. Reversing the branch
    // instead discards high bits of the unrestricted Bytes variant.
    assert!(matches!(check(0xd1, 0), Status::Mismatch(_)));
    assert!(matches!(check(0xd0, 128), Status::Mismatch(_)));
}

fn thumb_target() -> cverif::c::Options {
    let mut options = cverif::c::Options::default();
    for flag in ["target_arch=\"arm\"", "target_os=\"none\"", "target_abi=\"eabi\""] {
        options.rust.add_cfg(flag).unwrap();
    }
    options
}

#[test]
fn rustc_nested_enums() {
    let options = thumb_target();
    rust_source::check_fixture_configured("rust_enum_nested", 14, &options, |image| {
        check_mutations_with(
            image,
            include_str!("corpus/rust_enum_nested.rs"),
            &options,
            &[
                ("select", "Choice::Raw(n) => n", "Choice::Raw(n) => n & 1"),
                ("select", "=> bytes[1]", "=> bytes[0]"),
                (
                    "build",
                    "Tiny::Selected(Choice::Empty)",
                    "Tiny::Selected(Choice::Flag(false))",
                ),
                (
                    "build",
                    "Tiny::Selected(Choice::Raw(n))",
                    "Tiny::Selected(Choice::Raw(n ^ 3))",
                ),
                ("write_nested", "n ^ 12", "n ^ 13"),
                ("adjust_nested", "n ^ 42", "n ^ 43"),
                ("adjust_nested", "n ^ 13", "n ^ 14"),
                ("receive_nested", "n ^ salt", "n ^ 0"),
                ("change_nested", "*n ^= x", "*n ^= 0"),
                ("shared_code", "=> *n,", "=> *n ^ 1,"),
                ("three_levels", "*note as u32", "1u32"),
                ("two_arguments", "Raw(a)", "Raw(a ^ 1)"),
                ("two_arguments", "[b, 29]", "[b, 28]"),
                ("select_direct", "if b => 11", "if b => 10"),
                ("select_direct", "=> n ^ 31", "=> n ^ 30"),
                ("direct_update", "*n ^= x", "*n ^= 2"),
                ("explicit_update", "*word ^= 17", "*word ^= 16"),
                ("named_direct", "*n ^ *note as u32", "*n ^ 7"),
                ("siblings", "*x ^ *y", "*x ^ 3"),
                ("siblings", "=> *n ^ 3", "=> *n ^ 5"),
            ],
        );
    });
}

#[test]
fn implicit_c_enum_tags_require_explicit_target_configuration() {
    let src = "#[repr(C)] enum Item { A, B(u8) }
        #[repr(u8)] enum Outer { Item(Item), Gone }
        #[no_mangle] pub fn f(v:Outer)->Outer { v }";
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |options: &cverif::c::Options| {
        let p = cverif::c::parse_text("implicit.rs", src, options).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0)
    };
    assert!(matches!(check(&Default::default()).status, Status::Unsupported(_)));
    let mut opts = thumb_target();
    let r = check(&opts);
    assert_eq!(r.status, Status::Proved);
    assert!(r.assumes.iter().any(|a| a.contains("short enum tags")));
    opts.short_enums = Some(false);
    assert!(matches!(check(&opts).status, Status::Unsupported(_)));
    opts.short_enums = None;
    opts.rust.cfg.remove("target_abi=\"eabi\"");
    assert!(matches!(check(&opts).status, Status::Unsupported(_)));
    opts.rust.add_cfg("target_abi=\"eabihf\"").unwrap();
    assert_eq!(check(&opts).status, Status::Proved);
    opts.rust.add_cfg("target_os=\"linux\"").unwrap();
    assert!(matches!(check(&opts).status, Status::Unsupported(_)));
}

#[test]
fn inner_tag_and_bool_are_restricted_only_in_the_parent_variant() {
    for abi in ["", "extern \"C\""] {
        let src = format!(
            "#[repr(u8)] enum Inner {{ Empty = 4, Flag(bool) = 6 }}
             #[repr(u8)] enum Outer {{ Wrap(Inner), Bytes([u8; 2]) }}
             #[no_mangle] pub {abi} fn f(v:Outer)->Outer {{ v }}"
        );
        // lsls r2,r0,#31; bmi 1f; movs r1,#mask; lsls r1,r1,#8 or #16;
        // bics r0,r1; 1: bx lr
        let clear = |branch, mask, shift| {
            let code = [0xc2, 7, 2, branch, mask, 0x21, 9, shift, 0x88, 0x43, 0x70, 0x47];
            report(&src, &code).status
        };
        // The inner tag can only be 4 or 6. The byte at offset two
        // holds a valid bool on the Flag path and is dead on Empty.
        assert_eq!(clear(0xd4, 1, 2), Status::Proved);
        assert_eq!(clear(0xd4, 2, 4), Status::Proved);
        assert!(matches!(clear(0xd4, 2, 2), Status::Mismatch(_)));
        assert!(matches!(clear(0xd4, 1, 4), Status::Mismatch(_)));
        // Both bytes are unrestricted in the Bytes variant.
        assert!(matches!(clear(0xd5, 1, 2), Status::Mismatch(_)));
        assert!(matches!(clear(0xd5, 2, 4), Status::Mismatch(_)));
    }
}

#[test]
fn nested_assignment_copies_only_live_bytes() {
    let src = "#[derive(Copy,Clone)] #[repr(u8)] enum I { Empty, Number(u8) }
        #[derive(Copy,Clone)] #[repr(u8)] enum O { Gone, Wrap(I) }
        #[no_mangle] pub fn f(dst:&mut O,src:&O) { *dst = *src; }";
    // Snapshot all three bytes, then write the tag. Write the inner
    // tag only for Wrap and the payload only for Wrap(Number(_)).
    let mut code = [
        0x0a, 0x78, 0x4b, 0x78, 0x89, 0x78, 2, 0x70, 0, 0x2a, 3, 0xd0, 0x43, 0x70, 0, 0x2b, 0, 0xd0, 0x81, 0x70, 0x70,
        0x47,
    ];
    assert_eq!(report(src, &code).status, Status::Proved);
    code[18] = 0x83;
    assert!(matches!(report(src, &code).status, Status::Mismatch(_)));
}

#[test]
fn unknown_inner_layout_cannot_cross_an_explicit_outer_boundary() {
    let src = "enum Inner { Empty, Data(u32) }
        #[repr(C, u16)] enum Outer { Gone, Wrap(Inner) }
        #[no_mangle] pub fn f(v:&Outer)->u32 { 0 }";
    assert!(matches!(
        report(src, &[0, 0x20, 0x70, 0x47]).status,
        Status::Unsupported(_)
    ));
}

#[test]
fn direct_nested_matches_do_not_constrain_other_payloads() {
    let src = "#[repr(u8)] enum I { A, B(bool) }
        #[repr(u8)] enum O { Inner(I), Raw([u8;2]) }
        #[no_mangle] pub fn f(v:O)->u8 {
          match v { O::Inner(I::A) => 0, O::Inner(I::B(_)) => 1, O::Raw(data) => data[0] }
        }";
    // lsrs r0,r0,#8; bx lr
    let code = &[0, 0x0a, 0x70, 0x47];
    assert_eq!(report(src, code).status, Status::Proved);
    let wrong = src.replace("data[0]", "data[0] & 1");
    assert!(matches!(report(&wrong, code).status, Status::Mismatch(_)));
    for wrong in [
        src.replace("O::Inner(I::A) => 0,", ""),
        src.replace("I::B(_)) => 1", "I::B(b)) if b => 1"),
        src.replace("O::Inner(I::A)", "O::Inner(O::Inner(_))"),
    ] {
        assert!(matches!(report(&wrong, code).status, Status::Unsupported(_)), "{wrong}");
    }
}

#[test]
fn sibling_patterns_must_cover_every_combination() {
    let src = "#[repr(u8)] enum I { Empty, Data(u8) }
        #[repr(u8)] enum O { Both(I,I), None }
        #[no_mangle] pub fn f(v:&O)->u8 {
            match v {
                O::Both(I::Data(_), _) => 0,
                O::Both(_, I::Data(_)) => 0,
                O::None => 0,
                O::Both(I::Empty, I::Empty) => 0,
            }
        }";
    let code = &[0, 0x20, 0x70, 0x47];
    assert_eq!(report(src, code).status, Status::Proved);
    let missing = src.replace("O::Both(I::Empty, I::Empty) => 0,", "");
    assert!(matches!(report(&missing, code).status, Status::Unsupported(_)));
}

#[test]
fn rustc_enum_scalar_patterns() {
    rust_source::check_fixture_with("rust_enum_patterns", 6, |image| {
        check_enum_mutations(
            image,
            include_str!("corpus/rust_enum_patterns.rs"),
            &[
                ("classify", "i8 = -10", "i8 = -9"),
                ("classify", "if n != 0", "if n != 1"),
                ("classify", "8..) => 2", "8..) => 5"),
                ("state", "ready: true", "ready: _"),
                ("state", "Mode::Manual", "Mode::Manual | Mode::Auto"),
                ("state", "RESUME | 27", "RESUME | 28"),
                ("state", "b'A'..=b'Z'", "b'A'..b'Z'"),
                ("adjust", "8..=limits::RESUME", "8..limits::RESUME"),
                ("adjust", "*n ^= delta", "*n ^= 0"),
                ("raw", "0x8000_0000..=", "0x8000_0001..="),
                ("plane", "=> 5,", "=> 7,"),
                ("upper", "0x8000_0000_0000_0000", "0x8000_0000_0000_0001"),
            ],
        );
    });
}

#[test]
fn sibling_fields_and_ranges_must_be_exhaustive() {
    let src = "#[repr(u8)] enum V { Pair(i8, bool), Empty }
        #[no_mangle] pub fn f(v:&V)->u8 {
            match v {
                V::Pair(..0, true) => 0,
                V::Pair(0..=7, _) => 0,
                V::Pair(8.., true) => 0,
                V::Pair(_, false) => 0,
                V::Empty => 0,
            }
        }";
    let code = &[0, 0x20, 0x70, 0x47];
    assert_eq!(report(src, code).status, Status::Proved);
    for incomplete in [
        src.replace("0..=7", "0..7"),
        src.replace("_, false", "1.., false"),
        src.replace("..0, true", "..0, false"),
        src.replace("8.., true)", "8.., true) if true"),
        src.replace("0..=7", "7..0"),
        src.replace("8.., true", "8u32.., true"),
    ] {
        assert!(
            matches!(report(&incomplete, code).status, Status::Unsupported(_)),
            "{incomplete}"
        );
    }
}

#[test]
fn bool_patterns_leave_an_inactive_byte_unrestricted() {
    let src = "#[repr(u8)] enum V { Flag(bool), Byte(u8) }
        #[no_mangle] pub fn f(v:&V)->u8 {
          match v { V::Flag(true) => 1, V::Flag(false) => 0, V::Byte(n) => *n }
        }";
    // ldrb r0,[r0,#1]; bx lr
    let code = &[0x40, 0x78, 0x70, 0x47];
    assert_eq!(report(src, code).status, Status::Proved);
    assert!(matches!(
        report(&src.replace("=> *n", "=> *n & 1"), code).status,
        Status::Mismatch(_)
    ));
}

#[test]
fn rustc_tuple_matches() {
    rust_source::check_fixture_with("rust_tuple_matches", 9, |image| {
        check_enum_mutations(
            image,
            include_str!("corpus/rust_tuple_matches.rs"),
            &[
                ("pair_ranges", "x != 4", "x != 5"),
                ("pair_ranges", "0 | 12", "0 | 11"),
                ("tuple_update", "*b ^= 9", "*b ^= 8"),
                ("tuple_update", "*a ^= *b", "*a ^= 0"),
                ("tuple_explicit", "n @ 4..", "n @ 5.."),
                ("tuple_temporary", "z ^ p.0", "z ^ p.1"),
                ("tuple_nested", "b'0'..=b'9'", "b'0'..b'9'"),
                ("tuple_nested", "n ^ 42", "n ^ 41"),
                ("tuple_enum", "n ^ 22", "n ^ 20"),
                ("tuple_enum", "Empty, _) => 15", "Empty, _) => 14"),
                ("tuple_order", "x ^= 7", "x ^= 6"),
                ("tuple_order", "n ^ 3", "n ^ 4"),
                ("tuple_matches", "2 | 7", "2 | 6"),
                ("tuple_guard", "p.1 ^= 19", "p.1 ^= 18"),
                ("tuple_guard", "match p {", "match { p } {"),
            ],
        );
    });
}

#[test]
fn tuple_patterns_need_complete_compatible_fields() {
    let src = "#[no_mangle] pub fn f(x:u8,y:bool)->u8 {
        match (x, y) { (0, true) => 0, (1.., true) => 0, (.., false) => 0 }
    }";
    let code = &[0, 0x20, 0x70, 0x47];
    assert_eq!(report(src, code).status, Status::Proved);
    for bad in [
        src.replace("1..", "2.."),
        src.replace("(0, true)", "(true, 0)"),
        src.replace("(.., false)", "(.., ..)"),
        src.replace("(.., false)", "(n, n)"),
        src.replace("(.., false)", "(_, false, _)"),
        src.replace("(.., false)", "(false,)"),
    ] {
        assert!(matches!(report(&bad, code).status, Status::Unsupported(_)), "{bad}");
    }
}

#[test]
fn rustc_tuple_conditions() {
    rust_source::check_fixture_with("rust_tuple_conditions", 14, |image| {
        check_enum_mutations(
            image,
            include_str!("corpus/rust_tuple_conditions.rs"),
            &[
                ("tuple_branch", "x ^= 11", "x ^= 10"),
                ("tuple_branch", "8 | 17", "8 | 16"),
                ("tuple_branch", "(x, { x ^= 11; x }, code)", "({ x ^= 11; x }, x, code)"),
                ("tuple_early", "*x ^= 3", "*x ^= 2"),
                ("tuple_early", "return *x ^ 7", "return *x ^ 6"),
                ("tuple_early", "*x ^= y", "*x ^= 0"),
                ("tuple_shadow", "return x ^ 13", "return y ^ 13"),
                ("tuple_shadow", "x ^ 129", "x ^ 128"),
                ("tuple_nested_let", "1..=LIMIT", "1..LIMIT"),
                ("tuple_nested_let", "n ^ code", "n ^ 0"),
                ("tuple_message", "Message::Flag(true)", "Message::Flag(false)"),
                ("tuple_implicit", "*n ^= 17", "*n ^= 16"),
                ("tuple_ref", "n @ 1..=4", "n @ 1..=3"),
                ("tuple_ref_copy", "*n ^= 22", "*n ^= 23"),
                ("tuple_ref_pattern", "&(11, y)", "&(12, y)"),
                ("tuple_typed", "(tag, 123)", "(tag, 122)"),
                ("tuple_iteration", "i != x", "i == x"),
                ("tuple_while", "n @ 1..=3", "n @ 1..=2"),
                ("tuple_overflow", "(sum, false)", "(sum, true)"),
                ("tuple_single", "n @ 1..=7,", "n @ 1..=8,"),
            ],
        );
    });
}

#[test]
fn tuple_condition_scope_and_type_errors_are_rejected() {
    let code = &[0, 0x20, 0x70, 0x47];
    for body in [
        "if let (0, n) = (x,y) { 0 } else { n }",
        "if let (0, n) = (x,y) {} n",
        "let (0, n) = (x,y) else { return n }; 0",
        "let (0, n) = (x,y) else {}; 0",
        "let (0, n) = (x,y) else { if y == 0 { return 0; } }; 0",
        "let (0, n) = x else { return 0 }; 0",
        "let (0, n, _) = (x,y) else { return 0 }; 0",
        "if let (0, n) = x { 0 } else { 0 }",
        "if let (0) = (x,) { 0 } else { 0 }",
        "if let (0, n, n) = (x,y,x) { 0 } else { 0 }",
        "if let (false, n) = (x,y) { 0 } else { 0 }",
        "if let &(0, n) = (x,y) { 0 } else { 0 }",
        "let p = (x,y); if let (0, ref n) = &p { 0 } else { 0 }",
        "if let (0, ref n) = (1u8, 2u8) { 0 } else { 0 }",
    ] {
        let src = format!("#[no_mangle] pub fn f(x:u8,y:u8)->u8 {{ {body} }}");
        let status = report(&src, code).status;
        assert!(matches!(status, Status::Unsupported(_)), "{body}: {status:?}");
    }
}

#[test]
fn failed_tuple_test_does_not_skip_or_repeat_the_initializer() {
    let src = "#[no_mangle] pub fn f(mut x:u32)->u32 {
        let (0, n) = (x, { x ^= 1; x }) else { return x ^ 1 };
        n ^ 1
    }";
    let code = &[0x70, 0x47];
    assert_eq!(report(src, code).status, Status::Proved);
    for wrong in ["return x", "return x ^ 2"] {
        assert!(matches!(
            report(&src.replace("return x ^ 1", wrong), code).status,
            Status::Mismatch(_)
        ));
    }
}

#[test]
fn rustc_derived_enum_comparisons() {
    let source = include_str!("corpus/rust_enum_comparisons.rs");
    rust_source::check_fixture_with("rust_enum_comparisons", 15, |image| {
        for (function, old, new) in [
            ("signed_lt", "a < b", "a >= b"),
            ("signed_ge", "a >= Alias::Warm", "a > Alias::Warm"),
            ("signed_ge", "Cold = -18", "Cold = -16"),
            ("signed_ne", "a != First", "a == First"),
            ("signed_ne", "Phase::Cold as First", "Phase::Warm as First"),
            ("equal_refs", "a == b", "a != b"),
            ("ordered_refs", "a > b", "a < b"),
            ("unsigned_le", "a <= b", "a > b"),
            ("unsigned_gt", "a > Code::Stop", "a >= Code::Stop"),
            ("equal_flag", "a == Flag::Set", "a == Flag::Clear"),
            ("wide_gt", "a > b", "a <= b"),
            ("big_le", "a <= b", "a > b"),
            ("nested_eq", "a == b", "a != b"),
            ("evaluate_once", "advance(x) > advance(x)", "advance(x) < advance(x)"),
            ("evaluate_once", "*x ^ 1", "*x ^ 2"),
            ("rank", "a.cmp(b)", "b.cmp(a)"),
            ("order_code", ".unwrap().is_ge()", ".unwrap().is_gt()"),
            ("order_first", "&Alias::Warm", "&Alias::Cold"),
        ] {
            assert!(source.contains(old));
            let p = cverif::rust::parse_text("comparisons.rs", &source.replace(old, new)).unwrap();
            let mut opts = cverif::verify::Options::default();
            opts.only.push(function.into());
            let result = verify(&p, image, &opts).funcs.remove(0);
            assert!(
                matches!(result.status, Status::Mismatch(_)),
                "{function} {new} {result:?}"
            );
        }
    });
}

fn enum_comparison_status(prefix: &str, signature: &str) -> Status {
    let src = format!("{prefix} #[no_mangle] fn f{signature}");
    let p = cverif::rust::parse_text("comparison.rs", &src).unwrap();
    let i = Image::from_raw(&[1, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn enum_operators_require_the_corresponding_builtin_derive() {
    let prefix = r#"
        mod other {
            #[repr(u8)] #[derive(PartialEq, PartialOrd)]
            pub enum Mode { Low = 1, High = 7 }
        }
        #[repr(u8)] enum Mode { Low = 1, High = 7 }
        type Alias = Mode;
    "#;
    let handwritten_eq = "impl PartialEq for Alias { fn eq(&self, _: &Self)->bool { false } }";
    let handwritten_ord = r#"
        impl PartialOrd for Alias {
            fn partial_cmp(&self,_:&Self)->Option<core::cmp::Ordering> { None }
            fn le(&self,_:&Self)->bool { false }
        }
    "#;
    let check = |traits: &str, custom: &str, f: &str| {
        let decl = prefix.replace("#[repr(u8)] enum", &format!("#[derive({traits})] #[repr(u8)] enum"));
        enum_comparison_status(&format!("{decl} {custom}"), f)
    };
    let same = "(a:Alias)->bool { a == a }";
    let order = "(a:Alias)->bool { a <= a }";
    assert_eq!(check("PartialEq", handwritten_ord, same), Status::Proved);
    assert_eq!(check("PartialOrd", handwritten_eq, order), Status::Proved);
    for f in [
        order,
        "(a:&Mode)->bool { a >= a }",
        "(a:Mode)->bool { a < a }",
        "(a:Mode)->bool { a > a }",
    ] {
        // Ord by itself must not override a manual PartialOrd.
        for traits in ["PartialEq", "PartialEq, Eq, Ord"] {
            let r = check(traits, handwritten_ord, f);
            assert!(matches!(r, Status::Unsupported(_)), "{traits} {f}: {r:?}");
        }
    }
    for f in [same, "(a:&Mode)->bool { a == a }", "(a:Mode)->bool { a != a }"] {
        let r = check("PartialOrd", handwritten_eq, f);
        assert!(matches!(r, Status::Unsupported(_)), "{f}: {r:?}");
    }
    // Inherent methods on an alias never change the operators. If an
    // unsupported owner spelling hides a method, do not assume that a
    // call using dot syntax instead invokes the derived trait.
    let traits = "PartialEq, Eq, PartialOrd, Ord";
    let hidden = r#"
        impl (Alias) {
            fn eq(&self, _: &Self)->bool { false }
            fn le(&self, _: &Self)->bool { false }
            fn cmp(&self, _: &Self)->core::cmp::Ordering { core::cmp::Ordering::Greater }
            fn partial_cmp(&self, _: &Self)->Option<core::cmp::Ordering> { None }
        }
    "#;
    assert_eq!(check(traits, hidden, same), Status::Proved);
    assert_eq!(check(traits, hidden, order), Status::Proved);
    assert_eq!(
        check(traits, hidden, "(a:Mode)->bool { Ord::cmp(&a,&a).is_eq() }"),
        Status::Proved
    );
    for (traits, f) in [
        ("PartialEq", "(a:Mode)->bool { a.partial_cmp(&a).is_some() }"),
        ("PartialEq, PartialOrd", "(a:Mode)->bool { a.cmp(&a).is_eq() }"),
        ("PartialEq, Eq, Ord", "(a:Mode)->bool { a.cmp(&a).is_eq() }"),
    ] {
        assert!(matches!(check(traits, "", f), Status::Unsupported(_)));
    }
    for f in [
        "(a:Mode)->bool { a.cmp(&a).is_eq() }",
        "(a:Mode)->bool { a.partial_cmp(&a).is_some() }",
    ] {
        let r = check(traits, hidden, f);
        assert!(matches!(r, Status::Unsupported(_)), "{f}: {r:?}");
    }
    let nested = format!("{handwritten_eq} #[repr(C)] #[derive(PartialEq)] struct Outer(Alias);");
    let r = check("PartialOrd", &nested, "(a:&Outer)->bool { a == a }");
    assert!(matches!(r, Status::Unsupported(_)), "{r:?}");
    let r = check("PartialEq", "", "(a:Mode,b:other::Mode)->bool { a == b }");
    assert!(matches!(r, Status::Unsupported(_)), "{r:?}");
}

#[test]
fn enum_derive_paths_and_tags_must_be_unambiguous() {
    let decl = "#[repr(i8)] #[derive(PartialEq, PartialOrd)] enum E { A = 127, B = -1, C }";
    let f = "()->bool { E::B < E::C && E::A > E::C }";
    assert_eq!(enum_comparison_status(decl, f), Status::Proved);
    let imported = format!("use core::cmp::{{PartialEq, PartialOrd}}; {decl}");
    assert_eq!(enum_comparison_status(&imported, f), Status::Proved);
    for shadow in [
        "use custom::PartialOrd;",
        "use custom::MyEq as PartialEq;",
        "use core::cmp::PartialEq as PartialOrd;",
        "use custom::Ord;",
    ] {
        let src = format!("{shadow} {}", decl.replace("PartialOrd)", "PartialOrd, Ord)"));
        assert!(cverif::rust::parse_text("comparison.rs", &src).is_err(), "{src}");
    }
    for bad in [
        decl.replace("B = -1", "B = 127"),
        decl.replace("B = -1", "B"),
        decl.replace("i8", "u8").replace("127, B = -1", "255, B"),
    ] {
        let r = enum_comparison_status(&bad, f);
        assert!(matches!(r, Status::Unsupported(_)), "{bad}: {r:?}");
    }
}
