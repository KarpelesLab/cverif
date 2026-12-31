use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_guard_drop_order() {
    rust_source::check_fixture("rust_drops", 9);
}

fn status(body: &str) -> Status {
    let src = format!(
        "#[derive(Debug)] #[repr(C)] struct Guard {{p:*mut u32,value:u32}}
        impl Drop for Guard {{fn drop(&mut self) {{unsafe {{ *self.p = self.value; }} }} }}
        #[no_mangle] pub fn f(x:&mut u32){{let p=x as *mut u32; {body}}}"
    );
    let p = cverif::rust::parse_text("guard.rs", &src).unwrap();
    // movs r1,#7 ; str r1,[r0] ; bx lr
    let i = Image::from_raw(&[7, 0x21, 1, 0x60, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn construction_order_controls_last_store() {
    let pair = "let a=Guard{p,value:7}; let b=Guard{p,value:8};";
    assert_eq!(status(pair), Status::Proved);
    assert!(matches!(
        status(&pair.replace("value:7", "value:9")),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        status("let b=Guard{p,value:8}; let a=Guard{p,value:7};"),
        Status::Mismatch(_)
    ));
    assert_eq!(status("let a=Guard{p,value:7}; let b=a;"), Status::Proved);
    assert!(matches!(
        status("let mut a=Guard{p,value:7}; a=Guard{p,value:8};"),
        Status::Mismatch(_)
    ));
}

#[test]
fn uncalled_closures_may_own_guards_through_raw_names_and_format_strings() {
    // The closure drops before b. If it owns a, the last store is 8,
    // even though the closure body never runs. The binary stores 7.
    let pair = "let a=Guard{p,value:7}; let b=Guard{p,value:8};";
    assert_eq!(status(&format!("{pair} let c = move || ();")), Status::Proved);
    for body in [
        "drop(r#a)",
        r#"{ let _ = core::format_args!("{a:?}"); }"#,
        r#"{ let _ = core::format_args!("\u{7b}\x61:?}"); }"#,
    ] {
        let result = status(&format!("{pair} let c = move || {body};"));
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

#[test]
fn an_unused_outer_closure_can_own_a_guard_for_a_nested_move() {
    // Creating c moves a into it so that a subsequent call could
    // move a into the inner closure or future. Dropping c before b
    // leaves 8 in memory. The test image stores 7.
    let pair = "let a=Guard{p,value:7}; let b=Guard{p,value:8};";
    assert_eq!(status(&format!("{pair} let c = || move || ();")), Status::Proved);
    for body in [
        r#"move || { let _ = core::format_args!("{a:?}"); }"#,
        r#"async move { let _ = core::format_args!("\u{7b}\x61:?}"); }"#,
    ] {
        let result = status(&format!("{pair} let c = || {body};"));
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

#[test]
fn generic_destructors_are_never_lost() {
    let src = r#"
        struct Unused<'a, T>(&'a mut T);
        impl<T> Drop for Unused<'_, T> { fn drop(&mut self) {} }
        #[repr(C)] struct Guard<T:Copy> { p:*mut T, value:T }
        impl<T:Copy> Drop for Guard<T> { fn drop(&mut self) { unsafe { *self.p = self.value; } } }
        #[no_mangle] pub fn f(p:*mut u32) { let _g:Guard<u32> = Guard {p,value:7}; }
    "#;
    let check = |src: &str, code: &[u8]| {
        let p = cverif::rust::parse_text("generic.rs", src).unwrap();
        let i = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &i, &Default::default()).funcs.remove(0).status
    };
    let code = &[7, 0x21, 1, 0x60, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    assert!(matches!(check(src, &[0x70, 0x47]), Status::Mismatch(_)));
    assert!(matches!(
        check(&src.replace("value:7", "value:8"), code),
        Status::Mismatch(_)
    ));
    let alias = src.replace(
        "impl<T:Copy> Drop for Guard<T>",
        "type Alias<T> = Guard<T>; impl<T:Copy> Drop for Alias<T>",
    );
    assert!(cverif::rust::parse_text("alias.rs", &alias).is_err());
}

fn thumb_objects(name: &str, src: &str, check: impl Fn(&Image, &str)) {
    use std::{path::Path, process::Command};
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        return;
    }
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.rs"));
    let obj = path.with_extension("o");
    std::fs::write(&path, src).unwrap();
    for level in ["opt-level=2", "opt-level=s"] {
        let result = Command::new("rustc")
            .args([
                "--edition=2024",
                "--crate-type=lib",
                "--emit=obj",
                "--target",
                target,
                "-C",
                level,
                "-C",
                "symbol-mangling-version=v0",
                "-C",
                "link-dead-code=yes",
            ])
            .arg(&path)
            .arg("-o")
            .arg(&obj)
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        let image = Image::from_elf(&std::fs::read(&obj).unwrap()).unwrap();
        check(&image, level);
    }
}

#[test]
fn rustc_out_of_line_drop_symbols_and_calls() {
    let src = r#"#![no_std]
        #[repr(C)]
        pub struct Added { p: *mut u32, count: u32 }
        impl Drop for Added {
            #[inline(never)]
            fn drop(&mut self) { unsafe { *self.p = self.count ^ 9; } }
        }
        #[unsafe(no_mangle)]
        pub fn dropper(x:&mut u32, count:u32) { let _g = Added { p:x as *mut u32, count }; }

        #[repr(C)]
        pub struct Guard<T: Copy> { p:*mut T, value:T }
        impl<T: Copy> Drop for Guard<T> {
            #[inline(never)]
            fn drop(&mut self) { unsafe { *self.p = self.value; } }
        }
        #[unsafe(no_mangle)]
        pub fn store(p:&mut u32, value:u32) { let _g = Guard::<u32> { p:p as *mut u32, value }; }
    "#;
    thumb_objects("out_of_line", src, |image, level| {
        let check = |s: &str| {
            let prog = cverif::rust::parse_text("out_of_line.rs", s).unwrap();
            verify(&prog, image, &Default::default())
        };
        let r = check(src);
        assert_eq!(r.funcs.len(), 4, "{:?}", r.absent);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{level} {f:?}");
            if f.name.ends_with("::drop") {
                assert!(f.assumes.iter().any(|a| a.contains("Rust core paths")), "{f:?}");
            }
        }
        let changed = check(&src.replace("count ^ 9", "count ^ 8"));
        let drop = changed
            .funcs
            .iter()
            .find(|f| f.name == "out_of_line::<Added as core::ops::drop::Drop>::drop")
            .unwrap();
        assert!(matches!(drop.status, Status::Mismatch(_)), "{drop:?}");
    });
}

#[test]
fn drop_symbols_require_the_complete_external_core_trait_path() {
    let src = "#[repr(C)] struct Guard(u32); impl Drop for Guard { fn drop(&mut self){} }";
    let prog = cverif::rust::parse_text("app.rs", src).unwrap();
    let check = |name: &str| {
        let symbols = format!("00001000 T {name}\n");
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, &symbols).unwrap();
        verify(&prog, &image, &Default::default()).funcs
    };
    let name = "_RNvXC3appNtB2_5GuardNtNtNtC4core3ops4drop4Drop4dropB2_";
    let found = check(name);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].status, Status::Proved);
    for wrong in [
        name.replace("C4core", "C4user"),
        name.replace("C4core", "NtB2_4core"),
        name.replace("3ops", "3bad"),
        name.replace("4Drop", "4Read"),
        name.replace("4dropB2_", "4readB2_"),
        name.replace("4dropB2_", "4dropC4user"),
        format!("{name}x"),
    ] {
        assert!(check(&wrong).is_empty(), "{wrong}");
    }
}

#[test]
fn lifetime_only_guards_require_known_layout_and_check_writeback() {
    // The guard shape used by arrayvec. Verify the inlined write in its
    // caller as well as the separate body rustc retains for the impl.
    let src = r#"#![no_std]
        type LenUint = u32;
        #[repr(C)]
        struct WritebackGuard<'a> { target: &'a mut LenUint, len: usize }
        impl Drop for WritebackGuard<'_> {
            #[inline(always)]
            fn drop(&mut self) { *self.target = self.len as LenUint; }
        }
        #[unsafe(no_mangle)]
        pub fn write(target: &mut LenUint, len: usize) {
            let _g: WritebackGuard<'_> = WritebackGuard { target, len };
        }
    "#;
    let named = src.replace(
        "impl Drop for WritebackGuard<'_>",
        "impl<'g> Drop for WritebackGuard<'g>",
    );
    let unknown = src.replace("#[repr(C)]", "");
    let wrong = src.replace("self.len as LenUint", "(self.len ^ 1) as LenUint");
    let check = |text: &str, image: &Image| {
        let p = cverif::rust::parse_text("writeback.rs", text).unwrap();
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 2, "{:?}", r.absent);
        r.funcs
    };
    let layout = |image: &Image, facts: &str| {
        let mut opts = cverif::c::Options::default();
        opts.rust
            .add_layout(&format!("writeback::WritebackGuard size=8 align=4 {facts}"))
            .unwrap();
        let p = cverif::c::parse_text("writeback.rs", &unknown, &opts).unwrap();
        verify(&p, image, &Default::default()).funcs
    };
    thumb_objects("writeback", src, |image, level| {
        for text in [src, &named] {
            for f in check(text, image) {
                assert_eq!(f.status, Status::Proved, "{level} {f:?}");
            }
        }
        for f in check(&unknown, image) {
            assert!(
                matches!(&f.status, Status::Unsupported(s) if s.contains("explicit representation")),
                "{level} {f:?}"
            );
        }
        // The repr(C) fixture independently fixes the offsets of the
        // image. Check the same source without a representation attribute.
        let functions = layout(image, "target@0 len@4");
        assert_eq!(functions.len(), 2);
        for f in functions {
            assert_eq!(f.status, Status::Proved, "{level} {f:?}");
            assert!(
                f.assumes
                    .iter()
                    .any(|a| a.contains("Rust layout writeback::WritebackGuard"))
            );
        }
        let swapped = layout(image, "target@4 len@0");
        let drop = swapped.iter().find(|f| f.name.ends_with("::drop")).unwrap();
        assert!(matches!(drop.status, Status::Mismatch(_)), "{level} {drop:?}");
    });
    thumb_objects("writeback", &wrong, |image, level| {
        for f in check(src, image) {
            assert!(matches!(f.status, Status::Mismatch(_)), "{level} {f:?}");
        }
    });
}

fn check_mutations(image: &Image, src: &str, changes: &[(&str, &str, &str)]) {
    // include_str! preserves the checkout's line endings.
    let src = src.replace("\r\n", "\n");
    for &(function, old, new) in changes {
        assert!(src.contains(old), "missing {old}");
        let mutated = cverif::rust::parse_text("guard.rs", &src.replace(old, new)).unwrap();
        let mut opts = cverif::verify::Options::default();
        opts.only.push(function.into());
        let report = verify(&mutated, image, &opts).funcs.remove(0);
        assert!(
            matches!(report.status, Status::Mismatch(_)),
            "{function} {new} {:?}",
            report.status
        );
    }
}

#[test]
fn rustc_drop_transfers_and_replacements() {
    rust_source::check_fixture_with("rust_drop_moves", 10, |image| {
        check_mutations(
            image,
            include_str!("corpus/rust_drop_moves.rs"),
            &[
                ("move_order", "last.value ^= 3", "last.value ^= 4"),
                ("move_order", "value: 2 }", "value: 6 }"),
                ("overwrite", "*x ^ g.value", "g.value"),
                ("overwrite", "g.value ^= 5", "g.value ^= 6"),
                ("transfer", "left.value ^= 8", "left.value ^= 9"),
                ("transfer", "value: 7 }", "value: 6 }"),
                ("conditional_move", "moved.value ^= 12", "moved.value ^= 10"),
                ("conditional_move", "if take", "if !take"),
                ("early_move", "destination.value ^= 14", "destination.value ^= 13"),
                ("early_move", "source.value ^= 15", "source.value ^= 16"),
                ("reinitialize", "inner.value ^= 18", "inner.value ^= 13"),
                ("reinitialize", "*x ^ 19", "value ^ 19"),
                ("choose", "if left", "if !left"),
                ("choose", "selected.value ^= 22", "selected.value ^= 23"),
                ("move_loop", "next.value ^= 24", "next.value ^= 23"),
                ("move_loop", "last.value ^= 25", "last.value ^= 26"),
                ("overwrite_loop", "*x ^ i", "value ^ i"),
                ("move_back", "second.value ^= 27", "second.value ^= 26"),
            ],
        );
    });
}

#[test]
fn a_moved_guard_cannot_be_read_borrowed_or_moved_again() {
    for wrong in [
        "let b=a; let c=a;",
        "let b=a; let old=a.value;",
        "let b=a; a.value=3;",
        "let b=a; let r=&a;",
        "if *x==0 { let b=a; } let c=a;",
        "if *x==0 { let b=a; } a.value=8;",
        "for i in 0..2u32 { let b=a; }",
        "let r=&a; let b=*r;",
    ] {
        let body = format!("let mut a=Guard{{p,value:7}}; {wrong}");
        let result = status(&body);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
    assert_eq!(status("let mut a=Guard{p,value:7}; a=a;"), Status::Proved);
}

#[test]
fn rustc_nested_owner_cleanup() {
    rust_source::check_fixture_with("rust_drop_nested", 8, |image| {
        check_mutations(
            image,
            include_str!("corpus/rust_drop_nested.rs"),
            &[
                (
                    "field_order",
                    "first: Guard,\n    second: Guard,",
                    "second: Guard,\n    first: Guard,",
                ),
                ("field_order", "value: 2 }", "value: 3 }"),
                ("nested_moves", "value: 3 }", "value: 30 }"),
                ("nested_moves", "last.first.value ^= 6", "last.first.value ^= 7"),
                ("parent_then_children", "self.key;", "self.key ^ 1;"),
                ("parent_then_children", "*self.head.ptr ^= 41", "*self.head.ptr ^= 40"),
                ("parent_then_children", "value: 7 }", "value: 6 }"),
                ("nested_early", "taken.key ^= 13", "taken.key ^= 12"),
                ("nested_early", "batch.head.value ^= 14", "batch.head.value ^= 15"),
                ("replace_pair", "*x }", "v }"),
                ("replace_pair", "p.second.value ^ 17", "p.first.value ^ 17"),
                ("replace_pair", "p.first.value ^= 18", "p.first.value ^= 19"),
                ("wrapped_cleanup", "value: 19 }", "value: 20 }"),
                ("replace_field", "*x ^ 21", "*x ^ 20"),
                ("replace_field", "*x ^ 22", "v ^ 22"),
                ("temporary_pair", "value: 23 }", "value: 22 }"),
                ("temporary_pair", "*x ^ 24", "v ^ 24"),
            ],
        );
    });
}

#[test]
fn ownership_cannot_hide_in_unsupported_positions() {
    let base = "#[repr(C)] struct G(u32);
        impl Drop for G { fn drop(&mut self) { self.0 = 0; } }
        #[repr(C)] struct Pair { a:G, b:G }
        #[repr(transparent)] struct W(Pair);";
    for hidden in [
        "#[repr(u8)] enum V { Empty, Data(W) }",
        "#[repr(C, packed)] struct Bad { byte:u8, pair:Pair }",
        "#[repr(C, packed)] struct Bad { byte:u8, guards:[G;2] }",
        "struct Unknown { guards:[Pair;2] }",
        "struct Unknown { pair:Pair }",
    ] {
        assert!(
            cverif::rust::parse_text("owner.rs", &format!("{base} {hidden}")).is_err(),
            "{hidden}"
        );
    }
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for function in [
        "fn f(v:W){}",
        "fn f(v:Option<G>){}",
        "fn f()->Option<G> { Some(G(1)) }",
        "fn f(v:&Option<G>){}",
        "fn f(v:[W;2]){}",
        "fn f()->[G;2] { [G(1), G(2)] }",
        "fn f()->W { W(Pair{a:G(1),b:G(2)}) }",
        "fn f() { let g=G(3); let p=Pair{a:g,b:g}; }",
        "fn f() { let g=G(3); let p=Pair{a:g,b:G(g.0)}; }",
        "fn f() { let p=Pair{a:G(1),b:G(2)}; let g=p.a; }",
        "fn f() { let p=Pair{a:G(1),b:G(2)}; drop(p.a); }",
        "fn f() { let p=Pair{a:G(1),b:G(2)}; core::mem::forget(p.b); }",
        "fn f() { let mut p=Pair{a:G(1),b:G(2)}; let w=W(p); p.b=G(4); }",
        "fn f() { let p=Pair{a:G(1),b:G(2)}; let w=W(p); let v=p.a.0; }",
    ] {
        let src = format!("{base} #[no_mangle] pub {function}");
        let p = cverif::rust::parse_text("owner.rs", &src).unwrap();
        let r = verify(&p, &image, &Default::default()).funcs.remove(0);
        assert!(matches!(r.status, Status::Unsupported(_)), "{function}: {:?}", r.status);
    }
}

#[test]
fn rustc_explicit_drop_and_forget() {
    rust_source::check_fixture_with("rust_drop_explicit", 9, |image| {
        check_mutations(
            image,
            include_str!("corpus/rust_drop_explicit.rs"),
            &[
                ("explicit", "drop(g);", "leak(g);"),
                ("explicit", "value: 2 }", "value: 20 }"),
                ("one_path", "core::mem::forget(a);", "drop(a);"),
                ("one_path", "core::mem::drop::<Guard>(b,);", "leak(b);"),
                ("reuse", "forget as drop", "drop as drop"),
                ("reuse", "*x ^ 4", "value ^ 4"),
                ("explicit_pair", "leak(pair)", "release(pair)"),
                ("explicit_pair", "release(pair)", "leak(pair)"),
                ("temporary", "*x ^= 7", "*x ^= 6"),
                ("temporary", "leak(Guard", "drop(Guard"),
                ("temporary", "*x ^ 8", "*x ^ 18"),
                ("selection", "if left", "if !left"),
                ("selection", "drop(if left", "leak(if left"),
                ("borrowed", "g.value ^= 10", "g.value ^= 11"),
                ("borrowed", "*x ^= 11", "*x ^= 10"),
                ("shadowed", "*x ^= 12", "*x ^= 13"),
                ("local", "n ^ 13", "n ^ 12"),
            ],
        );
    });
}

#[test]
fn explicit_destruction_consumes_exactly_one_live_argument() {
    let check = |body: &str| status(&format!("let mut g=Guard{{p,value:7}}; {body}"));
    assert_eq!(check("drop(g);"), Status::Proved);
    assert_eq!(check("std::mem::drop(g)"), Status::Proved);
    assert_eq!(check("return drop(g);"), Status::Proved);
    assert_eq!(check("drop(g); g=Guard{p,value:7};"), Status::Proved);
    assert!(matches!(check("core::mem::forget(g);"), Status::Mismatch(_)));
    assert_eq!(check("drop(&g); g.value=7;"), Status::Proved);
    for wrong in [
        "drop(g); drop(g);",
        "drop(g); let a=g;",
        "core::mem::forget(g); g.value=3;",
        "core::mem::forget(g); let r=&g;",
        "if *x==0 { drop(g); } let v=g.value;",
        "if *x==0 { core::mem::forget(g); } drop(g);",
        "drop();",
        "drop(g,g);",
        "drop::<u32>(g);",
        "forget(g);",
        "let r=&g; drop(*r);",
        "let tmp=drop(g); let v=g.value;",
        "for i in 0..2u32 { core::mem::forget(g); }",
    ] {
        let result = check(wrong);
        assert!(matches!(result, Status::Unsupported(_)), "{wrong}: {result:?}");
    }
}

#[test]
fn shadowed_drop_does_not_fall_back_to_the_prelude() {
    let i = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |shadow: &str| {
        let src = format!("{shadow} #[no_mangle] fn f(x:u32) {{ drop(x); }}");
        let p = cverif::rust::parse_text("shadow.rs", &src).unwrap();
        verify(&p, &i, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(check(""), Status::Proved);
    // An extern declaration requires a real call in the binary.
    assert!(matches!(check("extern \"C\" {fn drop(x:u32);}"), Status::Mismatch(_)));
    for shadow in ["use other::drop;", "use other::release as drop;", "struct drop;"] {
        let r = check(shadow);
        assert!(matches!(r, Status::Unsupported(_)), "{shadow}: {r:?}");
    }
}

#[test]
fn rustc_fixed_guard_arrays() {
    rust_source::check_fixture_with("rust_drop_arrays", 9, |image| {
        check_mutations(
            image,
            include_str!("corpus/rust_drop_arrays.rs"),
            &[
                (
                    "array_order",
                    "[Guard { ptr, value: v }, Guard { ptr, value: 2 }]",
                    "[Guard { ptr, value: 2 }, Guard { ptr, value: v }]",
                ),
                ("array_move", "value: 4 }", "value: 5 }"),
                ("array_move", "b[1].value ^= 5", "b[0].value ^= 5"),
                ("array_replace", "*x ^ 7", "v ^ 7"),
                ("array_replace", "a[1] = Guard", "a[0] = Guard"),
                ("array_replace", "*x ^ 8", "v ^ 8"),
                ("array_field", "self.items[0]", "self.items[1]"),
                ("array_field", "value: 9 }", "value: 90 }"),
                ("array_field", "drop(batch)", "core::mem::forget(batch)"),
                ("array_consume", "core::mem::forget(pair)", "drop(pair)"),
                ("array_consume", "drop(pair)", "core::mem::forget(pair)"),
                ("array_reuse", "core::mem::forget(a)", "drop(a)"),
                ("array_reuse", "*x ^ 14", "v ^ 14"),
                ("array_temporary", "value: 15 }", "value: 16 }"),
                ("array_temporary", "core::mem::drop", "core::mem::forget"),
                ("array_return", "if done", "if !done"),
                ("array_return", "a[0].value ^= 18", "a[1].value ^= 18"),
                ("array_group", "if pick", "if !pick"),
                ("array_group", "group.0[1]", "group.0[0]"),
            ],
        );
    });
}

#[test]
fn guard_arrays_require_complete_construction_and_whole_moves() {
    let guards = "let mut a=[Guard{p,value:6}, Guard{p,value:7}];";
    let check = |body: &str| status(&format!("{guards} {body}"));
    assert_eq!(check(""), Status::Proved);
    assert_eq!(check("let b=a; drop(b);"), Status::Proved);
    assert_eq!(check("core::mem::drop::<[Guard;2]>(a);"), Status::Proved);
    assert_eq!(check("let x=&a[1]; let v=x.value;"), Status::Proved);
    assert!(matches!(check("core::mem::forget(a);"), Status::Mismatch(_)));
    for body in [
        "let b=a; let c=a;",
        "let b=a; let g=&a[0];",
        "let b=a; a[0].value=5;",
        "let b=a; a[1]=Guard{p,value:7};",
        "if *x==1 { drop(a); } let b=a;",
        "core::mem::forget(a); drop(a);",
        "let g=a[0];",
        "drop(a[0]);",
        "core::mem::forget(a[1]);",
        "let [first,second]=a;",
        "let i=0usize; a[i]=Guard{p,value:1};",
        "a[2]=Guard{p,value:1};",
        "let g=Guard{p,value:6}; let b=[g,g];",
        "let g=Guard{p,value:6}; let b=[g,Guard{p,value:g.value}];",
        "let b=[Guard{p,value:1}; 2];",
        "let b=[Guard{p,value:1}; 0];",
        "let b:[Guard;2]=[Guard{p,value:1}];",
        "let b=[Guard{p,value:1}, if *x==0 {return;} else {Guard{p,value:2}}];",
        "let s=&a[..];",
        "for g in a { drop(g); }",
        "for i in 0..2u32 { let b=a; }",
    ] {
        let result = check(body);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

#[test]
fn guard_array_expansion_charges_every_nested_owner() {
    // The array and its nested fields share a single expansion budget.
    let body = |n| format!("let _a=[{}];", "[Guard{p,value:7}],".repeat(n));
    assert_eq!(status(&body(2)), Status::Proved);
    assert!(matches!(status(&body(64)), Status::Unsupported(_)));
}

#[test]
fn rustc_optional_guard_cleanup() {
    rust_source::check_fixture_with("rust_drop_option", 21, |image| {
        check_mutations(
            image,
            include_str!("corpus/rust_drop_option.rs"),
            &[
                ("at_exit", "value: 1 }", "value: 101 }"),
                ("at_exit", "value: 2 }", "value: 102 }"),
                ("explicit", "drop(maybe)", "forget(maybe)"),
                ("skip", "forget(a)", "drop(a)"),
                ("replace", "*x ^ 6", "*x ^ 7"),
                ("replace", "if keep", "if !keep"),
                ("reinit", "core::mem::forget(g)", "drop(g)"),
                ("reinit", "*x ^ 8", "*x ^ 9"),
                ("transfer", "let moved = v;", "forget(v);"),
                ("clear", "g.is_none()", "g.is_some()"),
                ("temporary", "*x ^= 12", "*x ^= 10"),
                ("temporary", "drop(Some", "forget(Some"),
                ("early", "if end", "if !end"),
                ("replace_from", "first.is_some()", "first.is_none()"),
                ("replace_from", "value: 15 }", "value: 16 }"),
                ("nested", "value: 17 }", "value: 117 }"),
                ("nested", "value: 18 }", "value: 118 }"),
                ("take_twice", "value: 19 }", "value: 119 }"),
                ("take_twice", "second.is_none()", "second.is_some()"),
                ("take_forget", "forget(slot.take())", "drop(slot.take())"),
                ("exchange", "if slot.is_some()", "if slot.is_none()"),
                ("exchange", "drop(old)", "forget(old)"),
                ("exchange_move", "if left", "if !left"),
                ("exchange_move", "drop(slot)", "forget(slot)"),
                ("exchange_discard", "*x ^= 28", "*x ^= 18"),
                ("exchange_discard", "let _ = slot.take()", "forget(slot.take())"),
                ("restore", "value: 29 }", "value: 129 }"),
                ("restore", "*x ^ 30", "*x ^ 31"),
                ("exchange_branch", "if clear", "if !clear"),
                ("exchange_branch", "forget(old)", "drop(old)"),
                ("exchange_loop", "0..3u32", "0..2u32"),
                ("exchange_loop", "*x ^ i", "*x ^ 1"),
                ("take_nested", "value: 33 }", "value: 133 }"),
                ("take_nested", "drop(slot.take())", "forget(slot.take())"),
                ("fill_empty", "value: 36 }", "value: 136 }"),
                ("fill_empty", "old.is_none()", "old.is_some()"),
            ],
        );
    });
}

#[test]
fn optional_guards_require_whole_live_owners_and_private_storage() {
    let check = |body: &str| status(&format!("let mut g:Option<Guard>=Some(Guard{{p,value:7}}); {body}"));
    assert_eq!(check(""), Status::Proved);
    assert_eq!(check("let h=g; drop(h);"), Status::Proved);
    assert_eq!(check("g=None;"), Status::Proved);
    assert!(matches!(
        check("core::mem::forget::<Option<Guard>>(g);"),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        status("let g:Option<Guard>=None; drop(g);"),
        Status::Mismatch(_)
    ));
    for body in [
        "let b=g; let c=g;",
        "let b=g; let present=g.is_some();",
        "drop(g); drop(g);",
        "core::mem::forget(g); drop(g);",
        "if *x==0 { drop(g); } let v=g.is_none();",
        "if *x==0 { core::mem::forget(g); } let b=g;",
        "for i in 0..2u32 { let b=g; }",
        "let a=Guard{p,value:7}; g=Some(a); drop(a);",
        "let a=Guard{p,value:7}; g=Some(a); let b=Some(a);",
        "let a=Guard{p,value:7}; g=Some(a); let v=a.value;",
        "let r=&g;",
        "let r=&mut g;",
        "let n=core::mem::size_of::<Option<Guard>>();",
        "let n=core::mem::size_of_val(&g);",
        "if let Some(ref a)=g { let b=a.value; }",
        "match g { Some(a) if a.value==7=>drop(a), _=>() }",
        "let a=g.unwrap_or(Guard{p,value:8});",
        "let a=g.take_if(|_|true);",
        "let a=g.map(|v|v.value);",
        "let a=g.is_some_and(|v|v.value==7);",
        "let a=g.filter(|v|v.value==7);",
        "let a=g.and(Some(1u32));",
        "let x:Option<u32>=None; let a=x.and(g);",
        "let a=Some(1u32).and(g);",
        "let a=g.or(None);",
        "let a=g.xor(None);",
        "let a=g.ok_or(1u32);",
        "let a=g.inspect(|_|{});",
        "let a=Some::<u32>(g);",
        "let a=Some::<Guard>(7u32);",
        "let a=Option::<Guard>::Some(g);",
        "let a=(g,0u32);",
        "let h=Guard{p,value:8}; let f=||drop(g);",
        "let f=move ||g;",
        "let a=false.then(||g);",
        "let a=Guard{p,value:3}; let b=false.then(||a);",
        "let a=Guard{p,value:3}; let b=Some(1u32).map(|_|a);",
        "let a=Guard{p,value:3}; let b=false.then_some(a);",
        "let a=g.value;",
        "let a=g.present;",
        "drop::<Guard>(g);",
    ] {
        let result = check(body);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

#[test]
fn optional_guards_check_layout_and_prelude_resolution() {
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |attrs: &str, shadow: &str, body: &str| {
        let src = format!(
            "{attrs} struct G(u32);
            impl Drop for G {{ fn drop(&mut self) {{ self.0 = 0; }} }}
            {shadow}
            #[no_mangle] fn f() {{ {body} }}"
        );
        let p = cverif::rust::parse_text("optional.rs", &src).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    let empty = "let a:Option<G>=None;";
    assert_eq!(check("#[repr(C)]", "", empty), Status::Proved);
    assert!(matches!(check("", "", empty), Status::Unsupported(_)));
    for (shadow, body) in [
        ("use other::Option;", empty),
        ("use other::Option;", "let a=Option::<G>::Some(G(1));"),
        ("use other::Some;", "let a=Some::<G>(G(1));"),
        ("use other::None;", "let a=None::<G>;"),
        ("use other::Take;", "let mut a=Some(G(1)); drop(a.take());"),
        ("use other::Replace;", "let mut a=None; drop(a.replace(G(1)));"),
    ] {
        let result = check("#[repr(C)]", shadow, body);
        assert!(matches!(result, Status::Unsupported(_)), "{shadow} {body}: {result:?}");
    }
}

#[test]
fn taking_and_replacing_require_live_whole_owners() {
    let check = |body: &str| status(&format!("let mut g=Some(Guard{{p,value:7}}); {body}"));
    for body in [
        "drop(g.take()); drop(g.take());",
        "let old=g.take(); drop(g); let again=old; drop(again);",
        "let old=g.replace(Guard{p,value:8}); drop(g); drop(old);",
        "let old=g.replace(Guard{p,value:8}); core::mem::forget(g);",
        "let a=Guard{p,value:8}; let old=g.replace(a); core::mem::forget(g);",
        "let mut dst=Some(Guard{p,value:8}); dst=g.take();",
        "g=g.take();",
        "for i in 0..2u32 { drop(g.take()); }",
    ] {
        assert_eq!(check(body), Status::Proved, "{body}");
    }
    for body in [
        "core::mem::forget(g.take());",
        "drop(g.replace(Guard{p,value:8}));",
        "core::mem::forget(g.replace(Guard{p,value:8}));",
        "let _=g.replace(Guard{p,value:8});",
    ] {
        let result = check(body);
        assert!(matches!(result, Status::Mismatch(_)), "{body}: {result:?}");
    }
    for body in [
        "let a=g; drop(g.take());",
        "if *x==0 { drop(g); } let a=g.take();",
        "core::mem::forget(g); g.replace(Guard{p,value:7});",
        "let old=g.take(); drop(old); drop(old);",
        "let old=g.take(); let a=old; let b=old.take();",
        "let a=Guard{p,value:8}; g.replace(a); drop(a);",
        "let a=Guard{p,value:8}; g.replace(a); let b=a.value;",
        "let a=Guard{p,value:8}; if *x==0 {drop(a);} g.replace(a);",
        "let a=Guard{p,value:8}; for i in 0..2u32 {g.replace(a);}",
        "drop(g.take().unwrap()); drop(g.take().unwrap());",
        "let v=g.take().is_some();",
        "let v=g.replace(Guard{p,value:7}).take();",
        "drop(Some(Guard{p,value:7}).take());",
        "g.take(Guard{p,value:8});",
        "g.replace();",
        "g.replace(g);",
        "g.replace(1u32);",
        "g.replace(None);",
        "let mut a=None; let r=&a; a.replace(Guard{p,value:8});",
        "let mut a=None; a.replace(Guard{p,value:8}); a.replace(1u32);",
        "let mut a=None; a.replace(Guard{p,value:8}); let b:Option<u32>=a;",
        "let mut a=None; a.take();",
        "let a=None;",
    ] {
        let result = check(body);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

#[test]
fn rustc_guard_payload_transfers() {
    rust_source::check_fixture_with("rust_drop_extract", 14, |image| {
        check_mutations(
            image,
            include_str!("corpus/rust_drop_extract.rs"),
            &[
                ("move_in_arm", "guard.value ^= *x", "guard.value ^= 1"),
                ("move_in_arm", "value: 2 }", "value: 12 }"),
                ("move_in_arm", "*x ^= 3", "*x ^= 13"),
                ("forget_in_arm", "forget(guard)", "drop(guard)"),
                ("let_else", "value: 5 }", "value: 15 }"),
                ("let_else", "value: 6 }", "value: 16 }"),
                ("let_else", "return *x ^ 7", "return *x ^ 17"),
                ("let_else", "value: 8 }", "value: 18 }"),
                ("take_in_arm", "drop(guard)", "forget(guard)"),
                ("take_in_arm", "*x ^ 10", "*x ^ 11"),
                ("replace_then_bind", "*x ^= 12", "*x ^= 13"),
                ("replace_then_bind", "drop(guard)", "forget(guard)"),
                ("reinsert", "guard.value ^= 14", "guard.value ^= 19"),
                ("reinsert", "value: 15 }", "value: 16 }"),
                ("checked_unwrap", "guard.value ^= 17", "guard.value ^= 18"),
                ("take_unwrap", "drop(slot.take()", "forget(slot.take()"),
                ("take_unwrap", "slot.is_some()", "slot.is_none()"),
                ("extract_in_loop", "if i == 1", "if i == 0"),
                ("extract_in_loop", "guard.value ^= i", "guard.value ^= 2"),
                ("nested_owner", "pair.b.value ^= *x", "pair.b.value ^= 7"),
                ("nested_owner", "value: 20 }", "value: 30 }"),
                ("unwrap_into", "forget(owner)", "drop(owner)"),
                ("unwrap_into", "value: 23 }", "value: 33 }"),
                ("test_tags", "*x ^= 25", "*x ^= 26"),
                ("test_tags", "value: 26 }", "value: 36 }"),
                ("while_take", "value: 27 }", "value: 37 }"),
                ("while_take", "value: 28 }", "value: 38 }"),
                ("while_reinsert", "if stop", "if !stop"),
                ("while_reinsert", "guard.value ^= left", "guard.value ^= 5"),
            ],
        );
    });
}

#[test]
fn extracted_guards_move_only_on_the_active_branch() {
    let check = |body: &str| status(&format!("let mut g=Some(Guard{{p,value:7}}); {body}"));
    for body in [
        "if let Some(a)=g {drop(a);}",
        "if let Some(_)=g {drop(g);}",
        "let Some(_)=g else {return;}; drop(g);",
        "let None=g else {drop(g);return;};",
        "if let Some(a)=g {let b=a;} else {drop(g);}",
        "if let Some(a)=g.take() {drop(a);} drop(g);",
        "if let Some(a)=g {g=Some(a);} drop(g);",
        "let Some(a)=g else {return;}; drop(a);",
        "let Some(a)=g.take() else {return;}; drop(g); let b=a;",
        "let Some(g)=g else {return;}; drop(g);",
        "while let Some(a)=g.take() {drop(a);} drop(g);",
        "let a=g.unwrap(); let b=a;",
        "let _=g.unwrap();",
        "drop(g.take().unwrap()); drop(g);",
        "let a=g.replace(Guard{p,value:8}).unwrap(); drop(g); drop(a);",
        "if let Some(a)=g { return; } drop(g);",
    ] {
        assert_eq!(check(body), Status::Proved, "{body}");
    }
    for body in [
        "if let Some(a)=g {core::mem::forget(a);}",
        "let Some(a)=g else {return;}; core::mem::forget(a);",
        "core::mem::forget(g.unwrap());",
        "let mut a=g.unwrap(); a.value=8;",
    ] {
        let result = check(body);
        assert!(matches!(result, Status::Mismatch(_)), "{body}: {result:?}");
    }
    for body in [
        "if let Some(a)=g {drop(g);}",
        "if let Some(a)=g {let old=g.is_none();}",
        "if let Some(a)=g {drop(a); drop(a);}",
        "if let Some(a)=g {drop(a);} drop(g);",
        "if let Some(a)=g.take() {drop(a);} drop(a);",
        "let Some(a)=g else { return; }; drop(g);",
        "let Some(a)=g else { return; }; drop(a); let b=a;",
        "let Some(a)=g else { drop(a); return; };",
        "let Some(a)=g else {};",
        "let a=g.unwrap(); drop(g);",
        "let a=g.unwrap(); let b=g.unwrap();",
        "let a=g.unwrap(); drop(a); let b=a.value;",
        "let a=g.unwrap().value;",
        "let r=&g.unwrap();",
        "if *x==0 { drop(g); } let a=g.unwrap();",
        "drop(g); if let Some(a)=g {drop(a);}",
        "drop(g); let Some(a)=g else {return;};",
        "for i in 0..2u32 { if let Some(a)=g {drop(a);} }",
        "while let Some(a)=g {drop(a);}",
        "while let Some(a)=g.take() {drop(a);drop(a);}",
        "while let Some(a)=g.take() {drop(g);}",
        "while let Some(a)=g.take() {drop(a);} drop(a);",
        "let v=if let Some(a)=g {a.value} else {0};",
        "if let Some(Guard{p,value})=g {}",
        "if let Some(ref mut a)=g {}",
        "if let Some(_)=g.take() {}",
        "let Some(_)=g.take() else {return;};",
        "drop(g); if let None=g {}",
        "if let Some(a)=&g {}",
        "if let Some(a)=g {let f=||drop(a);}",
        "if let Some(a)=g {let b=Some(a); drop(a);}",
    ] {
        let result = check(body);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

#[test]
fn guard_unwrap_requires_a_proven_some_path() {
    for body in [
        "let g:Option<Guard>=None; drop(g.unwrap());",
        "let g=if *x==0 {Some(Guard{p,value:7})} else {None}; let a=g.unwrap();",
        "let mut g=Some(Guard{p,value:7}); drop(g.take()); drop(g.unwrap());",
        "let mut g=Some(Guard{p,value:7}); if *x==0 {g=None;} let a=g.unwrap();",
    ] {
        let result = status(body);
        assert!(
            matches!(&result, Status::Unsupported(s) if s.contains("unwrap or expect may panic")),
            "{body}: {result:?}"
        );
    }
}

#[test]
fn rustc_optional_guard_match_arms() {
    rust_source::check_fixture_with("rust_drop_match", 13, |image| {
        check_mutations(
            image,
            include_str!("corpus/rust_drop_match.rs"),
            &[
                ("move_guard", "guard.value ^= *x", "guard.value ^= 0"),
                ("move_guard", "value: 2 }", "value: 32 }"),
                ("move_guard", "*x ^= 3", "*x ^= 13"),
                ("reversed", "return *x ^ 5", "return *x ^ 6"),
                ("reversed", "forget(guard)", "drop(guard)"),
                ("fallback", "drop(guard)", "forget(guard)"),
                ("fallback", "*x ^= 7", "*x ^= 17"),
                ("borrowed_tag", "*x ^= 9", "*x ^= 10"),
                ("borrowed_tag", "value: 8 }", "value: 38 }"),
                ("take_wild", "match slot.take()", "match slot"),
                ("take_wild", "*x ^= 12", "*x ^= 22"),
                ("block_wild", "match { slot }", "match slot"),
                ("block_wild", "*x ^= 14", "*x ^= 24"),
                ("replace", "*x ^= 16", "*x ^= 26"),
                ("replace", "drop(guard)", "forget(guard)"),
                ("whole_option", "drop(other.take())", "forget(other.take())"),
                ("whole_option", "*x ^= 18", "*x ^= 8"),
                ("nested", "pair.a.value ^= *x", "pair.a.value ^= 10"),
                ("nested", "value: 20 }", "value: 30 }"),
                ("tail", "*x ^ guard.value", "guard.value"),
                ("tail", "None => 22", "None => 23"),
                ("in_loop", "if i == 1", "if i == 0"),
                ("in_loop", "guard.value ^= i", "guard.value ^= 2"),
                ("reinsert", "guard.value ^= 25", "guard.value ^= 26"),
                ("reinsert", "value: 26 }", "value: 36 }"),
                ("ordinary", "rotate_left(2)", "rotate_left(3)"),
            ],
        );
    });
}

#[test]
fn match_patterns_move_only_what_they_bind() {
    let check = |body: &str| status(&format!("let mut g=Some(Guard{{p,value:7}}); {body}"));
    for body in [
        "match g { Some(a)=>drop(a), None=>() }",
        "match g { None=>(), Some(a)=>{let b=a;} }",
        "match g { Some(a)=>{g=Some(a);}, _=>() } drop(g);",
        "match g { Some(_)=>drop(g), None=>() }",
        "match (g) { None=>(), _=>() } drop(g);",
        "match g { _=>() } *x=8;",
        "match {g} { _=>{*x=8;} }",
        "match g { whole=>drop(whole) }",
        "match g { None=>(), mut whole=>drop(whole.take()) }",
        "match g.take() { Some(a)=>drop(a), None=>() } drop(g);",
        "match g.replace(Guard{p,value:8}) { Some(a)=>{drop(g);drop(a);}, None=>() }",
        "match g { Some(a)=>{let b=a; return;}, None=>() } drop(g);",
        "match g { Some(a)=>{Guard{p,value:8}; drop(a);}, _=>() }",
        "match g { Some(a)=>{match Some(a) {Some(b)=>drop(b), None=>()}}, _=>() }",
        "match g.take() { Some(_)=>{let late=Guard{p,value:8}; Guard{p,value:9}}, None=>Guard{p,value:10} };",
        "match g { Some(a)=>a, None=>Guard{p,value:8} };",
        "match g { Some(a)=>Some(a), None=>Option::<Guard>::None };",
        "match g { Some(a)=>a, None=>return };",
        "match g { Some(a)=>{let later=Guard{p,value:8}; Some(a)}, None=>Some(Guard{p,value:9}) };",
    ] {
        assert_eq!(check(body), Status::Proved, "{body}");
    }
    for body in [
        "match g { Some(a)=>core::mem::forget(a), None=>() }",
        "match g { whole=>core::mem::forget(whole) }",
        "match g { Some(mut a)=>a.value=8, _=>() }",
        "match {g} { _=>() } *x=8;",
        "match g.take() { _=>() } *x=8;",
    ] {
        let result = check(body);
        assert!(matches!(result, Status::Mismatch(_)), "{body}: {result:?}");
    }
    for body in [
        "match g { Some(a)=>drop(g), _=>() }",
        "match g { Some(a)=>{drop(a);drop(a);}, _=>() }",
        "match g { Some(a)=>{drop(a);a}, None=>Guard{p,value:8} };",
        "match g { Some(a)=>a, None=>Guard{p,value:8} }; drop(g);",
        "match g { Some(a)=>a, None=>Guard{p,value:8} }; drop(a);",
        "match g { Some(a)=>drop(a), None=>() } drop(g);",
        "match g { Some(a)=>drop(a), None=>drop(a) }",
        "match g { Some(a)=>(), _=>() } drop(a);",
        "match g { whole=>drop(g) }",
        "match g { whole=>() } drop(g);",
        "match {g} { _=>() } drop(g);",
        "drop(g); match g { _=>() }",
        "drop(g); match g { Some(_)=>(), None=>() }",
        "if *x==0 { drop(g); } match g { Some(a)=>(), _=>() }",
        "match g { Some(a)=>() }",
        "match g { None=>(), None=>() }",
        "match g { Some(a)=>(), Some(_)=>() }",
        "match g { _=>(), None=>() }",
        "match g { Some(a)=>(), None=>(), _=>() }",
        "match g { Some(ref a)=>(), None=>() }",
        "match g { Some(Guard{p,value})=>(), None=>() }",
        "match g { Some(a) if a.value==7=>(), _=>() }",
        "match g { None if *x==1=>(), _=>() }",
        "match g { Some(a)=>{let f=||drop(a);}, None=>() }",
        "match &g { Some(_)=>(), None=>() }",
        "let y=match g { Some(a)=>a.value, None=>0 };",
        "match g { Some(a)=>a.value, None=>0 }.wrapping_add(1);",
        "if let Some(_)={g} {}",
        "let _v={g}.is_some();",
        "let _v=({g}).is_none();",
        "for i in 0..2u32 {match g { Some(a)=>(), None=>() }}",
    ] {
        let result = check(body);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

#[test]
fn rustc_guard_block_results() {
    rust_source::check_fixture_with("rust_drop_blocks", 16, |image| {
        check_mutations(
            image,
            include_str!("corpus/rust_drop_blocks.rs"),
            &[
                ("nested", "value: 2 }", "value: 42 }"),
                ("nested", "value: *x ^ 3", "value: *x ^ 33"),
                ("nested", "value: 4 }", "value: 44 }"),
                ("selected", "value: 5 }", "value: 35 }"),
                ("selected", "value: 6 }", "value: 36 }"),
                ("selected", "drop(next)", "forget(next)"),
                ("replace", "old.value ^ *x", "old.value"),
                ("replace", "value: 11 }", "value: 31 }"),
                ("optional", "value: 14 }", "value: 24 }"),
                ("optional", "forget(next)", "drop(next)"),
                ("suppress", "if yes { a } else { b }", "if yes { b } else { a }"),
                ("suppress", "forget({", "drop({"),
                ("temporary", "let _ = { g };", "forget(g);"),
                ("temporary", "if yes { b } else { a }", "if yes { a } else { b }"),
                ("iteration", "value: 22 }", "value: 42 }"),
                ("iteration", "b.value ^= *x", "b.value ^= 2"),
                ("fields", "value: 23 }", "value: 43 }"),
                ("fields", "value: 24 }", "value: 44 }"),
                ("outer", "drop(old)", "forget(old)"),
                ("outer", "value: 26 }", "value: 46 }"),
                ("array", "value: 27 }", "value: 47 }"),
                ("array", "drop(a);", "forget(a);"),
                ("discarded", "        outside\n", "        outside;\n"),
                ("discarded", "        inside;\n", "        inside\n"),
                ("discarded", "value: 30 }", "value: 130 }"),
                ("discarded", "value: 31 }", "value: 131 }"),
                (
                    "discarded_option",
                    "slot.replace(Guard { p, value: 35 })",
                    "slot.take()",
                ),
                ("discarded_option", "value: 33 }", "value: 133 }"),
                ("discarded_binding", "Some(bound)", "Some(_)"),
                ("discarded_binding", "value: *x ^ 38", "value: *x ^ 138"),
                ("discarded_binding", "value: 39 }", "value: 139 }"),
                ("discarded_payload", "value: 40 }", "value: 140 }"),
                ("discarded_payload", "value: 41 }", "value: 141 }"),
                ("discarded_payload", "value: 42 }", "value: 142 }"),
                ("discarded_wildcard", "match slot.take()", "match slot"),
                ("discarded_wildcard", "value: 45 }", "value: 145 }"),
                ("discarded_condition", "value: 47 }", "value: 147 }"),
                ("discarded_condition", "value: *x ^ 49", "value: *x ^ 149"),
                ("discarded_condition", "value: 50 }", "value: 150 }"),
            ],
        );
    });
}

#[test]
fn block_results_move_before_the_remaining_locals_drop() {
    for body in [
        "let out={let g=Guard{p,value:7}; let a=Guard{p,value:8}; g};",
        "let out={let a=Guard{p,value:8}; let g=Guard{p,value:7}; g};",
        "let out={let a=Guard{p,value:8}; let n=7; Guard{p,value:n}};",
        "let g=Guard{p,value:7}; let _={g};",
        "let g=Guard{p,value:7}; {let later=Guard{p,value:8}; g};",
        "let g=Guard{p,value:8}; {let later=Guard{p,value:7}; g;};",
        "let g=Some(Guard{p,value:8}); {let later=Guard{p,value:7}; g;};",
        "{let later=Guard{p,value:8}; Guard{p,value:7}};",
        "{let later=Guard{p,value:8}; Some(Guard{p,value:7})};",
        "let g=Guard{p,value:7}; if *x==0 {let a=Guard{p,value:8};g} else {g};",
        "let g=Some(Guard{p,value:7}); if let Some(a)=g {a} else {Guard{p,value:9}};",
        "let mut g=Some(Guard{p,value:7}); if *x==0 {g.take()} else {Option::<Guard>::None};",
        "let _=if *x==0 {let a=Guard{p,value:8}; Guard{p,value:7}} else {Guard{p,value:7}};",
        "let g=Guard{p,value:7}; drop({let a=Guard{p,value:8}; g});",
        "let g=Guard{p,value:8}; core::mem::forget({let a=Guard{p,value:7}; g});",
        "let mut g=Guard{p,value:7}; g={let a=Guard{p,value:8}; g};",
        "let a=Guard{p,value:7}; let g={let a=Guard{p,value:8}; a};",
        "let a=Guard{p,value:7}; let g=Some({let b=Guard{p,value:8}; a});",
        "let g=Some(Guard{p,value:7}); match {let a=Guard{p,value:8}; g} {Some(a)=>drop(a), _=>()}",
    ] {
        assert_eq!(status(body), Status::Proved, "{body}");
    }
    for body in [
        "let out={let a=Guard{p,value:7}; Guard{p,value:8}};",
        "let g=Guard{p,value:7}; core::mem::forget({let a=Guard{p,value:8}; g});",
        "let g=Guard{p,value:7}; let _={g}; *x=8;",
        "let g=Guard{p,value:7}; let out={let b=Guard{p,value:8}; drop(g); b};",
    ] {
        let result = status(body);
        assert!(matches!(result, Status::Mismatch(_)), "{body}: {result:?}");
    }
    for body in [
        "let out={let a=Guard{p,value:7}; drop(a); a};",
        "let out={let a=Guard{p,value:7}; a}; drop(a);",
        "let g=Guard{p,value:7}; let out={let a=g; a}; drop(g);",
        "let g=Guard{p,value:7}; let _={g}; drop(g);",
        "let g=Guard{p,value:7}; {g}; drop(g);",
        "let g=Guard{p,value:7}; {g;}; drop(g);",
        "let g=Guard{p,value:7}; {drop(g); g};",
        "let g=Guard{p,value:7}; if *x==0 {g} else {Guard{p,value:8}}; drop(g);",
        "let g=Some(Guard{p,value:7}); if let Some(a)=g {a} else {Guard{p,value:9}}; drop(g);",
        "let g=Guard{p,value:7}; for i in 0..2u32 { {g}; }",
        "let g=Guard{p,value:7}; let out=if *x==0 {g} else {Guard{p,value:8}}; drop(g);",
        "let g=Guard{p,value:7}; for i in 0..2u32 {let out={let b=Guard{p,value:8}; g};}",
        "let out={let a=Guard{p,value:7}; if *x==0 {return;} a};",
        "let out={let a=Guard{p,value:7}; while *x==0 {*x=1;} a};",
        "let out={let a=Guard{p,value:7}; a}.value;",
    ] {
        let result = status(body);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

/// A unit guard is storage-free, but dropping it is observable. The
/// unsupported guard should not prevent reading another function (#264).
#[test]
fn unit_guards_are_never_treated_as_inert_units() {
    let src = r#"
        mod timer {
            static mut TICKS: u32 = 0;
            pub struct Active;
            impl Drop for Active { fn drop(&mut self) { unsafe { TICKS = 42; } } }
        }
        use timer::Active as Guard;
        type Alias = Guard;
        #[no_mangle] pub fn direct(x: u32) -> u32 { let _g = timer::Active; x }
        #[no_mangle] pub fn indirect(x: u32) -> u32 { let _g: Alias = Guard; x }
        #[no_mangle] pub fn other(x: u32) -> u32 { x }
    "#;
    for source in [src.to_string(), src.replace("impl Drop", "impl core::ops::Drop")] {
        let p = cverif::rust::parse_text("guard.rs", &source).unwrap();
        let image = Image::from_raw(
            &[0x70, 0x47, 0x70, 0x47, 0x70, 0x47],
            0x1000,
            "00001000 T direct\n00001002 T indirect\n00001004 T other\n",
        )
        .unwrap();
        let r = verify(&p, &image, &Default::default());
        assert_eq!(r.funcs.len(), 3);
        for f in r.funcs {
            match f.name.as_str() {
                "other" => assert_eq!(f.status, Status::Proved),
                "direct" | "indirect" => {
                    assert!(matches!(f.status, Status::Unsupported(_)), "{} {:?}", f.name, f.status)
                }
                _ => panic!("unexpected function {}", f.name),
            }
        }
    }
}
