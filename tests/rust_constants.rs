//! Rust constant evaluation reads source independently of the Thumb object.
#[path = "support/rust_source.rs"]
mod rust_source;

use cverif::image::Image;
use cverif::verify::{Status, verify};

fn result(src: &str, value: u8) -> Status {
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let image = Image::from_raw(&[value, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &image, &Default::default()).funcs.remove(0).status
}

#[test]
fn scalar_constants_compute_at_the_declared_width() {
    for (init, n) in [
        ("(255u8.wrapping_add(4)) as u32", 3),
        ("(254u8.saturating_add(2)) as u32", 255),
        ("(1u8.rotate_right(9)) as u32", 128),
        ("(0x8200u16.swap_bytes()) as u32", 130),
        ("(0x8000000000000001u64).count_ones()", 2),
        ("7u32.next_power_of_two()", 8),
        ("0u32.pow(0)", 1),
        ("0u8.wrapping_pow(0) as u32", 1),
        ("3u8.wrapping_pow(u32::MAX) as u32", 171),
        ("3u8.overflowing_pow(u32::MAX).0 as u32", 171),
        ("3u8.overflowing_pow(u32::MAX).1 as u32", 1),
        ("(-2i8).saturating_pow(u32::MAX) as u8 as u32", 128),
        ("(-2i8).saturating_pow(u32::MAX - 1) as u32", 127),
        ("{let mut x=7u32; let _=(1u32,{x=3; x}).0; x}", 3),
        ("0u8.trailing_zeros()", 8),
        ("(1u8.wrapping_shl(9)) as u32", 2),
        ("(-128i8).unsigned_abs() as u32", 128),
        ("((-2i8 as i32) + 10) as u32", 8),
        ("(-128i8).wrapping_div(-1) as u8 as u32", 128),
        ("{let mut x = 3u32; x *= 5; x - 1}", 14),
        ("{let mut x = 0u32; loop { x += 1; if x == 11 {break x;} }}", 11),
        ("{let mut x = 0u32; while x < 7 {x += 1;} x}", 7),
        ("if false && 2u32 / 0 == 0 { 0 } else { 7 }", 7),
    ] {
        let src = format!("const VALUE:u32 = {init}; #[no_mangle] fn f()->u32 {{ VALUE }}");
        assert_eq!(result(&src, n), Status::Proved, "{init}");
        assert!(matches!(result(&src, n ^ 1), Status::Mismatch(_)), "{init}");
    }
}

#[test]
fn unresolved_panicking_and_unbounded_constants_fail_closed() {
    for init in [
        "255u8 + 1",
        "0u8 - 1",
        "128u8 * 2",
        "16u8.pow(2)",
        "2u8.strict_pow(u32::MAX)",
        "(1u8, 1u8 / 0).0",
        "1u8 << 8",
        "1u8 >> 256u64",
        "1u8 / 0",
        "1u8.wrapping_rem(0)",
        "(-128i8 / -1i8) as u8",
        "(-128i8 % -1i8) as u8",
        "0u8.ilog2() as u8",
        "129u8.next_power_of_two()",
        "outer(0)",
        "other(0)",
        "ordinary(0)",
        "bad(0)",
        "unavailable(0)",
        "{ let mut n=0u8; while true { n=n.wrapping_add(1); } n }",
        "{assert!(false);0}",
    ] {
        let src = format!(
            r#"
            const fn outer(x:u8)->u8 {{outer(x)}}
            const fn other(x:u8)->u8 {{x + VALUE}}
            fn ordinary(x:u8)->u8 {{x}}
            const fn bad(x:u8)->u8 {{assert!(x>0); x}}
            #[cfg(uncertain)] const fn unavailable(x:u8)->u8 {{x}}
            const VALUE:u8 = {init};
            #[no_mangle] fn f()->u32 {{ VALUE as u32 }}
        "#
        );
        assert!(matches!(result(&src, 0), Status::Unsupported(_)), "{init}");
    }
}

#[test]
fn const_fn_uses_defining_scope_and_propagates_core_assumptions() {
    let src = r#"
        use crate::inner::compute as run;
        const N:usize=run(2);
        const BASE:usize=1;
        mod inner {
            pub const fn compute(x: Word)->Word { add(x,BASE) }
            const fn add(x:Word,y:Word)->Word { x + y }
            type Word=usize;
            const BASE:usize=core::mem::size_of::<u32>();
        }
        #[no_mangle] fn f()->usize { const BASE:usize=7; const RESULT:usize=run(BASE); RESULT + N }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let image = Image::from_raw(&[17, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let r = verify(&p, &image, &Default::default());
    assert_eq!(r.funcs[0].status, Status::Proved);
    assert!(r.funcs[0].assumes.iter().any(|s| s.contains("standard core library")));
    assert!(matches!(
        result(&src.replace("add(x,BASE)", "add(x,crate::BASE)"), 17),
        Status::Mismatch(_)
    ));
}

#[test]
fn rustc_computes_the_same_constants() {
    rust_source::check_fixture_with("rust_const_fn", 19, |image| {
        let src = include_str!("corpus/rust_const_fn.rs")
            .replace("gcd(84, 36)", "gcd(81, 36)")
            .replace("gcd(18, 27)", "gcd(18, 30)")
            .replace("bytes::<u32, 7>", "bytes::<u16, 7>");
        let p = cverif::rust::parse_text("rust_const_fn.rs", &src).unwrap();
        let r = verify(&p, image, &Default::default());
        for name in ["recursive", "generic_values", "generic_sizes"] {
            assert!(
                r.funcs
                    .iter()
                    .any(|f| f.name == name && matches!(f.status, Status::Mismatch(_))),
                "{name}"
            );
        }
    });
}

#[test]
fn static_data_is_checked_against_the_evaluated_initializer() {
    let source = r#"
        const fn g(x:u32)->u32 { x + 1 }
        #[no_mangle] static STATE: u32 = { let n = 7; g(n) };
    "#;
    let p = cverif::rust::parse_text("app.rs", source).unwrap();
    for byte in [8, 0] {
        let image = Image::from_raw(&[byte, 0, 0, 0], 0x1000, "00001000 D STATE\n").unwrap();
        let r = verify(&p, &image, &Default::default());
        assert!(r.data_unverified.is_empty(), "{:?}", r.data_unverified);
        if byte == 8 {
            assert_eq!(r.data_checked, 1);
            assert!(r.data_issues.is_empty());
        } else {
            assert!(r.data_issues.iter().any(|d| d.starts_with("STATE")));
        }
    }
}

#[test]
fn lengths_require_an_entire_constant_expression() {
    for len in [
        "other()",
        "3 + 1 / 0",
        "4 unknown",
        "width(5) - 10",
        "4 + n",
        "4294967300usize",
        "4u8",
        "4usize << 32",
    ] {
        let src = format!(
            r#"
            const fn width(x:usize)->usize {{ x+1 }}
            #[no_mangle] fn f()->usize {{
                let n=0usize;
                let a:[u8;4] = [1; {len}];
                a.len()
            }}"#
        );
        assert!(matches!(result(&src, 4), Status::Unsupported(_)), "{len}");
    }
}

#[test]
fn inline_constants_cannot_read_runtime_bindings_or_evaluate_panics() {
    for body in ["n", "assert!(false); 4", "4u32 / 0", "u32::MAX + 5"] {
        let src = format!("#[no_mangle] fn f()->u32 {{ let n=4u32; const {{ {body} }} }}");
        assert!(matches!(result(&src, 4), Status::Unsupported(_)), "{body}");
    }
    let deep = format!(
        "#[no_mangle] fn f()->u32 {{ {} 4u32 {} }}",
        "const {".repeat(32),
        "}".repeat(32)
    );
    assert!(matches!(result(&deep, 4), Status::Unsupported(_)));
}

#[test]
fn braced_lengths_and_inline_values_are_checked_against_the_image() {
    let src = r#"
        const fn twice(n: usize) -> usize { n*2 }
        #[no_mangle] fn f()->usize {
            let a:[u8; twice(2)] = [5; twice(1)+2];
            let first = a.first_chunk::<{twice(1)}>().unwrap();
            first.len() + const { twice(3) }
        }
    "#;
    assert_eq!(result(src, 8), Status::Proved);
    for change in [
        src.replace("twice(3)", "twice(5)"),
        src.replace("{twice(1)}", "{twice(2)}"),
    ] {
        assert!(matches!(result(&change, 8), Status::Mismatch(_)));
    }
    let deep = format!(
        "#[no_mangle] fn f()->usize {{ let a=[0u8; {} 4 {}]; a.len() }}",
        "core::mem::size_of::<[u8;".repeat(24),
        "]>()".repeat(24)
    );
    assert!(matches!(result(&deep, 4), Status::Unsupported(_)));
}

#[test]
fn alias_defaults_need_braces_around_compound_counts() {
    let source = r#"
        type Buf<const N:usize = { 16 >> 2 }> = [u8; N];
        #[no_mangle] fn f()->usize { core::mem::size_of::<Buf>() }
    "#;
    assert_eq!(result(source, 4), Status::Proved);
    assert!(matches!(
        result(&source.replace("16 >> 2", "16 >> 1"), 4),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        result(&source.replace("{ 16 >> 2 }", "3+1"), 4),
        Status::Unsupported(_)
    ));
}

#[test]
fn const_calls_respect_inherent_owners_and_generic_bindings() {
    let src = r#"
        #[repr(C)] struct Packet<const N:usize>([u8;N]);
        impl<const N:usize> Packet<N> {
            const fn width()->usize { N + 1 }
        }
        type A=Packet<2>;
        type B=Packet<6>;
        const SIZE:usize = A::width() + <B>::width();
        #[no_mangle] fn f()->usize { SIZE }
    "#;
    assert_eq!(result(src, 10), Status::Proved);
    assert!(matches!(
        result(&src.replace("<B>::", "<A>::"), 10),
        Status::Mismatch(_)
    ));
    for change in [
        src.replace("const fn", "fn"),
        src.replace("const fn", "#[cfg(unknown)] const fn"),
        src.replace("N + 1", "Self::width()"),
    ] {
        assert!(matches!(result(&change, 10), Status::Unsupported(_)));
    }
}

#[test]
fn floating_constants_round_and_cast_at_each_declared_width() {
    for (expression, n) in [
        ("(-3.75f64 as i8 + 9) as u32", 6),
        ("(((-8i8 as f32) + 10.5) * 4.0) as u32", 10),
        ("(f32::INFINITY as u8) as u32", 255),
        ("f32::from_bits(0x7fc0_0042).to_bits() & 255", 66),
        ("f32::from_bits(0x7fc0_0042) as u32", 0),
        ("(1.0f32 / -0.0).is_sign_negative() as u32", 1),
        ("(0.0f32 == -0.0) as u32", 1),
        ("(f32::from_bits(0x7fc0_0000) != 3.0) as u32", 1),
        ("(f32::from_bits(0x7fc0_0000) <= 0.0) as u32", 0),
        ("(0.0f32).next_up().to_bits()", 1),
        ("(3.0f32.copysign(-1.0)).abs() as u32", 3),
        ("(3.0f32.max(4.0) + 0.5) as u32", 4),
        ("(3.0f64.clamp(1.0,2.0)) as u32", 2),
        ("((16777217.0f64 as f32) - 16777216.0) as u32", 0),
    ] {
        let src = format!("const VALUE:u32={expression}; #[no_mangle] fn f()->u32 {{ VALUE }}");
        assert_eq!(result(&src, n), Status::Proved, "{expression}");
        assert!(matches!(result(&src, n ^ 1), Status::Mismatch(_)), "{expression}");
    }
    for expression in [
        "0.0f32/0.0",
        "f32::INFINITY - f32::INFINITY",
        "(-0.0f32).min(0.0)",
        "f64::from_bits(0x7ff8_0000_0000_0012) as f32",
        "3.0f32.clamp(3.0,1.0)",
    ] {
        let src = format!("const VALUE:f32={expression}; #[no_mangle] fn f()->u32 {{ VALUE.to_bits() }}");
        assert!(matches!(result(&src, 0), Status::Unsupported(_)), "{expression}");
    }
}

#[test]
fn float_statics_keep_signed_zero_and_exact_nan_payloads() {
    let src = r#"
        const fn halve(v:f32)->f32 { v * 0.5 }
        #[no_mangle] static DATA:[f32;3] = [-0.0,halve(9.0),f32::from_bits(0x7fc0_0011)];
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let bytes = [
        (-0.0f32).to_le_bytes(),
        4.5f32.to_le_bytes(),
        0x7fc0_0011u32.to_le_bytes(),
    ]
    .concat();
    for changed in [None, Some(3), Some(6), Some(8)] {
        let mut image = bytes.clone();
        if let Some(i) = changed {
            image[i] ^= 0x80;
        }
        let image = Image::from_raw(&image, 0x1000, "00001000 D DATA\n").unwrap();
        let r = verify(&p, &image, &Default::default());
        assert!(r.data_unverified.is_empty(), "{:?}", r.data_unverified);
        assert_eq!(r.data_issues.is_empty(), changed.is_none(), "{:?}", r.data_issues);
        if changed.is_none() {
            assert_eq!(r.data_checked, 1);
        }
    }
}

#[test]
fn generic_unit_owners_keep_distinct_const_values_in_static_data() {
    let src = r#"
        struct Offset<const N: usize>;
        impl<const N: usize> Offset<N> {
            const fn add(x:u32)->u32 { x + Self::amount() }
            const fn amount()->u32 { N as u32 }
        }
        type Small = Offset<3>;
        #[no_mangle] static DATA:[u32;3] = [
            Small::add(7), Offset::<5>::add(7), Offset::<3>::add(1)
        ];
    "#;
    let image = Image::from_raw(&[10, 0, 0, 0, 12, 0, 0, 0, 4, 0, 0, 0], 0x1000, "00001000 D DATA\n").unwrap();
    for input in [src.to_owned(), src.replace("::<5>", "::<3>")] {
        let p = cverif::rust::parse_text("app.rs", &input).unwrap();
        let r = verify(&p, &image, &Default::default());
        assert!(r.data_unverified.is_empty(), "{:?}", r.data_unverified);
        assert_eq!(r.data_checked, 1);
        assert_eq!(r.data_issues.is_empty(), input == src);
    }
}

#[test]
fn block_const_functions_resolve_forward_references_and_keep_their_scope() {
    let src = r#"
        const fn width()->usize { 11 }
        #[no_mangle] fn f()->usize {
            const N:usize=width();
            const fn width()->Word { bump(BASE) }
            const fn bump(n:Word)->Word { n+1 }
            type Word=usize;
            const BASE: Word=2;
            let outer=|| const { width() };
            let inner={
                const fn width()->usize { 7 }
                let data=[0u8;width()];
                data.len()+outer()
            };
            inner + N + const { crate::width() }
        }
    "#;
    assert_eq!(result(src, 24), Status::Proved);
    for change in [
        src.replace("11", "10"),
        src.replace("n+1", "n+2"),
        src.replace("{ 7 }", "{ 9 }"),
        src.replace("crate::width", "width"),
    ] {
        assert!(matches!(result(&change, 24), Status::Mismatch(_)), "{change}");
    }
}

#[test]
fn nested_constants_and_functions_in_a_constant_expression() {
    let src = r#"
        const fn calc(x:u32)->u32 {
            const fn step(n:u32)->u32 {
                const fn bias()->u32 { 1 }
                n + bias()
            }
            step(x)
        }
        const RESULT:u32={
            const fn step(n:u32)->u32 { n + EXTRA }
            const EXTRA:u32 = 4;
            step(calc(2))
        };
        #[no_mangle] fn f()->u32 { RESULT }
    "#;
    assert_eq!(result(src, 7), Status::Proved);
    assert!(matches!(
        result(&src.replace("EXTRA:u32 = 4", "EXTRA:u32 = 5"), 7),
        Status::Mismatch(_)
    ));
}

#[test]
fn invalid_local_const_functions_do_not_select_an_outer_item() {
    for body in [
        "const fn g()->u32 { x } const V:u32=g(); V",
        "const fn g()->u32 { g() } const V:u32=g(); V",
        "const fn g()->u32 { 7 } const fn g()->u32 { 8 } const V:u32=g(); V",
        "const fn g()->u32 { V } const V:u32=g(); V",
        "const fn g()->u32 { 8 } g()",
        "const fn g()->u32 { 7 } const V:u32=g(1); V",
        "const fn g()->u32 { 1/0 } const V:u32=g(); V",
        "const fn g()->u32 { missing() } const V:u32=g(); V",
    ] {
        let src = format!("const fn g()->u32 {{7}} #[no_mangle] fn f()->u32 {{ let x=7u32; {body} }}");
        assert!(matches!(result(&src, 7), Status::Unsupported(_)), "{body}");
    }
    let deep = (0..24).fold("7".to_owned(), |v, _| format!("{{const N:u32={v}; N}}"));
    let src = format!("const V:u32={deep}; #[no_mangle] fn f()->u32 {{ V }}");
    assert!(matches!(result(&src, 7), Status::Unsupported(_)));
}

#[test]
fn generic_const_calls_use_their_own_arguments_and_defining_module() {
    let src = r#"
        use crate::math::offset as add;
        const BASE:u32=20;
        const fn id<T:Copy>(x:T)->T { x }
        const fn wrap<const N:u32>(x:u32)->u32 { add::<N>(id(x)) }
        const A:u32=wrap::<2>(id::<u8>(4) as u32);
        mod math {
            pub const fn offset<const N:u32>(x:u32)->u32 { x + N + BASE }
            const BASE:u32=1;
        }
        #[no_mangle] fn f()->u32 {
            const BASE:u32=3;
            const B:u32=add::<{BASE + 1}>(id(5u32));
            A + B + const { wrap::<1>(BASE) }
        }
    "#;
    assert_eq!(result(src, 22), Status::Proved);
    for change in [
        src.replace("wrap::<2>", "wrap::<3>"),
        src.replace("id(5u32)", "id(6u32)"),
        src.replace("x + N + BASE", "x + N + crate::BASE"),
        src.replace("BASE:u32=3", "BASE:u32=5"),
    ] {
        assert!(matches!(result(&change, 22), Status::Mismatch(_)), "{change}");
    }
}

#[test]
fn recursive_generic_const_calls_and_array_lengths() {
    let src = r#"
        const fn bytes<T,const N:usize>()->usize { core::mem::size_of::<T>() * N }
        const fn count<const N:usize>(x:usize)->usize {
            if x==0 { N } else { count::<N>(x-1)+1 }
        }
        const fn size()->usize { count::<{bytes::<u16,3>()}>(2) }
        #[no_mangle] fn f()->usize {
            let b=[0u8;size()];
            b.len() + const { bytes::<u8,4>() }
        }
    "#;
    assert_eq!(result(src, 12), Status::Proved);
    assert!(matches!(
        result(&src.replace("u16,3", "u32,3"), 12),
        Status::Mismatch(_)
    ));
}

#[test]
fn invalid_and_nonterminating_generic_constants_stay_unsupported() {
    for init in [
        "id::<u8>(255 + 1)",
        "id::<u8>(1u16)",
        "id::<u8,u16>(1)",
        "id::<u8>()",
        "id::<u8>(0,1)",
        "id::<u8>(255) + 1",
        "id::<u8>(other())",
        "unknown::<u8>(1)",
        "bounded(1u8)",
        "add::<{255u8 + 1}>(0)",
        "add::<1>(255)",
        "forever::<1>()",
        "self_arg::<1>()",
    ] {
        let src = format!(
            r#"
            const fn id<T:Copy>(x:T)->T {{ x }}
            const fn bounded<T:Missing>(x:T)->T {{ x }}
            const fn add<const N:u8>(x:u8)->u8 {{ x + N }}
            const fn forever<const N:u8>()->u8 {{ forever::<N>() }}
            const fn self_arg<const N:u8>()->u8 {{ self_arg::<{{ self_arg::<1>() }}>() }}
            const V:u8={init};
            #[no_mangle] fn f()->u32 {{ V as u32 }}
        "#
        );
        assert!(matches!(result(&src, 0), Status::Unsupported(_)), "{init}");
    }
}

#[test]
fn generic_block_items_keep_their_own_scope_when_called_from_a_nested_block() {
    let src = r#"
        const fn add<const N:u32>(x:u32)->u32 { x + N }
        #[no_mangle] fn f()->u32 {
            const TOTAL:u32=add::<2>(1);
            const fn add<const N:u32>(x:Word)->Word { x + N + BASE }
            type Word=u32;
            const BASE:Word=3;
            let inside={
                const BASE:u32=9;
                const { add::<4>(BASE) }
            };
            let other={
                const fn add<const N:u32>(x:u32)->u32 { x + N * BASE }
                const { add::<2>(1) }
            };
            TOTAL + inside + other + const { crate::add::<1>(1) }
        }
    "#;
    assert_eq!(result(src, 31), Status::Proved);
    for changed in [
        src.replace("BASE:Word=3", "BASE:Word=5"),
        src.replace("BASE:u32=9", "BASE:u32=10"),
        src.replace("N * BASE", "N + BASE"),
    ] {
        assert!(matches!(result(&changed, 31), Status::Mismatch(_)), "{changed}");
    }
    for changed in [
        src.replace("x + N + BASE", "x + N + TOTAL"),
        src.replace("x + N * BASE", "x + N * inside"),
        src.replace("const { add::<2>(1) }", "add::<2>(1)"),
    ] {
        assert!(matches!(result(&changed, 31), Status::Unsupported(_)), "{changed}");
    }
}

#[test]
fn generic_inherent_const_functions_keep_owner_and_call_arguments_separate() {
    let src = r#"
        struct Table<const N:usize>;
        impl<const N:usize> Table<N> {
            const BASE:usize=N*2;
            const fn size<T, const K:usize>()->usize {
                Self::count::<K>() * core::mem::size_of::<T>()
            }
            const fn count<const K:usize>()->usize { Self::BASE + K }
            const fn id<T: Copy>(x:T)->T { x }
        }
        type Small=Table<2>;
        const A:usize=Small::size::<u8,1>();
        const B:usize=Table::<3>::size::<u16,1>();
        const C:usize=<Small>::size::<u32,2>();
        #[no_mangle] fn f()->usize {
            const EXTRA:usize=Table::<5>::id(3usize);
            A+B+C+EXTRA
        }
    "#;
    assert_eq!(result(src, 46), Status::Proved);
    for change in [
        src.replace("Table<2>", "Table<1>"),
        src.replace("Table::<3>", "Table::<2>"),
        src.replace("u32,2", "u16,2"),
        src.replace("Self::BASE + K", "N + K"),
    ] {
        assert!(matches!(result(&change, 46), Status::Mismatch(_)), "{change}");
    }
    for change in [
        src.replace("const fn count", "fn count"),
        src.replace("Self::count::<K>()", "Self::count::<UNKNOWN>()"),
        src.replace("const fn id", "#[cfg(missing)] const fn id"),
    ] {
        assert!(matches!(result(&change, 46), Status::Unsupported(_)), "{change}");
    }
}
