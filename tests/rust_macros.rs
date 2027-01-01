//! Rust declarative macros are expanded from source token trees.
use cverif::c;
use cverif::image::Image;
use cverif::verify::{Status, verify};
use std::{fs, path::Path, process::Command};

#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn thumb_macro_patterns_and_lifetimes() {
    let mut changed = include_str!("corpus/rust_macro_patterns.rs").to_owned();
    for (old, new) in [
        ("n > 30", "n > 31"),
        ("5..=9 | 17", "5..=9 | 18"),
        ("3..=6", "3..=7"),
        ("left ^ right", "left + right"),
        ("19u32", "20u32"),
        ("send_lifetime!('static)", "send_lifetime!('b)"),
        ("break $dest $value", "break 'outer $value"),
    ] {
        assert_eq!(changed.matches(old).count(), 1);
        changed = changed.replace(old, new);
    }
    let p = cverif::rust::parse_text("rust_macro_patterns.rs", &changed).unwrap();
    rust_source::check_fixture_with("rust_macro_patterns", 7, |image| {
        let report = verify(&p, image, &Default::default());
        assert_eq!(report.funcs.len(), 7);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{}: {:?}", f.name, f.status);
        }
    });
}

#[test]
fn pattern_fragments_respect_matcher_boundaries() {
    let src = r#"
        macro_rules! test {
            ($p:pat in $value:expr, $(if $guard:expr)?) => { matches!($value, $p $(if $guard)?) as u32 }
        }
        #[no_mangle] pub fn f()->u32 { test!(Some(v) in Some(7u32), if v == 7) }
    "#;
    let code = &[1, 0x20, 0x70, 0x47];
    assert_eq!(status(src, code), Status::Proved);
    assert!(matches!(
        status(&src.replace("v == 7", "v == 8"), code),
        Status::Mismatch(_)
    ));
    let adjacent = r#"
        macro_rules! inner { ($p:pat) => { 1u32 }; ($a:tt $b:tt) => { 2u32 }; }
        macro_rules! outer { ($a:pat, $b:pat) => { inner!($a $b) }; }
        #[no_mangle] fn f()->u32 { outer!(3, 4) }
    "#;
    assert!(matches!(status(adjacent, code), Status::Unsupported(_)));
    let src = "macro_rules! m { (PAT) => { 1u32 } } #[no_mangle] fn f()->u32 { m!(ARG) }";
    for (pat, arg) in [
        ("$p:pat", ""),
        ("$p:pat", "1 |"),
        ("$p:pat", "x + y"),
        ("$p:pat", "1 || 2"),
        ("$p:pat", "A::<T,U"),
        ("$p:pat", "1; 2"),
        ("$p:pat_param", "1 | 2"),
        ("$($p:pat)|+", "1 | 2"),
        ("$a:lifetime", "'a'"),
        ("$a:lifetime", "name"),
    ] {
        let invalid = src.replace("PAT", pat).replace("ARG", arg);
        let result = status(&invalid, code);
        assert!(matches!(result, Status::Unsupported(_)), "{invalid}: {result:?}");
    }
}

fn status(src: &str, code: &[u8]) -> Status {
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let i = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn expression_capture_and_invocation_are_each_one_operand() {
    let src = r#"
        macro_rules! mix { ($x:expr) => { $x * 2 + 1 } }
        #[no_mangle] pub extern "C" fn f(x:u32) -> u32 { mix!(x + 1) * 2 }
    "#;
    // (2 * (x + 1) + 1) * 2 = 4*x + 6.
    assert_eq!(status(src, &[0x80, 0, 6, 0x30, 0x70, 0x47]), Status::Proved);
    for wrong in [&[0x80, 0, 4, 0x30, 0x70, 0x47], &[0x40, 0, 6, 0x30, 0x70, 0x47]] {
        assert!(matches!(status(src, wrong), Status::Mismatch(_)));
    }
}

#[test]
fn captures_keep_explicit_type_arguments_together() {
    let src = r#"
        macro_rules! apply {($call:expr,$extra:expr) => { $call.wrapping_add($extra) }}
        #[no_mangle] fn f(x:u32)->u32 { apply!(unsafe {core::mem::transmute::<u32,u32>(x)},3) }
    "#;
    let plain = src.replace("unsafe {core::mem::transmute::<u32,u32>(x)}", "select::<u32,u8>(x,4)");
    let plain = format!("fn select<T,U>(a:T,b:U)->T{{a}} {plain}");
    let code = &[3, 0x30, 0x70, 0x47];
    assert_eq!(status(&plain, code), Status::Proved);
    assert_eq!(status(src, code), Status::Proved);
    let nested = src.replace(
        "unsafe {core::mem::transmute::<u32,u32>(x)}",
        "size_of::<Option<core::num::NonZero<u32>>>()",
    );
    assert_eq!(status(&nested, &[7, 0x20, 0x70, 0x47]), Status::Proved);
    let erased = "macro_rules! discard {($v:expr)=>{3u32}} #[no_mangle] fn f()->u32 {discard!(EXPR)}";
    // A comparison, a shift and a closure are each one expression.
    for whole in ["x < y", "a << b", "a | b", "|a, b| a", "x as Wide<A, B>"] {
        let src = erased.replace("EXPR", whole);
        assert_eq!(status(&src, &[3, 0x20, 0x70, 0x47]), Status::Proved, "{src}");
    }
    for invalid in ["foo::<T(x)", "foo::<u32>>x", "x as u8 < y"] {
        let src = erased.replace("EXPR", invalid);
        assert!(matches!(status(&src, code), Status::Unsupported(_)), "{src}");
    }
}

#[test]
fn lint_attributes_preserve_evaluation_and_reject_custom_paths() {
    let code = &[3, 0x30, 0x70, 0x47];
    let src = r#"#[no_mangle] fn f(x:u32)->u32 {
        #[allow(unused_mut)] #[warn(clippy::all)] let mut y=x;
        #[forbid(unsafe_code)] y = y.wrapping_add(3);
        #[deny(unreachable_code)] match Some(y) {
            #[allow(unused_variables)] Some(z) => z,
            None=>0,
        }
    }"#;
    assert_eq!(status(src, code), Status::Proved);
    assert!(matches!(status(src, &[0x70, 0x47]), Status::Mismatch(_)));
    let originals = [
        "allow(unused_mut)",
        "forbid(unsafe_code)",
        "deny(unreachable_code)",
        "allow(unused_variables)",
    ];
    for attr in ["cfg(hidden)", "derive(Clone)", "allow=foo", "inline"] {
        for original in originals {
            let wrong = src.replace(original, attr);
            assert!(matches!(status(&wrong, code), Status::Unsupported(_)), "{wrong}");
        }
    }
    // An attribute under a path is a macro, which could write any item
    // in place of what it stands on.
    for (attr, key) in [("outer::allow(foo)", "outer"), ("allow::outer(foo)", "allow")] {
        for original in originals {
            let wrong = src.replace(original, attr);
            let refused = cverif::rust::parse_text("app.rs", &wrong).err().unwrap();
            let expected = format!("unexpanded Rust attribute '{key}' inside an item");
            assert!(refused.contains(&expected), "{wrong}: {refused}");
        }
    }
}

#[test]
fn forwarded_literal_arms_follow_rustc() {
    let changed = include_str!("corpus/rust_macro_literals.rs")
        .replace("11u32", "12u32")
        .replace("23u32", "24u32")
        .replace("send!(lit 1)", "select!(1)")
        .replace("send!(value (1))", "send!(value 1)")
        .replace("negative!(4i32)", "negative!(5i32)");
    let p = cverif::rust::parse_text("changed.rs", &changed).unwrap();
    rust_source::check_fixture_with("rust_macro_literals", 5, |image| {
        let report = verify(&p, image, &Default::default());
        assert_eq!(report.funcs.len(), 5);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{}: {:?}", f.name, f.status);
        }
    });

    // rustc commits to reading a literal after the minus. It rejects
    // a second minus or an opaque nonliteral instead of trying the tt arm.
    let src = r#"
        macro_rules! choose { ($x:literal) => { 1 }; ($($t:tt)*) => { 2 }; }
        macro_rules! negate { ($x:expr) => { choose!(-$x) } }
        #[no_mangle] fn f() -> u32 { negate!(ARG) }
    "#;
    for expr in ["-1", "(1)", "1 + 2"] {
        let s = status(&src.replace("ARG", expr), &[2, 0x20, 0x70, 0x47]);
        assert!(matches!(s, Status::Unsupported(_)), "{expr} gave {s:?}");
    }
}

#[test]
fn forwarded_type_or_path_cannot_supply_an_expression_operator() {
    let src = r#"
        macro_rules! choose { ($x:expr) => { 1 }; ($x:ident $t:ty) => { 2 }; }
        macro_rules! forward { ($t:ty) => { choose!(x $t) } }
        #[no_mangle] pub fn f() -> u32 { forward!(TYPE) }
    "#;
    let one = &[1, 0x20, 0x70, 0x47];
    let two = &[2, 0x20, 0x70, 0x47];
    for ty in [
        "&u32",
        "&&u32",
        "*mut u32",
        "(u8, u8)",
        "[u8]",
        "::core::num::NonZeroU8",
        "<T as A<B,C>>::Item",
    ] {
        let text = src.replace("TYPE", ty);
        assert_eq!(status(&text, two), Status::Proved, "{ty}");
        assert!(matches!(status(&text, one), Status::Mismatch(_)), "{ty}");
        // The type of a cast is part of the expression.
        let cast = text.replace("choose!(x $t)", "choose!(x as $t)");
        assert_eq!(status(&cast, one), Status::Proved, "{ty}");
    }
    let path = src.replace(":ty", ":path").replace("TYPE", "::core::num::NonZeroU8");
    assert_eq!(status(&path, two), Status::Proved);
    assert!(matches!(status(&path, one), Status::Mismatch(_)));
    // The same tokens written directly can be part of the expression.
    let plain = src.replace("forward!(TYPE)", "choose!(x & u32)");
    assert_eq!(status(&plain, one), Status::Proved);
    assert!(matches!(status(&plain, two), Status::Mismatch(_)));
}

#[test]
fn fragment_forwarding_and_rule_order() {
    let src = r#"
        macro_rules! inner { (1) => { 12 }; ($x:expr) => { 4 }; }
        macro_rules! outer { ($x:expr) => { inner!($x) } }
        #[no_mangle] pub extern "C" fn f() -> u32 { outer!(1) }
    "#;
    assert_eq!(status(src, &[4, 0x20, 0x70, 0x47]), Status::Proved);
    let tt = src.replace("($x:expr) => { inner!", "($x:tt) => { inner!");
    assert_eq!(status(&tt, &[12, 0x20, 0x70, 0x47]), Status::Proved);
}

#[test]
fn ident_literal_and_token_tree_are_distinct() {
    for (arg, n) in [("_", 3), ("r#type", 1), ("'a", 3), ("'a'", 2), ("true", 1)] {
        let src = r#"
            macro_rules! choose { ($x:ident) => { 1 }; ($x:literal) => { 2 }; ($x:tt) => { 3 } }
            #[no_mangle] pub extern "C" fn f() -> u32 { choose!(ARG) }
        "#
        .replace("ARG", arg);
        assert_eq!(status(&src, &[n, 0x20, 0x70, 0x47]), Status::Proved, "{arg}");
    }
}

#[test]
fn cfg_macro_keeps_unknown_conditions_unsupported() {
    let src = r#"
        #[no_mangle] pub extern "C" fn f() -> u32 {
            if cfg!(all(target_arch="arm", feature = "fast")) { 1 } else { 2 }
        }
    "#;
    assert!(matches!(status(src, &[1, 0x20, 0x70, 0x47]), Status::Unsupported(_)));
    let image = Image::from_raw(&[1, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |opts: &c::Options| {
        let p = c::parse_text("app.rs", src, opts).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    let mut opts = c::Options::default();
    opts.rust.add_cfg("feature=\"fast\"").unwrap();
    assert_eq!(check(&opts), Status::Proved);
    opts.rust.cfg.clear();
    opts.rust.complete = true;
    assert!(matches!(check(&opts), Status::Mismatch(_)));
}

#[test]
fn unhandled_macros_are_not_guessed() {
    for prefix in [
        "macro_rules! m { ($x:pat) => { 7 }; ($x:tt) => { 42 }; }",
        "macro_rules! m { ($x:expr) => { x }; }",
        "macro_rules! m { ($x:ident) => { {let $x=7u32; x} }; }",
        "macro_rules! m { ($x:expr) => { $missing }; }",
    ] {
        let src = format!("{prefix} #[no_mangle] pub extern \"C\" fn f(x:u32) -> u32 {{m!(x)}}");
        assert!(matches!(status(&src, &[0x70, 0x47]), Status::Unsupported(_)), "{src}");
    }
    for src in [
        "macro_rules! m { () => { m!(); } } m!();",
        "macro_rules! cfg { ($x:tt) => { true } }",
        "mod m { #[macro_export] macro_rules! assert { ($x:tt) => { 1 } } }",
        "#[macro_use] extern crate unknown;",
        "#[macro_use(foo)] mod m { macro_rules! foo { () => { 0 } } }",
        "#[macro_use] #[cfg(maybe)] mod m { macro_rules! foo { () => { 0 } } }",
        "#[macro_use] mod missing;",
        "use external::flag as cfg; fn f() -> u32 { cfg!(test) as u32 }",
    ] {
        assert!(cverif::rust::parse_text("app.rs", src).is_err(), "{src}");
    }
}

#[test]
fn macro_use_obeys_declaration_order_and_lexical_scope() {
    let source = r#"
        macro_rules! value { () => { 2u32 } }
        #[macro_use] mod helpers {
            #[macro_use] mod nested { macro_rules! value { () => { 5u32 } } }
            mod hidden { macro_rules! value { () => { 9u32 } } }
        }
        #[no_mangle] pub fn f()->u32 { value!() }
    "#;
    let five = &[5, 0x20, 0x70, 0x47];
    assert_eq!(status(source, five), Status::Proved);
    for changed in [
        source.replacen("#[macro_use]", "", 1),
        source.replace("#[macro_use] mod nested", "mod nested"),
        source.replace("mod hidden", "#[macro_use] mod hidden"),
        source.replace("#[no_mangle]", "macro_rules! value { () => { 3u32 } } #[no_mangle]"),
    ] {
        assert!(matches!(status(&changed, five), Status::Mismatch(_)), "{changed}");
    }
    let early = r#"
        macro_rules! value { () => { 2u32 } }
        #[no_mangle] pub fn f()->u32 { value!() }
        #[macro_use] mod later { macro_rules! value { () => { 5u32 } } }
    "#;
    assert_eq!(status(early, &[2, 0x20, 0x70, 0x47]), Status::Proved);
}

#[test]
fn exported_macro_paths_and_imports_have_module_scope() {
    let src = r#"
        mod calls {
            macro_rules! pick { () => { 7u32 } }
            #[no_mangle] pub fn f()->u32 { pick!() + chosen!() + crate::pick!() }
            use crate::{pick as chosen};
        }
        mod definitions {
            #[macro_export] macro_rules! pick { () => { 3u32 } }
        }
    "#;
    let code = &[13, 0x20, 0x70, 0x47];
    assert_eq!(status(src, code), Status::Proved);
    assert!(matches!(
        status(&src.replace("3u32", "4u32"), code),
        Status::Mismatch(_)
    ));
    // A path or a name that leads to no macro of the crate is a macro
    // that is not read: what it adds to the crate is unknown.
    for bad in [
        src.replace("crate::pick!", "wrong::pick!"),
        src.replace("#[macro_export]", ""),
        src.replace(
            "use crate::{pick as chosen};",
            "mod other { use crate::pick as chosen; }",
        ),
    ] {
        let refused = cverif::rust::parse_text("app.rs", &bad).err().unwrap();
        assert!(refused.contains("may add items to the crate"), "{bad}: {refused}");
    }
    // Whether rustc compiled the module is not known, and neither is
    // whether the root of the crate has the macro.
    let unknown = src.replace("mod definitions", "#[cfg(unknown)] mod definitions");
    let refused = cverif::rust::parse_text("app.rs", &unknown).err().unwrap();
    assert!(
        refused.contains("exported macro 'pick' is in a module that an attribute leaves out"),
        "{refused}"
    );
}

#[test]
fn private_imports_bind_the_definition_at_the_use() {
    let src = r#"
        use tools::plus as add;
        #[no_mangle] pub fn f() -> u32 { add!() + tools::plus!() + tools::later!() }
        mod tools {
            macro_rules! plus { () => { 3u32 } }
            pub(crate) use plus;
            macro_rules! plus { () => { 5u32 } }
            pub(super) use plus as later;
        }
    "#;
    let code = &[11, 0x20, 0x70, 0x47];
    assert_eq!(status(src, code), Status::Proved);
    let grouped = src
        .replace("use plus;", "use {plus};")
        .replace("use plus as later;", "use {plus as later, core::mem::{size_of}};");
    assert_eq!(status(&grouped, code), Status::Proved);
    for change in [src.replace("3u32", "4u32"), src.replace("5u32", "6u32")] {
        assert!(matches!(status(&change, code), Status::Mismatch(_)));
    }
    // A name that no import of the crate makes a macro is not read.
    for change in [
        src.replace("pub(crate) use plus;", ""),
        src.replace("pub(super)", "pub(self)"),
        src.replace("pub(crate) use plus;", "pub(crate) use self::plus;"),
    ] {
        let refused = cverif::rust::parse_text("app.rs", &change).err().unwrap();
        assert!(refused.contains("may add items to the crate"), "{change}: {refused}");
    }
    for replacement in [
        "macro_rules! change { () => {macro_rules! plus { () => {7u32} }} } change!();",
        "#[macro_use] mod nested { macro_rules! plus { () => {7u32} } }",
    ] {
        let changed = src.replace("pub(crate)", &format!("{replacement} pub(crate)"));
        assert!(cverif::rust::parse_text("app.rs", &changed).is_err(), "{changed}");
    }
}

#[test]
fn macro_globs_resolve_separately_from_ordinary_items() {
    let src = r#"
        mod defs {
            macro_rules! pick { () => { 3u32 } }
            pub(crate) use pick;
        }
        mod values { pub fn pick() -> u32 { 7 } }
        mod bridge { pub(crate) use crate::defs::*; }
        #[no_mangle] pub fn f()->u32 { pick!() + pick() }
        IMPORTS
    "#;
    let code = &[10, 0x20, 0x70, 0x47];
    for imports in [
        "use defs::*; use values::*;",
        "use defs::pick; use values::*;",
        "use defs::*; use values::pick;",
        "use bridge::*; use values::*;",
        "use bridge::pick; use values::*;",
        "mod chain { pub(crate) use crate::bridge::pick; } use chain::*; use values::*;",
        "mod chain { pub(crate) use crate::bridge::*; pub(crate) use pick as again; } use chain::again as pick; use values::*;",
        "use crate::{bridge::*, defs::*, values::*};",
        "use defs::*; fn pick()->u32 {7}",
    ] {
        let source = src.replace("IMPORTS", imports);
        assert_eq!(status(&source, code), Status::Proved, "{imports}");
        let changed = source.replace("3u32", "4u32");
        assert!(matches!(status(&changed, code), Status::Mismatch(_)), "{imports}");
    }
    let private = src.replace(
        "IMPORTS",
        "mod chain { use crate::bridge::*; pub(crate) use pick as again; } use chain::again as pick; use values::*;",
    );
    assert!(cverif::rust::parse_text("app.rs", &private).is_err());
    let direct = src.replace("IMPORTS", "use defs::*; use values::*;");
    // Without a macro of that name in scope the invocation is not read.
    for hidden in [
        direct.replace("pub(crate) use pick", "pub(self) use pick"),
        direct.replace("use defs::*;", "mod child { use crate::defs::*; }"),
        direct.replace("pub(crate) use pick;", ""),
    ] {
        let refused = cverif::rust::parse_text("app.rs", &hidden).err().unwrap();
        assert!(
            refused.contains("'pick!' on line 8 may add items"),
            "{hidden}: {refused}"
        );
    }
}

#[test]
fn macro_globs_obey_visibility_precedence_and_definition_identity() {
    let src = r#"
        mod one { macro_rules! m { () => { 3u32 } } pub(crate) use m; }
        mod two { macro_rules! m { () => { 7u32 } } pub(crate) use m; }
        mod calls {
            use crate::one::*;
            IMPORTS
            #[no_mangle] pub fn f() -> u32 { m!() }
        }
    "#;
    let code = &[7, 0x20, 0x70, 0x47];
    for imports in [
        "use crate::two::m;",
        "mod bridge { pub(crate) use crate::two::*; } use bridge::m;",
        "use crate::two::*; use crate::two::m;",
        "macro_rules! m { () => { 7u32 } }",
    ] {
        assert_eq!(
            status(&src.replace("IMPORTS", imports), code),
            Status::Proved,
            "{imports}"
        );
    }
    for imports in [
        "use crate::two::*;",
        "macro_rules! change { () => { use crate::two::m; } } change!();",
    ] {
        let changed = src.replace("IMPORTS", imports);
        assert!(cverif::rust::parse_text("app.rs", &changed).is_err(), "{changed}");
    }
    let root = r#"
        mod calls { use crate::*; #[no_mangle] fn f()->u32 { root!() } }
        mod private { #[macro_export] macro_rules! root { () => { 7u32 } } }
    "#;
    assert_eq!(status(root, code), Status::Proved);
    let custom = r#"
        mod flags {
            macro_rules! answer { ($v:expr, _) => { false } }
            pub(crate) use answer as matches;
        }
        use flags::*;
        #[no_mangle] fn f() -> u32 { core::matches!(1u32, _) as u32 + matches!(1u32, _) as u32 }
    "#;
    let one = &[1, 0x20, 0x70, 0x47];
    assert_eq!(status(custom, one), Status::Proved);
    let generated = custom.replace(
        "use flags::*;",
        "macro_rules! import {() => {use flags::*;}} import!();",
    );
    assert!(cverif::rust::parse_text("app.rs", &generated).is_err());
    let restricted = r#"
        mod outer {
            pub mod inner { macro_rules! test { () => { 7u32 } } pub(super) use test; }
            pub mod facade { pub(crate) use super::inner::*; }
        }
        use outer::facade::*;
        #[no_mangle] pub fn f()->u32 { test!() }
    "#;
    let refused = cverif::rust::parse_text("app.rs", restricted).err().unwrap();
    assert!(refused.contains("'test!' on line 7 may add items"), "{refused}");
    assert_eq!(
        status(&restricted.replace("pub(super)", "pub(crate)"), code),
        Status::Proved
    );
}

#[test]
fn public_constant_blocks_expand_their_macros_before_the_next_item() {
    let src = r#"
        macro_rules! value { () => { 7u32 } }
        pub const N: u32 = { value!() } + 1;
        #[no_mangle] pub fn f() -> u32 { N }
    "#;
    let code = &[8, 0x20, 0x70, 0x47];
    for vis in ["pub", "pub(crate)", ""] {
        let src = src.replace("pub const", &format!("{vis} const"));
        assert_eq!(status(&src, code), Status::Proved);
        assert!(matches!(
            status(&src.replace("7u32", "6u32"), code),
            Status::Mismatch(_)
        ));
        assert!(cverif::rust::parse_text("app.rs", &src.replace("value!()", "unknown!()")).is_err());
    }
}

#[test]
fn expression_groups_do_not_consume_macro_recursion() {
    let source = |n| {
        format!(
            "macro_rules! value {{ () => {{ 7u32 }} }}
             #[no_mangle] pub fn f() -> u32 {{ {}value!(){} }}",
            "(".repeat(n),
            ")".repeat(n),
        )
    };
    let code = &[7, 0x20, 0x70, 0x47];
    let src = source(44);
    assert_eq!(status(&src, code), Status::Proved);
    assert!(matches!(
        status(&src.replace("7u32", "8u32"), code),
        Status::Mismatch(_)
    ));
    let err = cverif::rust::parse_text("app.rs", &source(65)).err().unwrap();
    assert!(err.contains("group nesting limit"), "{err}");
    let cycle = src.replace("7u32", "value!()");
    let err = cverif::rust::parse_text("app.rs", &cycle).err().unwrap();
    assert!(err.contains("expression macro expansion limit"), "{err}");
}

#[test]
fn recursive_item_macros_resume_in_order_up_to_the_default_limit() {
    let src = include_str!("corpus/rust_macro_recursion.rs");
    // Exercise the ordinary test thread stack even without a Thumb
    // target installed. Both the last impl and the resumed callers
    // contribute to the result.
    let code = &[8, 0x30, 0x70, 0x47];
    assert_eq!(status(src, code), Status::Proved);
    for changed in [
        src.replace("7u32", "6u32"),
        src.replace("wrapping_add(1)", "wrapping_add(2)"),
    ] {
        assert!(matches!(status(&changed, code), Status::Mismatch(_)));
    }
    rust_source::check_fixture("rust_macro_recursion", 1);

    let more = src.replace("N125 N126", "N125 N126 N127");
    // Entering the terminal impl must not reset the invocation count.
    let nested = src.replace("impl Word {", "impl Word { descend!();");
    let cycle = "macro_rules! again { () => { again!(); }; } again!();";
    for source in [more.as_str(), nested.as_str(), cycle] {
        let why = cverif::rust::parse_text("app.rs", source).err().unwrap();
        assert!(why.contains("Rust item macro expansion limit"), "{why}");
    }
}

#[test]
fn recursive_item_macros_preserve_opaque_meta_captures() {
    let src = r#"
        #[macro_export] macro_rules! select {
            (if [$condition:meta] $then:tt else $other:tt) => {
                $crate::select!(@run [$condition] $then $other);
            };
            (if [$condition:meta] $then:tt) => { #[cfg($condition)] $crate::select!(@emit $then); };
            (@run [any()] $then:tt $other:tt) => { $crate::select!(@emit $then); };
            (@run [$test:meta] $then:tt $other:tt) => {
                #[cfg($test)] $crate::select!(@emit $then);
                #[cfg(not($test))] $crate::select!(@emit $other);
            };
            (@emit {$($item:tt)*}) => { $($item)* };
        }
        crate::select! {
            if [target_pointer_width = "32"] { #[no_mangle] fn f()->u32 {3} }
            else { #[no_mangle] fn f()->u32 {7} }
        }
    "#;
    let code = &[3, 0x20, 0x70, 0x47];
    assert_eq!(status(src, code), Status::Proved);
    for predicate in ["any()", "target_pointer_width = \"64\""] {
        let other = src.replace("target_pointer_width = \"32\"", predicate);
        assert!(matches!(status(&other, code), Status::Mismatch(_)), "{predicate}");
    }
    let ambiguous = src.replace("target_pointer_width = \"32\"", "value = 1 + 2");
    assert!(cverif::rust::parse_text("app.rs", &ambiguous).is_err());
}

#[test]
fn nested_repetitions_preserve_order_lengths_and_precedence() {
    let src = r#"
        macro_rules! calc {
            ($base:expr; $( [$($n:literal),*] );+ $(;)?) => {
                $base $( + (10 $( + $n )*) )+
            }
        }
        #[no_mangle] pub extern "C" fn f() -> u32 {
            calc!(2 * 3; [1,2]; []; [3];)
        }
    "#;
    // 2 * 3 + (10 + 1 + 2) + 10 + (10 + 3)
    assert_eq!(status(src, &[42, 0x20, 0x70, 0x47]), Status::Proved);
    assert!(matches!(status(src, &[32, 0x20, 0x70, 0x47]), Status::Mismatch(_)));
    let src = r#"
        macro_rules! sum { ($($n:expr),*) => { 0 $( + $n )* } }
        macro_rules! order { ($($n:expr),+) => { sum!($($n),+) } }
        #[no_mangle] pub extern "C" fn f() -> u32 { order!(1,2 + 3,4) }
    "#;
    assert_eq!(status(src, &[10, 0x20, 0x70, 0x47]), Status::Proved);

    // A nested optional bound starts with `$(:`. The opening delimiter
    // isn't a capture name shared by the two optional repetitions.
    let src = r#"
        macro_rules! pairs {
            ($($a:literal $(: $b:literal)? ; $c:literal $(: $d:literal)?),*) => {
                0 $( + $a $( + $b )? + $c $( + $d * 2 )? )*
            }
        }
        #[no_mangle] fn f() -> u32 { pairs!(1:2;3,4;5:6) }
    "#;
    let code = &[27, 0x20, 0x70, 0x47];
    assert_eq!(status(src, code), Status::Proved);
    assert!(matches!(status(&src.replace("5:6", "5:7"), code), Status::Mismatch(_)));
}

#[test]
fn invalid_repetitions_are_rejected() {
    for (def, arg) in [
        ("($($x:ident : $x:ident),*) => { 42 }", "x:x"),
        ("($($x:ident),+; $($y:ident),+) => { 0 $( + $x + $y )+ }", "x,x;x"),
        ("($($x:ident),*) => { $x }", "x"),
        ("($($x:ident),*) => { 1 $( + $x )+ }", ""),
        ("($($x:ident),+) => { 1 $( + $x )? }", "x,x"),
        ("($($x:ident),+) => { 1 $( + 1 )+ }", "x,x"),
    ] {
        let src = format!(
            r#"
            macro_rules! inner {{ ($var:ident, $value:expr) => {{ {{let $var = 42u32; $value}} }} }}
            macro_rules! m {{ {def} }}
            #[no_mangle] pub extern "C" fn f(x:u32) -> u32 {{ m!({arg}) }}
        "#
        );
        assert!(
            matches!(status(&src, &[42, 0x20, 0x70, 0x47]), Status::Unsupported(_)),
            "{src}"
        );
    }
}

#[test]
fn captured_expressions_keep_their_scope_across_patterns_and_forwarding() {
    let identity = &[0x70, 0x47][..];
    let boolean = &[0, 0x28, 0, 0xd0, 1, 0x20, 0x70, 0x47][..];
    for (body, code) in [
        ("{ let x=42u32; $arg }", identity),
        ("{ let (y, x) = (0u32, 42u32); $arg }", identity),
        ("{ let (x, y) = (42u32, 0u32); $arg }", identity),
        ("match 42u32 { x if x != 0 => $arg, _ => 0 }", identity),
        ("match 42u32 { x if $arg != 0 => 1, _ => 0 }", boolean),
        ("matches!(42u32, x if $arg != 0) as u32", boolean),
        ("if let Some(x) = Some(42u32) { $arg } else { 0 }", identity),
        ("inner!(x, $arg)", identity),
        (
            "{ let callback = move |x:u32| x + $arg; callback(6) }",
            &[6, 0x30, 0x70, 0x47],
        ),
        (
            "{ let callback = |x:u32| x + $arg; callback(7) }",
            &[7, 0x30, 0x70, 0x47],
        ),
        ("{ let x=5u32; let f=move || x + $arg; f() }", &[5, 0x30, 0x70, 0x47]),
    ] {
        let src = format!(
            r#"
            macro_rules! inner {{ ($var:ident, $value:expr) => {{ {{let $var = 42u32; $value}} }} }}
            macro_rules! m {{ ($arg:expr) => {{ {body} }} }}
            #[no_mangle] pub extern "C" fn f(x:u32) -> u32 {{ m!(x) }}
        "#
        );
        assert_eq!(status(&src, code), Status::Proved, "{body}");
        assert!(
            matches!(status(&src, &[42, 0x20, 0x70, 0x47]), Status::Mismatch(_)),
            "{body}"
        );
    }
}

#[test]
fn generated_functions_and_fields_preserve_public_names() {
    let src = r#"
        #[repr(C)] struct Word { x:u32 }
        macro_rules! make {
            ($function:ident) => {
                #[no_mangle] pub extern "C" fn $function(x:u32)->u32 {
                    let word = Word { x };
                    helper!(word.x)
                }
            }
        }
        macro_rules! helper { ($y:expr) => {{ let x=3u32; x+$y }} }
        make!(f);
    "#;
    let p = cverif::rust::parse_text("demo.rs", src).unwrap();
    assert_eq!(&*p.funcs[0].locals[0].name, "x");
    assert_eq!(status(src, &[3, 0x30, 0x70, 0x47]), Status::Proved);
    let captured = src
        .replace("($function:ident)", "($function:ident,$value:ident)")
        .replace("make!(f)", "make!(f,x)")
        .replace("fn $function(x:", "fn $function($value:")
        .replace("Word { x };", "Word { x:$value };");
    assert_eq!(status(&captured, &[3, 0x30, 0x70, 0x47]), Status::Proved);
}

#[test]
fn a_macro_cannot_capture_a_same_named_outer_closure() {
    let src = r#"
        fn helper()->u32 {3}
        macro_rules! read { () => { helper() } }
        #[no_mangle] pub extern "C" fn f()->u32 { let helper = || 9u32; read!() }
    "#;
    assert_eq!(status(src, &[3, 0x20, 0x70, 0x47]), Status::Proved);
    assert!(matches!(status(src, &[9, 0x20, 0x70, 0x47]), Status::Mismatch(_)));
    let captured = src
        .replace("() => { helper() }", "($item:ident) => { $item() }")
        .replace("read!()", "read!(helper)");
    assert_eq!(status(&captured, &[9, 0x20, 0x70, 0x47]), Status::Proved);
}

#[test]
fn rustc_item_and_expression_macros() {
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        eprintln!("skipping rustc macros: install the {target} target");
        return;
    }
    let src = r#"#![no_std]
        fn helper()->u32 {3}
        macro_rules! read { () => { helper() } }
        fn select<T,U>(x:T,_unused:U)->T {x}
        macro_rules! block {
            ($call:expr) => {
                loop {
                    #[allow(unreachable_patterns)]
                    match $call {
                        0 => { #[allow(unreachable_code)] break 0u32 }
                        #[allow(unused_variables)] n => break n,
                    }
                }
            }
        }
        #[unsafe(no_mangle)] pub fn poll_once(x:u32)->u32 { block!(select::<u32,u8>(x,4)) }
        macro_rules! add { ($expr:expr) => {{ let x=7u32; $expr + x }} }
        macro_rules! guarded { ($n:expr) => { match 11u32 { x if $n < x => $n+1, _ => $n } } }
        #[unsafe(no_mangle)] pub extern "C" fn item()->u32 { let helper = || 9u32; read!() }
        #[unsafe(no_mangle)] pub extern "C" fn collision(x:u32)->u32 { add!(x) }
        #[unsafe(no_mangle)] pub extern "C" fn guard(x:u32)->u32 { guarded!(x) }
        macro_rules! escape { ($expr:expr) => { 'label: { let _ = $expr; break 'label 8u32; } } }
        #[unsafe(no_mangle)] pub extern "C" fn escape_out(x:u32)->u32 {
            'label: {
                let _ = escape!(if x == 0 { break 'label 3u32; } else { 1u32 });
                4u32
            }
        }
        macro_rules! emit {
            ($name:ident, $t:ty, $k:literal) => {
                #[unsafe(no_mangle)] pub extern "C" fn $name(x:$t)->$t { x.wrapping_add($k) }
            }
        }
        emit!(next, u32, 1);
        macro_rules! emit_many {
            ($($name:ident => $k:literal),+ $(,)?) => {
                $( #[unsafe(no_mangle)] pub extern "C" fn $name(x:u32)->u32 { x.wrapping_add($k) } )+
            }
        }
        emit_many!(fourth => 8, fifth => 12,);
        macro_rules! sum { ($base:expr $(, $arg:expr)* $(,)?) => { $base $( + $arg )* } }
        #[unsafe(no_mangle)] pub extern "C" fn sixth(x:u32)->u32 { sum!(x, 10, 20, 30,) }
        #[unsafe(no_mangle)] pub extern "C" fn seventh(x:u32)->u32 { sum!(x) }
        #[unsafe(no_mangle)] pub extern "C" fn checked(x:u32)->u32 {
            assert!(x & 7 < 8, "invalid value {x}");
            assert_eq!(x.wrapping_sub(x), 0);
            if x != 0 { assert_ne!(x, 0); }
            if matches!(x, 2..=5 | 9) { 42 } else { 7 }
        }
        #[unsafe(no_mangle)] pub extern "C" fn next_possible(x:u32)->u32 {
            matches!(x.checked_add(1), Some(n) if n > x) as u32
        }
        #[unsafe(no_mangle)] pub extern "C" fn low_bits(x:u32)->u32 {
            match x & 3 {
                0..=2 => x,
                3 => 17,
                _ => unreachable!("only two bits"),
            }
        }

        macro_rules! child {
            ($name:ident) => {
                #[unsafe(no_mangle)] pub extern "C" fn $name(x:u32)->u32 { adjust!(x) }
            }
        }
        macro_rules! descend { () => { mod leaf; } }
        macro_rules! adjust { ($x:expr) => { $x.wrapping_add(14) } }
        mod before;
        mod glob_calls {
            use crate::before::*;
            fn offset(x:u32)->u32 { x.wrapping_add(13) }
            local_factory!(from_glob);
        }
        mod aliases {
            use crate::before::{offset as delta, emit_private};
            emit_private!(from_private);
            macro_rules! shift { ($x:expr) => { $x.wrapping_add(99) } }
            emit_named!(from_alias);
            use crate::emit_from_file as emit_named;
        }
        macro_rules! adjust { ($x:expr) => { $x.wrapping_add(15) } }
        mod inner_files { mod after; }

        #[macro_use]
        #[path = "support/helpers.rs"]
        mod tools;
        imported!(from_tools);
        #[macro_use] mod overrides;
        imported!(from_override);
        mod later;

        macro_rules! step {
            (r, [$x:expr]) => { $x.rotate_left(1) };
            (s, [$x:expr]) => { $x.rotate_right(1) };
        }
        mod inner {
            #[unsafe(no_mangle)] pub extern "C" fn first(x:u32)->u32 { step!(s, [x ^ 4]) }
            macro_rules! step { ($x:expr) => { $x.swap_bytes() } }
            #[unsafe(no_mangle)] pub extern "C" fn second(x:u32)->u32 { step!(x) }
        }
        #[unsafe(no_mangle)] pub extern "C" fn third(x:u32)->u32 {
            if cfg!(target_endian = "little") { step!(r, [x]) } else { 0 }
        }
    "#;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rustc-macros");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.rs");
    fs::write(&path, src).unwrap();
    fs::create_dir_all(dir.join("before")).unwrap();
    fs::create_dir_all(dir.join("inner_files")).unwrap();
    fs::write(
        dir.join("before.rs"),
        r#"
        child!(from_before);
        macro_rules! bias { ($v:expr) => { $v.wrapping_add(27) } }
        pub(crate) use bias as offset;
        macro_rules! bias { ($v:expr) => { $v.wrapping_add(29) } }
        macro_rules! emit_private {
            ($name:ident) => {
                #[unsafe(no_mangle)] pub fn $name(x:u32)->u32 { delta!(x) }
            }
        }
        pub(super) use emit_private;
        macro_rules! local_factory {
            ($name:ident) => {
                #[unsafe(no_mangle)] pub fn $name(x:u32)->u32 { offset(offset!(x)) }
            }
        }
        pub(super) use local_factory;
        #[macro_export] macro_rules! shift { ($x:expr) => { $x.wrapping_add(23) } }
        #[macro_export] macro_rules! emit_from_file {
            ($name:ident) => {
                #[unsafe(no_mangle)] pub fn $name(x:u32)->u32 { $crate::shift!(x) }
            }
        }
        macro_rules! adjust { ($x:expr) => { $x.wrapping_add(16) } }
        descend!();
    "#,
    )
    .unwrap();
    fs::write(dir.join("before/leaf.rs"), "child!(from_leaf);").unwrap();
    fs::write(dir.join("inner_files/after.rs"), "child!(from_after);").unwrap();
    fs::create_dir_all(dir.join("support")).unwrap();
    fs::write(
        dir.join("support/helpers.rs"),
        r#"
        #[macro_use] mod nested;
        macro_rules! imported {
            ($name:ident) => {
                #[unsafe(no_mangle)] pub fn $name(x:u32)->u32 { adjust!(x) }
            }
        }
        child!(inside_tools);
        "#,
    )
    .unwrap();
    let nested = dir.join("support/nested.rs");
    fs::write(&nested, "macro_rules! adjust { ($x:expr) => { $x.wrapping_add(17) } }").unwrap();
    fs::write(
        dir.join("overrides.rs"),
        "macro_rules! adjust { ($x:expr) => { $x.wrapping_add(18) } }",
    )
    .unwrap();
    fs::write(dir.join("later.rs"), "child!(from_later);").unwrap();
    let obj = dir.join("app.o");
    let output = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            target,
            "-C",
            "opt-level=2",
        ])
        .arg(&path)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let run = || {
        let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .arg(&obj)
            .arg(&dir)
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_ne!(
            out.status.code(),
            Some(2),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), stdout)
    };
    let (status, stdout) = run();
    assert_eq!(status, Some(0), "{stdout}");
    for name in [
        "item",
        "poll_once",
        "escape_out",
        "collision",
        "guard",
        "next",
        "first",
        "second",
        "third",
        "fourth",
        "fifth",
        "sixth",
        "seventh",
        "checked",
        "next_possible",
        "low_bits",
        "from_before",
        "from_alias",
        "from_private",
        "from_glob",
        "from_after",
        "from_leaf",
        "inside_tools",
        "from_tools",
        "from_override",
        "from_later",
    ] {
        assert!(
            stdout
                .lines()
                .any(|l| l.starts_with("PROVED") && l.split_whitespace().nth(1) == Some(name)),
            "{name}: {stdout}"
        );
    }
    fs::write(&nested, "macro_rules! adjust { ($x:expr) => { $x.wrapping_add(21) } }").unwrap();
    let before = dir.join("before.rs");
    let changed = fs::read_to_string(&before)
        .unwrap()
        .replace("wrapping_add(23)", "wrapping_add(24)")
        .replace("wrapping_add(27)", "wrapping_add(28)");
    fs::write(&before, changed).unwrap();
    fs::write(
        &path,
        src.replace("fn helper()->u32 {3}", "fn helper()->u32 {4}")
            .replace("break 'label 3u32", "break 'label 5u32")
            .replace("break 0u32", "break 8u32")
            .replace("let x=7u32", "let x=9u32")
            .replace("match 11u32", "match 12u32")
            .replace("rotate_right(1)", "rotate_right(2)")
            .replace("fifth => 12", "fifth => 13")
            .replace("2..=5 | 9", "2..=5 | 10")
            .replace("wrapping_add(14)", "wrapping_add(99)"),
    )
    .unwrap();
    let (status, stdout) = run();
    assert_eq!(status, Some(1), "{stdout}");
    for name in ["from_leaf", "from_after", "from_override", "from_later"] {
        assert!(
            stdout.lines().any(|l| l.starts_with("PROVED") && l.contains(name)),
            "{stdout}"
        );
    }
    for name in [
        "first",
        "fifth",
        "from_before",
        "from_alias",
        "from_private",
        "from_glob",
        "inside_tools",
        "from_tools",
        "checked",
        "item",
        "poll_once",
        "collision",
        "guard",
        "escape_out",
    ] {
        assert!(
            stdout.lines().any(|l| l.starts_with("MISMATCH") && l.contains(name)),
            "{stdout}"
        );
    }
}

#[test]
fn assertions_must_hold_on_every_reaching_path() {
    let identity = &[0x70, 0x47];
    let function = |body: &str| {
        format!(
            r#"
        macro_rules! zero {{ () => {{ 0u32 }} }}
        #[no_mangle] pub extern "C" fn f(x:u32) -> u32 {{ {body} x }}
    "#
        )
    };
    let checked = function(
        r#"
        if x != zero!() { assert_ne!(x, 0, "bad value {}", 10 / x); }
        core::assert_eq!(x.wrapping_sub(x), zero!(),);
        assert!(matches!(x, 0..=10 | 11..,));
        assert!(x == x, "never evaluated {}", 1u32 / x);
    "#,
    );
    assert_eq!(status(&checked, identity), Status::Proved);
    for check in [
        "assert!(false);",
        "assert!(x < 10);",
        "assert_eq!(x, 1);",
        "assert_ne!(x, 7);",
    ] {
        let result = status(&function(check), identity);
        assert!(
            matches!(&result, Status::Unsupported(why) if why.contains("assertion may panic")),
            "{check}: {result:?}"
        );
    }
    let src = r#"
        #[no_mangle] pub extern "C" fn f(mut x:u32)->u32 {
            assert_eq!({ x = x.wrapping_add(1); x }, x);
            x
        }
    "#;
    assert_eq!(status(src, &[1, 0x30, 0x70, 0x47]), Status::Proved);
    assert!(matches!(status(src, identity), Status::Mismatch(_)));
}

#[test]
fn debug_assertions_need_the_build_flag_and_skip_disabled_operands() {
    let src = r#"
        #[no_mangle] pub extern "C" fn f(mut x:u32)->u32 {
            debug_assert_eq!({ x = x.wrapping_add(1); x }, x);
            debug_assert_ne!(x, x.wrapping_add(1));
            debug_assert!(x == x);
            x
        }
    "#;
    let check = |src: &str, opts: &c::Options, add: bool| {
        let p = c::parse_text("app.rs", src, opts).unwrap();
        let bytes: &[u8] = if add { &[1, 0x30, 0x70, 0x47] } else { &[0x70, 0x47] };
        let image = Image::from_raw(bytes, 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    let mut opts = c::Options::default();
    assert!(matches!(check(src, &opts, false), Status::Unsupported(why) if why.contains("debug_assertions")));
    opts.rust.complete = true;
    assert_eq!(check(src, &opts, false), Status::Proved);
    assert!(matches!(check(src, &opts, true), Status::Mismatch(_)));
    let constrained = r#"
        #[no_mangle] pub extern "C" fn f(x:u32)->u32 {
            let high = 0xffff_ffff;
            debug_assert_eq!(high, u32::MAX);
            x.wrapping_add((high >> 31) as u32)
        }
    "#;
    assert_eq!(check(constrained, &opts, true), Status::Proved);
    let may_fail = src.replace("debug_assert!(x == x)", "debug_assert!(false)");
    assert_eq!(check(&may_fail, &opts, false), Status::Proved);
    opts.rust.add_cfg("debug_assertions").unwrap();
    assert_eq!(check(src, &opts, true), Status::Proved);
    assert!(matches!(check(&may_fail, &opts, true), Status::Unsupported(why) if why.contains("assertion may panic")));
}

#[test]
fn matches_evaluates_once_and_guards_are_conditional() {
    let src = r#"
        #[no_mangle] pub extern "C" fn f(mut x:u32)->u32 {
            assert!(matches!({ x = x.wrapping_add(1); x }, _));
            assert!(matches!(x, 0) || matches!(x, n @ 1.. if n / n == 1));
            if x < u32::MAX {
                assert!(core::matches!(x.checked_add(1), Some(v) if v > x,));
            } else {
                assert!(matches!(x.checked_add(1), None));
            }
            x
        }
    "#;
    assert_eq!(status(src, &[1, 0x30, 0x70, 0x47]), Status::Proved);
    let changed = src.replace("v > x", "v < x");
    assert!(matches!(
        status(&changed, &[1, 0x30, 0x70, 0x47]),
        Status::Unsupported(_)
    ));
}

#[test]
fn standard_macro_names_can_be_shadowed() {
    let f = "#[no_mangle] pub fn f(x:u32)->u32 { assert!(true); x }";
    let refused = |source: &str, name: &str| {
        let error = cverif::rust::parse_text("app.rs", source).err().unwrap();
        let expected = format!("'{name}!' on line 1 may add items to the crate");
        assert!(error.contains(&expected), "{source}: {error}");
    };
    // The macro of another crate under the name is not read, and it
    // could add an item to this crate.
    for prefix in ["use external::assert;", "use external::other as assert;"] {
        refused(&format!("{prefix} {f}"), "assert");
    }
    let local = "macro_rules! assert { ($a:pat) => { 1 } }";
    assert!(matches!(
        status(&format!("{local} {f}"), &[0x70, 0x47]),
        Status::Unsupported(_)
    ));
    let f = "#[no_mangle] pub fn f(x:u32)->u32 { matches!(x, _) as u32 }";
    let shadow = "macro_rules! matches { ($x:expr, _) => { false } }";
    assert_eq!(status(&format!("{shadow} {f}"), &[0, 0x20, 0x70, 0x47]), Status::Proved);
    refused(&format!("use other::matches; {f}"), "matches");
    refused(&f.replace("matches!", "other::matches!"), "other::matches");
}

#[test]
fn explicit_panics_are_obligations_in_diverging_arms() {
    let identity = &[0x70, 0x47];
    for text in [
        "panic!(\"bad {}\", x)",
        "unreachable!()",
        "todo!()",
        "core::unimplemented!()",
    ] {
        let src = format!("#[no_mangle] fn f(x:u32)->u32 {{ let a=if x!=x {{ {text}; }} else {{ x }}; a }}");
        let result = status(&src, identity);
        assert_eq!(result, Status::Proved, "{text}: {result:?}");
        let possible = src.replace("x!=x", "x!=0");
        let result = status(&possible, identity);
        assert!(
            matches!(&result,Status::Unsupported(why) if why.contains("panic macro")),
            "{text}: {result:?}"
        );
        let src = format!("#[no_mangle] fn f(x:u32)->u32 {{ match x & 3 {{ 0..=3 => x, _ => {text} }} }}");
        assert_eq!(status(&src, identity), Status::Proved);
        assert!(matches!(
            status(&src.replace("x & 3", "x & 7"), identity),
            Status::Unsupported(_)
        ));
    }
    let local = "macro_rules! panic { () => { 7u32 } } #[no_mangle] fn f(x:u32)->u32 { panic!() }";
    assert!(matches!(status(local, identity), Status::Mismatch(_)));
}

#[test]
fn unsafe_associated_items_expand_after_cfg() {
    let src = include_str!("corpus/rust_macro_associated.rs");
    let changed = src.replace("wrapping_add(7)", "wrapping_add(9)");
    let p = cverif::rust::parse_text("changed.rs", &changed).unwrap();
    rust_source::check_fixture_with("rust_macro_associated", 1, |image| {
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 1);
        assert!(
            matches!(r.funcs[0].status, Status::Mismatch(_)),
            "{:?}",
            r.funcs[0].status
        );
    });
    // An enabled invocation without a definition must still prevent
    // expansion, whether in the trait or its implementation.
    for which in 0..2 {
        let mut cases = src.match_indices("#[cfg(any())]");
        let (at, attr) = cases.nth(which).unwrap();
        let mut enabled = src.to_owned();
        enabled.replace_range(at..at + attr.len(), "");
        assert!(cverif::rust::parse_text("missing.rs", &enabled).is_err());
    }
}

/// A wrapper can pass an entire statement through a second macro, as
/// memchr's trace! does when it gates an optional dependency (#264).
#[test]
fn forwarded_statement_cfg_uses_the_callers_features() {
    let src = include_str!("corpus/rust_macro_forwarded_cfg.rs");
    let mut off = c::Options::default();
    off.rust.complete = true;
    let mut on = off.clone();
    on.rust.add_cfg(r#"feature="logging""#).unwrap();
    for (options, opposite, flags) in [
        (&off, &on, &[][..]),
        (&on, &off, &["--cfg", r#"feature="logging""#][..]),
    ] {
        let changed = c::parse_text("app.rs", src, opposite).unwrap();
        rust_source::check_fixture_with_flags("rust_macro_forwarded_cfg", 1, options, flags, |image| {
            let report = verify(&changed, image, &Default::default());
            assert!(matches!(report.funcs[0].status, Status::Mismatch(_)));
        });
    }
    let missing = src.replace("$v = $v.wrapping_add(3)", "optional::emit!($v)");
    c::parse_text("app.rs", &missing, &off).unwrap();
    for opts in [&on, &c::Options::default()] {
        assert!(c::parse_text("app.rs", &missing, opts).is_err_and(|e| e.contains("optional::emit!")));
    }
    // The semicolon of a let or a repeat expression does not
    // terminate its initializer as a standalone macro statement.
    for expression in ["let _ = trace!(x);", "let _ = [trace!(x); 1];"] {
        let operand = missing.replacen("trace!(x);", expression, 1);
        assert!(c::parse_text("app.rs", &operand, &off).is_err_and(|e| e.contains("optional::emit!")));
    }
}
