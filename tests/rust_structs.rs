use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn layout_must_be_known_at_external_boundaries() {
    let src = "#[no_mangle] pub fn f(s: &Pair) -> u32 {s.b} struct Pair {a:u32,b:u32}";
    let code = Image::from_raw(&[0x40, 0x68, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let run = |s: &str| {
        let p = cverif::rust::parse_text("structs.rs", s).unwrap();
        verify(&p, &code, &Default::default()).funcs[0].status.clone()
    };
    assert!(matches!(run(src), Status::Unsupported(_)));
    let known = src.replace("struct Pair", "#[repr(C)] struct Pair");
    assert_eq!(run(&known), Status::Proved);
    assert!(matches!(run(&known.replace("s.b", "s.a")), Status::Mismatch(_)));
    assert!(matches!(
        run(&known.replace("repr(C)", "repr(packed)")),
        Status::Unsupported(_)
    ));
}

#[test]
fn thin_reference_coercions_preserve_the_pointee_and_direction() {
    let run = |body: &str, bytes: &[u8]| {
        let src = format!(
            r#"
            #[repr(C)] struct One {{ v: u32 }}
            #[repr(C)] struct Two {{ v: u32 }}
            fn inc(p: *mut u32) {{ unsafe {{ *p = (*p).wrapping_add(1); }} }}
            #[no_mangle] {body}
            "#
        );
        let p = cverif::rust::parse_text("refs.rs", &src).unwrap();
        let image = Image::from_raw(bytes, 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    let identity = &[0x70, 0x47];
    let plus_one = &[1, 0x30, 0x70, 0x47];
    let call = "fn f(mut x: u32) -> u32 { inc(&mut x); x }";
    assert_eq!(run(call, plus_one), Status::Proved);
    assert!(matches!(run(call, identity), Status::Mismatch(_)));
    let assign = "fn f(x: &One) -> *const One { let p: *const One = x; p }";
    assert_eq!(run(assign, identity), Status::Proved);
    for other in [
        "fn f(x: &One) -> *const Two { x }",
        "fn f(x: *const One) -> &'static One { x }",
        "fn f(x: &[u32]) -> *const u32 { x }",
        "fn f(x: &u32) -> core::ptr::NonNull<u32> { x }",
    ] {
        let status = run(other, identity);
        assert!(matches!(status, Status::Unsupported(_)), "{other}: {status:?}");
    }
}

#[test]
fn rustc_record_layout_and_values() {
    rust_source::check_fixture_with("rust_structs", 23, |image| {
        // The inherent method, explicit impl and trait default are
        // out of line, with different spellings on older rustc builds.
        let changed = include_str!("corpus/rust_structs.rs")
            .replace("0x7fff", "0x7ffe")
            .replace("total ^ 9", "total ^ 8")
            .replace("wrapping_add(extra)", "wrapping_sub(extra)");
        let p = cverif::rust::parse_text("rust_structs.rs", &changed).unwrap();
        let report = verify(&p, image, &Default::default());
        for name in [
            "rust_structs::packet::Header::trim",
            "rust_structs::<packet::Header as traits::Read>::delta",
            "rust_structs::<packet::Header as traits::Read>::total",
            "use_method",
            "local_method",
            "read_trait",
            "qualified_trait",
        ] {
            let f = report.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn rustc_opaque_handles() {
    rust_source::check_fixture_with("rust_opaque_handles", 9, |image| {
        // One independent change per function. In particular, raw inputs
        // may be null or unaligned even when the element is aligned.
        let src = include_str!("corpus/rust_opaque_handles.rs")
            .replace("!queue.is_null()", "queue.is_null()")
            .replace("p.cast::<Handle>()", "p.wrapping_add(1).cast::<Handle>()")
            .replace("core::ptr::eq(", "!core::ptr::eq(")
            .replace("null_mut::<Handle>()", "null_mut::<Handle>().wrapping_byte_add(1)")
            .replace("::<Aligned>(n)", "::<Aligned>(n & !1)")
            .replace("size_of::<Handle>()", "size_of::<usize>()")
            .replace("n.wrapping_add(1)", "n.wrapping_add(2)")
            .replace("align_offset(16)", "align_offset(8)")
            .replace("wrapping_byte_add(3)", "wrapping_byte_add(4)");
        let p = cverif::rust::parse_text("handles.rs", &src).unwrap();
        let report = verify(&p, image, &Default::default());
        assert_eq!(report.funcs.len(), 9);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn opaque_handles_require_known_layout_and_pointer_operations() {
    let code = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let handle = "#[repr(C)] struct Handle { private: [u8; 0] }";
    for decl in [
        "fn f(h:Handle, x:usize) -> usize { x }",
        "fn f(h:&Handle) -> *const Handle { h as *const Handle }",
        "fn f(p:*const Handle) -> Handle { unsafe { *p } }",
        "fn f(p:*const Handle) -> usize { unsafe { p.offset_from(p) as usize } }",
        "fn f(p:*const Handle) -> usize { unsafe { let _ = p.read(); } p.addr() }",
        "fn f(p:*const Handle) -> usize { p.align_offset(3) }",
        "fn f(p:*const u8) -> usize { p.cast::<Plain>().addr() }",
        "fn f(p:*const Mixed) -> usize { p.addr() }",
        "fn f(p:*const Nested) -> usize { p.addr() }",
    ] {
        let src = format!(
            "{handle}
            struct Plain {{ n: u32 }}
            #[repr(C)] struct Mixed {{ z: [u8; 0], n: u32 }}
            #[repr(C)] struct Nested {{ h: Handle, n: u32 }}
            #[no_mangle] extern \"C\" {decl}"
        );
        let p = cverif::rust::parse_text("handles.rs", &src).unwrap();
        let status = verify(&p, &code, &Default::default()).funcs.remove(0).status;
        assert!(matches!(status, Status::Unsupported(_)), "{decl}: {status:?}");
    }
}

#[test]
fn rustc_slice_conversions_use_the_implementation_body() {
    rust_source::check_fixture_with("rust_slice_conversions", 3, |image| {
        let src = include_str!("corpus/rust_slice_conversions.rs")
            .replace("&self.first", "&self.last")
            .replace("&mut self.last", "&mut self.first");
        let p = cverif::rust::parse_text("buffer.rs", &src).unwrap();
        let report = verify(&p, image, &Default::default());
        assert_eq!(report.funcs.len(), 3);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn inferred_slice_conversion_cannot_ignore_an_unread_alternative() {
    let source = r#"
        #[repr(C)] struct Buffer { first:[u8;4], last:[u8;4] }
        impl AsRef<[u8]> for Buffer { fn as_ref(&self)->&[u8] { &self.first } }
        impl AsRef<[u8;4]> for Buffer { fn as_ref(&self)->&[u8;4] { &self.last } }
        #[no_mangle] fn f(b:&Buffer)->u8 { let bytes:&[u8;4] = CALL; bytes[0] }
    "#;
    let image = Image::from_raw(&[0, 0x78, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |s: &str| {
        let p = cverif::rust::parse_text("buffer.rs", s).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    for call in ["b.as_ref()", "Buffer::as_ref(b)", "core::convert::AsRef::as_ref(b)"] {
        let status = check(&source.replace("CALL", call));
        assert!(matches!(status, Status::Unsupported(_)), "{call}: {status:?}");
    }
    let explicit = source
        .replace("CALL", "<Buffer as AsRef<[u8]>>::as_ref(b)")
        .replace("bytes:&[u8;4]", "bytes:&[u8]");
    assert_eq!(check(&explicit), Status::Proved);
}

#[test]
fn rustc_fields_of_temporary_values() {
    rust_source::check_fixture("rust_projection", 11);
}

#[test]
fn only_declared_discriminants_are_valid() {
    let src = r#"#[repr(u8)] pub enum Bit { Off, On }
        #[no_mangle] pub extern "C" fn f(b: Bit) -> u32 {
            match b { Bit::Off => 0, Bit::On => 1 }
        }"#;
    let code = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let run = |s: &str| {
        let p = cverif::rust::parse_text("enum.rs", s).unwrap();
        verify(&p, &code, &Default::default()).funcs.remove(0)
    };
    let f = run(src);
    assert_eq!(f.status, Status::Proved);
    assert!(f.assumes.iter().any(|a| a.contains("valid discriminants")));
    assert!(matches!(
        run(&src.replace("Off, On", "Off, On = 2")).status,
        Status::Mismatch(_)
    ));
    assert!(matches!(
        run(&src.replace("#[repr(u8)]", "")).status,
        Status::Unsupported(_)
    ));
}

#[test]
fn trait_competition_and_drop_are_not_ignored() {
    let src = "#[repr(C)] struct S {x:u32}
        impl S { fn get(&mut self) -> u32 {self.x} }
        #[no_mangle] pub fn f(x:&mut S) -> u32 {x.get()}";
    let p = cverif::rust::parse_text("s.rs", src).unwrap();
    let code = Image::from_raw(&[0, 0x68, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    assert_eq!(verify(&p, &code, &Default::default()).funcs[0].status, Status::Proved);
    let ambiguous =
        format!("{src} trait Read {{ fn get(&self) -> u32; }} impl Read for S {{ fn get(&self)->u32 {{ 7 }} }}");
    let p = cverif::rust::parse_text("s.rs", &ambiguous).unwrap();
    assert!(matches!(
        verify(&p, &code, &Default::default()).funcs[0].status,
        Status::Unsupported(_)
    ));
    let drop = format!("{src} impl Drop for S {{ fn drop(&mut self) {{self.x = 0;}} }}");
    // A borrow never transfers ownership to the reader.
    let p = cverif::rust::parse_text("s.rs", &drop).unwrap();
    assert_eq!(verify(&p, &code, &Default::default()).funcs[0].status, Status::Proved);
    let nested = format!("{drop} #[repr(C)] struct Parent {{ inner: S }}");
    let p = cverif::rust::parse_text("s.rs", &nested).unwrap();
    assert_eq!(verify(&p, &code, &Default::default()).funcs[0].status, Status::Proved);
    let packed = nested.replace("#[repr(C)] struct Parent", "#[repr(C,packed)] struct Parent");
    assert!(cverif::rust::parse_text("s.rs", &packed).is_err());
}

#[test]
fn static_dispatch_checks_the_chosen_body() {
    let src = "#[repr(C)] struct S { x:u32 }
        trait Value {fn get(&self)->u32;}
        impl Value for S {fn get(&self)->u32 {self.x}}
        #[no_mangle] pub fn f(x:&S) -> u32 {x.get()}";
    let code = Image::from_raw(&[0, 0x68, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let run = |s: &str| {
        let p = cverif::rust::parse_text("traits.rs", s).unwrap();
        verify(&p, &code, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(run(src), Status::Proved);
    assert!(matches!(run(&src.replace("self.x", "self.x ^ 1")), Status::Mismatch(_)));
    let ambiguous =
        format!("{src} trait Other {{fn get(&self)->u32;}} impl Other for S {{fn get(&self)->u32 {{ 4 }} }}");
    assert!(matches!(run(&ambiguous), Status::Unsupported(_)));
    assert_eq!(
        run(&ambiguous.replace("x.get()", "<S as Value>::get(x)")),
        Status::Proved
    );
}

#[test]
fn unresolved_impls_do_not_fall_back_to_a_different_method() {
    let base = r#"
        #[repr(C)] struct Value { n:u32 }
        trait Read { fn read(&self) -> u32; }
        impl Read for Value { fn read(&self) -> u32 { self.n } }
        #[no_mangle] pub extern "C" fn f(x:&Value)->u32 { x.read() }
    "#;
    let code = Image::from_raw(&[0, 0x68, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for extra in [
        "#[cfg(maybe)] impl Value { fn read(&self)->u32 { self.n + 1 } }",
        "impl Value { #[cfg(maybe)] fn read(&self)->u32 { self.n + 1 } }",
        "trait Other { fn read(&mut self)->u32 { 1 } } #[cfg(maybe)] impl Other for Value {}",
        "trait Other { #[cfg(maybe)] fn read(&mut self)->u32; } impl Other for Value { #[cfg(maybe)] fn read(&mut self)->u32 { 1 } }",
    ] {
        let src = format!("{base}\n{extra}");
        let run = |src: &str, complete: bool| {
            let mut opts = cverif::c::Options::default();
            opts.rust.complete = complete;
            let p = cverif::c::parse_text("methods.rs", src, &opts).unwrap();
            verify(&p, &code, &Default::default()).funcs.remove(0).status
        };
        assert!(matches!(run(&src, false), Status::Unsupported(_)), "{src}");
        assert_eq!(
            run(&src.replace("x.read()", "<Value as Read>::read(x)"), false),
            Status::Proved,
            "{src}"
        );
        assert_eq!(run(&src, true), Status::Proved, "{src}");
    }
}

#[test]
fn trait_paths_infer_a_receiver_without_implicit_borrowing() {
    let src = r#"
        mod model {
            #[repr(C)] pub struct Value(pub u32);
            pub trait Read { fn read(&self,n:u32)->u32; }
            impl Read for Value { fn read(&self,n:u32)->u32 { self.0 + n } }
            impl Value { pub fn read(&self,n:u32)->u32 { self.0 - n } }
        }
        use crate::model::{Read as Access, Value};
        #[no_mangle] pub extern "C" fn f(x:u32)->u32 {
            let word = Value(x);
            Access::read(&word,3)
        }
    "#;
    let image = Image::from_raw(&[3, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |source: &str| {
        let p = cverif::rust::parse_text("app.rs", source).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(check(src), Status::Proved);
    assert_eq!(
        check(&src.replace("Access::read", "crate::model::Read::read")),
        Status::Proved
    );
    assert!(matches!(
        check(&src.replace("Access::read", "Value::read")),
        Status::Mismatch(_)
    ));
    for bad in [
        src.replace("&word,3", "word,3"),
        src.replace("&word,3", "7,3"),
        src.replace("impl Read for Value", "#[cfg(maybe)] impl Read for Value"),
        src.replace("Access::read", "Unknown::read"),
    ] {
        assert!(matches!(check(&bad), Status::Unsupported(_)), "{bad}");
    }
}

#[test]
fn lifetime_only_impl_resolves_the_original_record_and_field() {
    let src = "#[repr(C)] struct Pair<'a, 'b>(&'a u32, &'b u32);
        impl<'x, 'y> Pair<'x, 'y> {
            #[no_mangle] pub fn second(&self) -> u32 { *self.1 }
        }";
    // ldr r0,[r0,#4] ; ldr r0,[r0] ; bx lr
    let code = Image::from_raw(&[0x40, 0x68, 0, 0x68, 0x70, 0x47], 0x1000, "00001000 T second\n").unwrap();
    let run = |s: &str| {
        let p = cverif::rust::parse_text("pair.rs", s).unwrap();
        verify(&p, &code, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(run(src), Status::Proved);
    assert!(matches!(run(&src.replace("*self.1", "*self.0")), Status::Mismatch(_)));
    assert!(matches!(run(&src.replace("#[repr(C)]", "")), Status::Unsupported(_)));
}

#[test]
fn rustc_concrete_and_erased_impls_keep_their_owners() {
    rust_source::check_fixture_with("rust_concrete_methods", 16, |image| {
        let source = include_str!("corpus/rust_concrete_methods.rs");
        let changed = source
            .replace("^ 7", "^ 8")
            .replace("^ 17", "^ 18")
            .replace("^ 31", "^ 30")
            .replace("self.0[2]", "self.0[1]");
        let parse = |s| cverif::rust::parse_text("rust_concrete_methods.rs", s).unwrap();
        let report = verify(&parse(&changed), image, &Default::default());
        let status = |name: &str| &report.funcs.iter().find(|f| f.name == name).unwrap().status;
        for name in [
            "small",
            "combine",
            "extra",
            "narrow_table",
            "wide_table",
            "rust_concrete_methods::<Table<3usize> as Read>::read",
            "rust_concrete_methods::<Table<8usize> as Read>::read",
            "rust_concrete_methods::Word<u16>::bits",
            "rust_concrete_methods::<Word<usize> as Mix<u16>>::mix",
            "rust_concrete_methods::records::Block<u32,4usize>::extra",
        ] {
            assert!(
                matches!(status(name), Status::Mismatch(_)),
                "{name}: {:?}",
                status(name)
            );
        }
        assert_eq!(status("rust_concrete_methods::Word<usize>::bits"), &Status::Proved);
        for ty in ["u16", "usize"] {
            assert_eq!(
                status(&format!("rust_concrete_methods::Word<{ty}>::fetch")),
                &Status::Proved
            );
        }
        if image.symbols.iter().any(|s| s.name.starts_with("_ZN")) {
            // One caller using both widths is not evidence for either.
            let also = source.replace(
                "u16 { p.fetch()",
                "u16 { let q: Word<usize> = Word(3usize); let _ = q.fetch(); p.fetch()",
            );
            let shared = parse(&also);
            assert!(shared.funcs.iter().all(|f| f.unsupported.is_none()));
            let unbound = verify(&shared, image, &Default::default());
            assert!(!unbound.funcs.iter().any(|f| f.name.ends_with("::fetch")));
        }
    });
}

#[test]
fn literal_exports_cannot_supply_inlined_methods() {
    // The exported helpers have the legacy spellings of two inlined
    // methods. Even the direct caller of the erased method matches.
    rust_source::check_fixture_with("rust_legacy_exports", 3, |image| {
        let source = include_str!("corpus/rust_legacy_exports.rs").replace("^ 31", "^ 30");
        let prog = cverif::rust::parse_text("rust_legacy_exports.rs", &source).unwrap();
        let report = verify(&prog, image, &Default::default());
        let old = report.funcs.iter().find(|f| f.name.contains("4load17h")).unwrap();
        assert!(matches!(old.status, Status::Mismatch(_)), "{:?}", old.status);
        assert!(!report.funcs.iter().any(|f| f.name.contains("::Item<")));
    });
}
