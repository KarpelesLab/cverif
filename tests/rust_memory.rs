//! Rust references and array access with source bounds obligations.
use cverif::image::{Image, SymKind};
use cverif::verify::{Options, Report, Status, verify};
use std::{path::Path, process::Command};

fn raw(src: &str, code: &[u8]) -> Status {
    let p = cverif::rust::parse_text("input.rs", src).unwrap();
    let i = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    let r = verify(&p, &i, &Options::default());
    assert_eq!(r.funcs.len(), 1, "{:?}", r.absent);
    r.funcs[0].status.clone()
}

#[test]
fn safe_index_is_a_proof_obligation() {
    // ldr r0, [r0, #4]; bx lr
    let code = &[0x40, 0x68, 0x70, 0x47];
    let src = "#[no_mangle] pub fn f(a:&[u32; 2], i:usize) -> u32 { a[1] }";
    assert_eq!(raw(src, code), Status::Proved);
    assert!(matches!(raw(&src.replace("a[1]", "a[0]"), code), Status::Mismatch(_)));
    for index in ["2", "i", "i % 3"] {
        let status = raw(&src.replace("a[1]", &format!("a[{index}]")), code);
        assert!(matches!(status, Status::Unsupported(_)), "{index}: {status:?}");
    }
}

#[test]
fn aliasing_through_borrowed_locals() {
    let code = &[0x01, 0x30, 0x70, 0x47]; // adds r0, #1; bx lr
    let src = "#[no_mangle] fn f(mut x:u32)->u32 { let p=&mut x; *p=(*p).wrapping_add(1); x }";
    assert_eq!(raw(src, code), Status::Proved);
    assert!(matches!(raw(src, &[0x70, 0x47]), Status::Mismatch(_)));
    let src = r#"
        fn set(p: &mut u32) -> u32 { *p = 4; 5 }
        #[no_mangle] fn f(mut x: u32) -> u32 { set(&mut x) + x }
    "#;
    // set writes 4 before the right operand reads x.
    let nine = &[9, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, nine), Status::Proved);
    let reversed = src.replace("set(&mut x) + x", "x + set(&mut x)");
    assert!(matches!(raw(&reversed, nine), Status::Mismatch(_)));
    assert_eq!(raw(&reversed, &[5, 0x30, 0x70, 0x47]), Status::Proved);
}

fn thumb_fixture(file: &str, check: impl FnMut(&str, &str, &Image, &Report)) {
    thumb_fixture_target(file, "thumbv7em-none-eabi", check);
}

fn thumb_installed(target: &str) -> bool {
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        eprintln!("skipping rustc objects: install the {target} target");
        return false;
    }
    true
}

fn compile_thumb_object(target: &str, level: &str, source: &Path, path: &Path, extra: &[&str]) {
    let output = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--target",
            target,
            "--emit=obj",
            "-C",
            &format!("opt-level={level}"),
        ])
        .args(extra)
        .arg(source)
        .arg("-o")
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn thumb_fixture_target(file: &str, target: &str, check: impl FnMut(&str, &str, &Image, &Report)) {
    thumb_levels(file, target, &["2", "s"], check)
}

fn thumb_levels(file: &str, target: &str, levels: &[&str], mut check: impl FnMut(&str, &str, &Image, &Report)) {
    thumb_objects(file, target, levels, |level, src, _, image, report| {
        check(level, src, image, report)
    });
}

// Linking must use the same object we verified, including its unique
// name and optimization level, before it is overwritten or removed.
fn thumb_objects(file: &str, target: &str, levels: &[&str], mut check: impl FnMut(&str, &str, &Path, &Image, &Report)) {
    if !thumb_installed(target) {
        return;
    }
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(file);
    // Two test processes can compile the same fixture concurrently.
    // rustc also derives temporary codegen filenames from this stem.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{}-{id}-{file}", std::process::id()))
        .with_extension("o");
    // Mutations can match a complete line. Normalize CRLF as rustc does.
    let src = std::fs::read_to_string(&source).unwrap().replace("\r\n", "\n");
    let p = cverif::rust::parse_text(file, &src).unwrap();
    for &level in levels {
        compile_thumb_object(target, level, &source, &path, &[]);
        let image = Image::from_elf(&std::fs::read(&path).unwrap()).unwrap();
        let r = verify(&p, &image, &Options::default());
        check(level, &src, &path, &image, &r);
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn thumb_raw_numeric_arrays_and_borrowed_temporaries() {
    thumb_fixture("rust_array_pointers.rs", |level, src, image, report| {
        assert_eq!(report.funcs.len(), 11, "{:?}", report.absent);
        let bad = report
            .funcs
            .iter()
            .filter(|f| f.status != Status::Proved)
            .map(|f| (&f.name, &f.status))
            .collect::<Vec<_>>();
        assert!(bad.is_empty(), "{level}: {bad:?}");
        let changed = src
            .replace("bytes[1]", "bytes[0]")
            .replace("bytes[6]", "bytes[5]")
            .replace("to_be_bytes()", "to_le_bytes()")
            .replace("p.add(1)", "p.add(0)")
            .replace("wrapping_add(3)", "wrapping_add(4)");
        let p = cverif::rust::parse_text("rust_array_pointers.rs", &changed).unwrap();
        let r = verify(&p, image, &Options::default());
        for name in ["big", "little", "write", "words", "once"] {
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{level}: {f:?}");
        }
    });
}

#[test]
fn raw_array_operations_require_supported_element_validity_and_alignment() {
    for ty in ["[bool;4]", "[char;2]", "[u16;0]", "[u8;16385]"] {
        let src = format!("#[no_mangle] fn f(p:*const {ty})->u32 {{ 0 }}");
        assert!(
            matches!(raw(&src, &[0, 0x20, 0x70, 0x47]), Status::Unsupported(_)),
            "{ty}"
        );
    }
    for body in [
        "unsafe { u32::from_ne_bytes(p.read_unaligned()) }",
        "unsafe { u32::from_ne_bytes(p.read_volatile()) }",
        "let ptr = &42u32; *ptr",
    ] {
        let src = format!("#[no_mangle] fn f(p:*const [u8;4])->u32 {{ {body} }}");
        assert!(
            matches!(raw(&src, &[0, 0x20, 0x70, 0x47]), Status::Unsupported(_)),
            "{body}"
        );
    }
}

#[test]
fn thumb_wide_pointer_transfers() {
    let file = "rust_wide_transfers.rs";
    let cases = &[
        ("replace", "p.replace(x)", "p.replace(x ^ (1u128 << 120))"),
        ("old_high", ">> 64", ">> 63"),
        ("replace_ref", "mem::replace(p, x)", "mem::replace(p, x ^ 1)"),
        // Reversing ptr::swap differs only when the values partly overlap.
        ("exchange", "p.swap(q)", "q.swap(p)"),
        ("exchange_ref", "core::mem::swap(p, q)", "*p = *q"),
        (
            "separate",
            "swap_nonoverlapping(p, q, 1)",
            "swap_nonoverlapping(p, q, 0)",
        ),
        ("fill", "write_bytes(x, 1)", "write_bytes(x, 0)"),
        (
            "copy",
            "ptr::copy(q, p, 1);",
            "ptr::copy(q, p, 1); *p ^= (p.addr().wrapping_sub(q.addr()) == 8) as u128;",
        ),
        (
            "distinct",
            "copy_to_nonoverlapping(p, 1)",
            "copy_to_nonoverlapping(p, 0)",
        ),
        ("shift", "p.add(1)", "p.add(0)"),
        ("once", "n += 1; 0", "n += 2; 0"),
        (
            "address",
            "ptr::addr_of!(*p).addr()",
            "ptr::addr_of!(*p).addr() ^ (p.is_null() as usize)",
        ),
        (
            "raw_mut",
            "(&raw mut *p).addr()",
            "(&raw mut *p).addr() ^ (p.addr() & 1)",
        ),
        ("null", "== p", "!= p"),
        ("make", "::<i128>(n)", "::<i128>(n ^ 4)"),
    ];
    thumb_objects(
        file,
        "thumbv7em-none-eabi",
        &["2", "s"],
        |level, src, obj, image, report| {
            if image.externals.values().any(|name| name.starts_with("__aeabi_mem")) {
                // At -Os LLVM can call __aeabi_memmove8 even for one u128.
                assert!(
                    report
                        .funcs
                        .iter()
                        .any(|f| matches!(&f.status, Status::Unsupported(why) if why.contains("__aeabi_mem")))
                );
                if let Some(why) = toolchain::arm_link_missing() {
                    eprintln!("skipping linked transfers: {why}");
                    return;
                }
                let linked = Image::from_elf(&minilib::read(obj)).unwrap();
                let program = cverif::rust::parse_text(file, src).unwrap();
                let r = verify(&program, &linked, &Options::default());
                check_thumb_mutants(file, cases, level, src, &linked, &r);
            } else {
                check_thumb_mutants(file, cases, level, src, image, report);
            }
        },
    );
}

#[test]
fn thumb_pointer_addresses_and_alignment() {
    for target in ["thumbv6m-none-eabi", "thumbv7em-none-eabi"] {
        thumb_fixture_target("rust_pointer_addresses.rs", target, |level, src, image, report| {
            let mutations = [
                ("tag & 3", "tag & 1"),
                ("n.wrapping_add(bytes)", "n.wrapping_sub(bytes)"),
                ("n.wrapping_add(3)", "n.wrapping_add(2)"),
                ("n.wrapping_mul(3)", "n.wrapping_mul(5)"),
                ("align_offset(16)", "align_offset(8)"),
                ("align_offset(64)", "align_offset(32)"),
                ("align_offset(32)", "align_offset(4)"),
                ("align_offset(8)", "align_offset(16)"),
                ("align_offset(4)", "align_offset(2)"),
                ("align_offset(a)", "align_offset(1)"),
                ("addr_of!(p[2])", "addr_of!(p[0])"),
                ("raw!(p[3])", "raw!(p[1])"),
                ("addr_of!(*p.wrapping_add(n))", "addr_of!(*p.wrapping_sub(n))"),
                ("n.wrapping_mul(7)", "n.wrapping_mul(9)"),
                ("i.wrapping_add(11)", "i.wrapping_add(10)"),
                ("addr | 12", "addr | 4"),
            ];
            assert_eq!(report.funcs.len(), mutations.len(), "{:?}", report.absent);
            for f in &report.funcs {
                assert_eq!(f.status, Status::Proved, "{target} {level}: {f:?}");
            }
            // Apply one independent change per function to the original text.
            let changed = src
                .lines()
                .map(|line| {
                    mutations
                        .iter()
                        .find(|(old, _)| line.contains(old))
                        .map_or_else(|| line.to_owned(), |(old, new)| line.replace(old, new))
                })
                .collect::<Vec<_>>()
                .join("\n");
            let p = cverif::rust::parse_text("rust_pointer_addresses.rs", &changed).unwrap();
            let r = verify(&p, image, &Options::default());
            assert_eq!(r.funcs.len(), mutations.len());
            for f in r.funcs {
                assert!(matches!(f.status, Status::Mismatch(_)), "{target} {level}: {f:?}");
            }
        });
    }
}

#[test]
fn pointer_address_operations_require_valid_arguments() {
    let ret = &[0x70, 0x47];
    for body in [
        "let _ = p.align_offset(0); p",
        "let _ = p.align_offset(3); p",
        "let _ = p.align_offset(n); p",
        "p.map_addr(|| n)",
        "p.map_addr(|x| x != 0)",
        "p.map_addr(|a| a, |a| a)",
        "core::ptr::addr_of!(p.read())",
        "core::ptr::addr_of!(*p, *p)",
    ] {
        let src = format!("#[no_mangle] fn f(p:*const u32,n:usize)->*const u32 {{ {body} }}");
        let status = raw(&src, ret);
        assert!(matches!(status, Status::Unsupported(_)), "{body}: {status:?}");
    }
    let src = "#[no_mangle] fn f(p:*const u32)->*const u32 { core::ptr::addr_of!(*p) }";
    assert_eq!(raw(src, ret), Status::Proved);
    let refused = cverif::rust::parse_text("input.rs", &format!("mod core {{}} {src}"))
        .err()
        .unwrap();
    assert!(
        refused.contains("'core::ptr::addr_of!' on line 1 may add items"),
        "{refused}"
    );
    let shadow = "use core::ptr::addr_of; macro_rules! addr_of { ($p:expr) => { core::ptr::null::<u32>() } }
        #[no_mangle] fn f(p:*const u32)->*const u32 { addr_of!(*p) }";
    assert!(matches!(raw(shadow, ret), Status::Mismatch(_)));
}

#[test]
fn raw_address_of_dereference_preserves_unaligned_and_null_pointers() {
    let ret = &[0x70, 0x47]; // bx lr
    for (ty, address) in [
        ("u32", "core::ptr::addr_of!(*p)"),
        ("u64", "&raw mut *p"),
        ("[u32;3]", "&raw const *p"),
        ("[u16;2]", "core::ptr::addr_of_mut!(*p)"),
    ] {
        let source = format!("#[no_mangle] fn f(p:*mut {ty})->usize {{ ({address}).addr() }}");
        assert_eq!(raw(&source, ret), Status::Proved, "{ty}");
        for mask in ["p.addr() & 1", "p.is_null() as usize"] {
            let changed = source.replace(".addr()", &format!(".addr() ^ ({mask})"));
            let status = raw(&changed, ret);
            assert!(matches!(status, Status::Mismatch(_)), "{ty}: {mask}: {status:?}");
        }
    }
    // Projecting a field or an array element also forms a raw pointer.
    for (ty, address, offset) in [
        ("Fields", "core::ptr::addr_of!((*p).b)", 8),
        ("[u32;3]", "&raw mut (*p)[1]", 4),
    ] {
        let code = &[offset, 0x30, 0x70, 0x47]; // adds r0, #offset; bx lr
        let source = format!(
            "#[repr(C)] struct Fields {{ a:u64, b:u32 }}
             #[no_mangle] unsafe fn f(p:*mut {ty})->usize {{ ({address}).addr() }}"
        );
        assert_eq!(raw(&source, code), Status::Proved, "{ty}");
        let changed = source.replace(".addr()", ".addr() ^ (p.addr() & 1)");
        let status = raw(&changed, code);
        assert!(matches!(status, Status::Mismatch(_)), "{ty}: {status:?}");
    }
    // Creating an ordinary reference still requires alignment.
    let borrow = "#[no_mangle] unsafe fn f(p:*const u32)->usize {
        let q = &*p; core::ptr::from_ref(q).addr() ^ (p.addr() & 1)
    }";
    assert_eq!(raw(borrow, ret), Status::Proved);
}

#[test]
fn fixed_array_reference_cannot_wrap_but_a_raw_pointer_can() {
    let code = &[1, 0x20, 0x70, 0x47]; // movs r0, #1; bx lr
    let src = "#[no_mangle] fn f(a:&[u32;3])->bool {
        let p=a.as_ptr().addr(); p!=0 && p.wrapping_add(12)>p
    }";
    assert_eq!(raw(src, code), Status::Proved);
    assert_eq!(raw(&src.replace("&[", "&mut ["), code), Status::Proved);
    assert!(matches!(raw(&src.replace("12", "16"), code), Status::Mismatch(_)));
    let ptr = src.replace("&[", "*const [").replace("a.as_ptr()", "a");
    assert!(matches!(raw(&ptr, code), Status::Mismatch(_)));
    assert!(matches!(raw(&ptr.replace("p!=0 && ", ""), code), Status::Mismatch(_)));
    assert!(matches!(
        raw(&ptr.replace(" && p.wrapping_add(12)>p", ""), code),
        Status::Mismatch(_)
    ));
}

#[test]
fn raw_array_copy_requires_two_complete_objects() {
    // ldmia r1!, {r2,r3}; stmia r0!, {r2,r3}; movs r0,#1; bx lr
    let copy = &[0x0c, 0xc9, 0x0c, 0xc0, 1, 0x20, 0x70, 0x47];
    for pointer in ["src", "dst"] {
        let src = format!(
            "#[no_mangle] unsafe fn f(dst:*mut [u32;2], src:*const [u32;2])->bool {{
                *dst = *src;
                let a = {pointer}.addr();
                a.wrapping_add(8) > a
            }}"
        );
        assert_eq!(raw(&src, copy), Status::Proved, "{pointer}");
        assert!(matches!(
            raw(&src.replace("add(8)", "add(12)"), copy),
            Status::Mismatch(_)
        ));
        // Merely forming the pointer imposes no such obligation.
        let no_copy = src.replace("*dst = *src;", "");
        assert!(matches!(raw(&no_copy, &copy[4..]), Status::Mismatch(_)));
    }
}

#[test]
fn outlined_slice_copy_requires_the_helper_body() {
    let src = "#[no_mangle] fn f(a:&mut [u32;2]) { a.copy_within(0..1, 1); }";
    let status = |image: &Image| {
        memory_report(src, image)
            .funcs
            .into_iter()
            .find(|f| f.name == "f")
            .unwrap()
            .status
    };
    for symbol in [
        "_ZN4core5slice29_$LT$impl$u20$$u5b$T$u5d$$GT$11copy_within17h8dfbc86555405703E",
        "_RINvMNtCsaFjvQsOnSLx_4core5sliceSm11copy_withinINtNtNtB5_3ops5range5RangejEEC3app",
        "_RNvNtCs1TB6rWNpcUQ_17compiler_builtins3mem7memmove",
    ] {
        // push {r4,lr}; bl 0x1008; pop {r4,pc}
        let mut code = vec![0x10, 0xb5, 0x00, 0xf0, 0x01, 0xf8, 0x10, 0xbd];
        let mut missing = Image::from_raw(&code, 0x1000, "00001000 T f\n").unwrap();
        missing.externals.insert(0x1008, symbol.into());
        assert!(matches!(status(&missing), Status::Unsupported(why) if why.contains(symbol)));
        let names = format!("00001000 T f\n00001008 t {symbol}\n");
        // ldr r1, [r0]; str r1, [r0, #4]; bx lr
        code.extend([0x01, 0x68, 0x41, 0x60, 0x70, 0x47]);
        let linked = Image::from_raw(&code, 0x1000, &names).unwrap();
        assert_eq!(status(&linked), Status::Proved);
        code[10] = 0x01; // Store back to the original address.
        let wrong = Image::from_raw(&code, 0x1000, &names).unwrap();
        assert!(matches!(status(&wrong), Status::Mismatch(_)));
    }
}

#[test]
fn thumb_references_and_arrays() {
    thumb_fixture("rust_memory.rs", |level, src, image, original| {
        let names = [
            "increment",
            "local",
            "weighted",
            "select",
            "guarded",
            "set",
            "update",
            "nbytes",
            "first",
            "lookup",
            "change",
            "paired",
            "pass",
            "scratch",
            "fill",
            "inline_array",
            "literals",
            "packed",
            "pair_words",
            "two_words",
            "evaluate_once",
            "evaluate_empty",
            "literal_slice",
            "xor_four",
            "update_items",
            "copied",
            "by_value",
            "mutable_array",
            "mutable_index",
            "xor_indices",
            "xor_few",
            "change_few",
            "reference_loop",
            "numbered_backwards",
            "backwards_numbered",
            "backward_stores",
            "window",
            "reversed_slice",
            "large_counts",
            "count_effects",
            "string_bytes",
            "inferred_slice",
            "inferred_mutable",
            "inferred_arguments",
            "inferred_copy",
            "inferred_empty",
            "inferred_return",
            "zipped_backwards",
            "zipped_windows",
            "zipped_update",
            "zipped_slices",
            "zipped_effects",
            "stepped_words",
            "stepped_numbering",
            "stepped_stores",
            "stepped_slice",
            "stepped_large",
            "chunk_tails",
            "reverse_chunks",
            "exact_groups",
            "chunk_updates",
            "reverse_chunk_updates",
            "exact_updates",
            "windows_of_three",
            "windows_slice",
            "wide_groups",
            "inferred_table",
            "offset",
            "suffix",
            "segment",
            "closed",
            "entire",
            "empty_tail",
            "immediate",
            "chained",
            "side_effect",
            "iterate_middle",
            "halves",
            "divide",
            "partition",
            "split_field",
            "end_parts",
            "side_split",
            "copy_pair",
            "clone_pair",
            "copy_halves",
            "overlap_left",
            "overlap_closed",
            "exchange",
            "reverse_words",
            "exchange_halves",
            "fill_words",
            "fill_bytes",
            "copy_prefix",
            "local_shift",
            "change_slice",
            "fill_short",
            "get_word",
            "get_byte",
            "head",
            "tail",
            "change_one",
            "head_mut",
            "tail_mut",
            "safe_unwrap",
            "item_or_other",
            "presence",
            "no_item",
            "raw_read",
            "raw_write",
            "signed_offset",
            "backward",
            "cast_read",
            "cast_write",
            "null_read",
            "read_register",
            "write_register",
            "read_twice",
            "write_twice",
            "update_register",
            "fixed_read",
            "byte_extract",
            "raw_address",
            "raw_copy",
            "raw_move",
            "raw_fill",
            "raw_swap",
            "raw_replace",
            "swap_references",
            "replace_reference",
            "copy_to",
            "copy_from",
            "set_bytes",
            "replace_pointer",
            "swap_pointer",
            "wrap_words",
            "wrap_negative",
            "wrap_bytes",
            "aligned",
            "earlier",
            "same_word",
            "change_address",
            "word_distance",
            "byte_distance",
            "forward_distance",
            "forward_bytes",
            "address_equal",
            "read_address",
            "write_device",
        ];
        for f in &original.funcs {
            if f.status != Status::Proved {
                eprintln!("{}: {:?}", f.name, f.status);
            }
        }
        for name in names {
            let f = original
                .funcs
                .iter()
                .find(|f| f.name == name)
                .unwrap_or_else(|| panic!("{name}: {:?}", original.absent));
            assert_eq!(f.status, Status::Proved, "{name} at {level}");
            if matches!(name, "packed" | "pair_words" | "two_words") {
                assert!(f.assumes.iter().any(|s| s.contains("aggregate layout")), "{name}");
            }
            if matches!(name, "first" | "lookup" | "paired" | "nbytes" | "change") {
                assert!(
                    f.assumes
                        .iter()
                        .any(|s| s.contains("slice arguments") && s.contains("isize::MAX")),
                    "{name}"
                );
            }
        }
        // Keep the object fixed. A changed item, enumeration index or store
        // must each be observable in the result.
        let altered = src
            .replace("a.iter().enumerate().rev()", "a.iter().rev().enumerate()")
            .replace("rev().cloned().enumerate()", "cloned().enumerate().rev()")
            .replace("iter_mut().rev().skip(1)", "iter_mut().rev().skip(2)")
            .replace("skip(first).take(count)", "take(count).skip(first)")
            .replace("rev().enumerate().skip(1)", "rev().skip(1).enumerate()")
            .replace("skip(1).take(usize::MAX)", "skip(1).take(1)")
            .replace("take(0).take(bump_count(&mut n))", "take(0).take(1)")
            .replace("bytes().take(3).rev()", "bytes().take(3)")
            .replace("i >= words.len()", "i > words.len()")
            .replace("9, 42, 123", "9, 41, 123")
            .replace("&mut [0xff; 3]", "&mut [0xfe; 3]")
            .replace("weighted(&[1, 11, 21, 31])", "weighted(&[1, 11, 21, 30])")
            .replace("120, 125, 130", "120, 125, 131")
            .replace("&[bump(&mut x); 0]", "&[0; 0]")
            .replace("41, 42, 43, 44", "41, 42, 43, 45")
            .replace("a.iter().zip(b).rev()", "a.iter().rev().zip(b.iter().rev())")
            .replace("skip(1).zip(b.iter().rev())", "skip(1).zip(b.iter())")
            .replace("word.rotate_left(11)", "word.rotate_left(10)")
            .replace("zip(b.iter().copied()).take(3)", "zip(b.iter().copied()).take(2)")
            .replace("zip(b.iter().take(bump_count(&mut n)))", "zip(b.iter().take(2))")
            .replace("step_by(2).rev()", "rev().step_by(2)")
            .replace("enumerate().skip(1).step_by(2)", "enumerate().skip(2).step_by(2)")
            .replace("iter_mut().enumerate().step_by(2)", "iter_mut().enumerate().step_by(3)")
            .replace("copied().step_by(2).take(3)", "copied().step_by(3).take(3)")
            .replace("a.iter().step_by(usize::MAX)", "a.iter().rev().step_by(usize::MAX)")
            .replace("a.chunks(2)", "a.chunks(3)")
            .replace("rchunks(2).enumerate().rev()", "chunks(2).enumerate()")
            .replace("x.rotate_left(5) ^ left[1]", "x.rotate_left(5) ^ left[0]")
            .replace("chunk[0] ^= v", "chunk[0] ^= !v")
            .replace("a.rchunks_mut(3)", "a.chunks_mut(3)")
            .replace("chunk.swap(0, 1)", "chunk.swap(0, 0)")
            .replace("a.windows(3).rev()", "a.windows(3)")
            .replace("a.windows(2).take(3)", "a.windows(2).take(2)")
            .replace("a.windows(usize::MAX)", "a.windows(3)")
            .replace("total ^= word", "total ^= word ^ 1")
            .replace("x ^= word ^ (i as u32)", "x ^= word ^ (i as u32 + 1)")
            .replace("*word ^= value", "*word ^= !value")
            .replace("a[1..4][1..=2][1]", "a[1..4][1..=2][0]")
            .replace("l[1] = (x as u16) ^ r[0]", "l[1] = (x as u16) ^ r[1]")
            .replace("copy_within(0..2, 1)", "copy_within(0..1, 1)")
            .replace("r.swap_with_slice(l)", "r.copy_from_slice(l)")
            .replace("a.swap(i, j)", "a.swap(i, i)")
            .replace("a.fill(v as u8)", "a.fill(!v as u8)")
            .replace("a[..2].copy_from_slice(&b[1..3])", "a[..2].copy_from_slice(&b[0..2])")
            .replace("a.get(i).copied().unwrap_or(7)", "a.get(i).copied().unwrap_or(6)")
            .replace("a.first_mut()", "a.last_mut()")
            .replace("a.last().cloned()", "a.first().cloned()")
            .replace("p.sub(2).read()", "p.sub(1).read()")
            .replace(
                "p.cast::<u32>().read_unaligned()",
                "p.cast::<u16>().read_unaligned() as u32",
            )
            .replace("p.write_volatile(v ^ 1)", "p.write_volatile(v ^ 2)")
            .replace("p.wrapping_add(n)", "p.wrapping_sub(n)")
            .replace("wrapping_byte_offset(-4)", "wrapping_byte_offset(-3)")
            .replace("q.offset_from(p)", "p.offset_from(q)")
            .replace("q.offset_from_unsigned(p)", "q.byte_offset_from_unsigned(p)")
            .replace("p < q", "p <= q")
            .replace("p.replace(99)", "p.replace(100)")
            .replace("p.write_bytes(0xa5, 2)", "p.write_bytes(0x5a, 2)")
            .replace("core::ptr::copy(p, p.add(1), 2)", "core::ptr::copy(p, p.add(1), 1)");
        let p = cverif::rust::parse_text("rust_memory.rs", &altered).unwrap();
        let r = verify(&p, image, &Options::default());
        let table = r.funcs.iter().find(|f| f.name == "inferred_table").unwrap();
        assert!(matches!(table.status, Status::Unsupported(_)), "{table:?}");
        for name in [
            "by_value",
            "numbered_backwards",
            "backwards_numbered",
            "backward_stores",
            "window",
            "reversed_slice",
            "large_counts",
            "count_effects",
            "string_bytes",
            "inferred_slice",
            "inferred_mutable",
            "inferred_arguments",
            "inferred_copy",
            "inferred_empty",
            "inferred_return",
            "zipped_backwards",
            "zipped_windows",
            "zipped_update",
            "zipped_slices",
            "zipped_effects",
            "stepped_words",
            "stepped_numbering",
            "stepped_stores",
            "stepped_slice",
            "stepped_large",
            "chunk_tails",
            "reverse_chunks",
            "exact_groups",
            "chunk_updates",
            "reverse_chunk_updates",
            "exact_updates",
            "windows_of_three",
            "windows_slice",
            "wide_groups",
            "xor_indices",
            "change_few",
            "chained",
            "partition",
            "exchange_halves",
            "exchange",
            "fill_bytes",
            "copy_prefix",
            "get_word",
            "head_mut",
            "tail",
            "backward",
            "cast_read",
            "update_register",
            "replace_pointer",
            "set_bytes",
            "raw_move",
            "wrap_words",
            "wrap_bytes",
            "word_distance",
            "forward_distance",
            "earlier",
        ] {
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(
                matches!(f.status, Status::Mismatch(_)),
                "{name} at {level}: {:?}",
                f.status
            );
        }
        // Rust 1.95 at -Os can leave the move unresolved. The linked
        // test below checks the original and mutated copy in that case.
        if image.externals.values().any(|name| name == "__aeabi_memmove4") {
            assert!(
                matches!(slice_status(original, "overlap_right"), Status::Unsupported(why) if why.contains("__aeabi_memmove4"))
            );
        } else {
            assert_eq!(slice_status(original, "overlap_right"), Status::Proved);
            assert!(matches!(slice_status(&r, "overlap_right"), Status::Mismatch(_)));
        }
    });
}

fn slice_status(report: &Report, name: &str) -> Status {
    report.funcs.iter().find(|f| f.name == name).unwrap().status.clone()
}

#[test]
fn thumb_size_optimized_slice_helpers() {
    let file = "rust_memory.rs";
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(file);
    let src = std::fs::read_to_string(&path).unwrap();
    let changed = src
        .replace("copy_within(0..2, 1)", "copy_within(0..1, 1)")
        .replace("r.swap_with_slice(l)", "r.copy_from_slice(l)");
    let source = cverif::rust::parse_text(file, &src).unwrap();
    let mutant = cverif::rust::parse_text(file, &changed).unwrap();
    let mut opts = Options::default();
    opts.only.extend(["overlap_right".into(), "exchange_halves".into()]);
    for target in ["thumbv7em-none-eabi", "thumbv6m-none-eabi"] {
        if !thumb_installed(target) {
            continue;
        }
        let object = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("slice-{target}.o"));
        for level in ["s", "z"] {
            // Preserve the object code, including helpers that rustc would
            // otherwise inline away when building a small standalone binary.
            compile_thumb_object(target, level, &path, &object, &[]);
            let flags = [
                "-Clink-arg=--entry=overlap_right",
                "-Clink-arg=-uexchange_halves",
                &format!("-Clink-arg={}", object.display()),
            ];
            let (_, mut linked) = linked_runtime(target, "rust_runtime.rs", &flags).unwrap();
            let proven = verify(&source, &linked, &opts);
            let wrong = verify(&mutant, &linked, &opts);
            for name in &opts.only {
                assert_eq!(slice_status(&proven, name), Status::Proved, "{target} -O{level} {name}");
                assert!(
                    matches!(slice_status(&wrong, name), Status::Mismatch(_)),
                    "{target} -O{level} {name}"
                );
            }
            // A short copy may be completely inline. If a runtime move
            // remains, return immediately from its body and check again.
            let Some(body) = linked
                .symbols
                .iter()
                .find(|s| s.name.ends_with("17compiler_builtins3mem7memmove"))
                .or_else(|| linked.func("__aeabi_memmove4"))
            else {
                continue;
            };
            let entry = body.addr;
            let seg = linked
                .segments
                .iter_mut()
                .find(|s| s.addr <= entry && entry - s.addr < s.data.len() as u32)
                .unwrap();
            let at = (entry - seg.addr) as usize;
            seg.data[at..at + 2].copy_from_slice(&0x4770u16.to_le_bytes());
            assert_ne!(
                slice_status(&verify(&source, &linked, &opts), "overlap_right"),
                Status::Proved
            );
        }
    }
}

#[test]
fn slices_keep_the_length_as_a_second_input() {
    // mov r0, r1; bx lr
    let length = "#[no_mangle] fn f(a:&[u8])->usize { a.len() }";
    assert_eq!(raw(length, &[0x08, 0x46, 0x70, 0x47]), Status::Proved);
    assert!(matches!(raw(length, &[0x70, 0x47]), Status::Mismatch(_)));
    // ldr r0, [r0]; bx lr. For an empty slice the source would panic.
    let source = "#[no_mangle] fn f(a:&[u32])->u32 { a[0] }";
    let status = raw(source, &[0, 0x68, 0x70, 0x47]);
    assert!(matches!(status, Status::Unsupported(_)), "{status:?}");
    let test = "#[no_mangle] fn f(a:&[u32],b:&[u32])->u32 { if !a.is_empty() { b[0] } else { 0 } }";
    let status = raw(test, &[0, 0x68, 0x70, 0x47]);
    assert!(matches!(status, Status::Unsupported(_)), "{status:?}");
}

#[test]
fn standard_trait_paths_must_be_unshadowed() {
    let src = "#[no_mangle] fn f(a:&[u16; 4])->usize { a.len() }";
    let code = &[4, 0x20, 0x70, 0x47];
    for root in ["core", "std"] {
        let imports = format!("use {root}::{{fmt::Debug, hash::Hash, convert::{{TryInto, TryFrom as T}}}};");
        assert_eq!(raw(&format!("{imports} {src}"), code), Status::Proved);
        assert_eq!(raw(&format!("mod nested {{ {imports} {src} }}"), code), Status::Proved);
        for prefix in [
            format!("mod {root} {{}}"),
            format!("use external as {root};"),
            format!("extern crate external as r#{root};"),
            format!("extern crate r#external as {root};"),
        ] {
            let shadowed = format!("{prefix} {imports} {src}");
            assert!(matches!(raw(&shadowed, code), Status::Unsupported(_)), "{shadowed}");
        }
        for path in ["convert::Unknown", "fmt::Other", "hash::Trait"] {
            let unknown = format!("use {root}::{path}; {src}");
            assert!(matches!(raw(&unknown, code), Status::Unsupported(_)), "{unknown}");
        }
        let suffix = format!("use external::{root}::convert::TryInto; {src}");
        assert!(matches!(raw(&suffix, code), Status::Unsupported(_)), "{suffix}");
    }
}

#[test]
fn user_traits_can_shadow_array_methods() {
    let f = "#[no_mangle] fn f(a:&[u16; 4])->usize { a.len() }";
    let code = &[4, 0x20, 0x70, 0x47]; // movs r0, #4; bx lr
    assert_eq!(raw(f, code), Status::Proved);
    let source =
        format!("trait T {{ fn len(self) -> usize; }} impl T for &[u16; 4] {{ fn len(self) -> usize {{ 19 }} }} {f}");
    assert!(matches!(raw(&source, code), Status::Unsupported(_)));
    for prefix in [
        "use crate::traits::T;",
        "use crate::traits::T as _;",
        "use core::ptr::{read_volatile, Unknown};",
        "use external::core::ptr::read_volatile;",
        "use crate::other as core; use core::ptr::read_volatile;",
        "trait T: AnotherTrait { fn other(&self); }",
        "mod m { pub trait A: Unknown {} } trait T: m::A {}",
        "mod m { pub trait A: B {} pub trait B: A {} } trait T: m::A {}",
        "trait T { #[cfg(maybe)] fn other(&self); }",
        "trait T: Copy { #[inline] fn len(self) -> usize { 99 } }",
        "trait T { fn r#len(self) -> usize; }",
        "trait T { fn len(self) -> usize { 99 } }",
        "fn ignored() { trait T { fn len(self) -> usize; } }",
    ] {
        let source = format!("{prefix} {f}");
        assert!(matches!(raw(&source, code), Status::Unsupported(_)), "{prefix}");
    }
    // A macro in a trait is not read, and neither is the crate.
    let refused = cverif::rust::parse_text("input.rs", &format!("trait T {{ unknown!(); }} {f}"))
        .err()
        .unwrap();
    assert!(refused.contains("'unknown!' on line 1 may add items"), "{refused}");
    for prefix in [
        "mod sibling { use crate::traits::T; }",
        "mod sibling { use crate::traits::T as _; }",
        "mod sibling { trait T: Parent { fn other(&self); } }",
        "use core::mem as m; use m::size_of;",
        "trait T { fn other(&self) -> usize; }",
        "trait T<X> { fn other(&self) -> X; }",
        "trait T: Copy { #[inline] fn other(&self) { assert!(true); } }",
        "mod m { pub trait A: B {} pub trait B: Copy {} } trait T: m::A {}",
        "use core::{hash::Hash,fmt::Debug}; trait T: Clone + Copy + Hash + Debug {}",
    ] {
        let source = format!("{prefix} {f}");
        assert_eq!(raw(&source, code), Status::Proved, "{prefix}");
    }
}

#[test]
fn imports_affect_pointer_methods_in_their_own_module() {
    // strb r1, [r0]; bx lr
    let store = &[1, 0x70, 0x70, 0x47];
    let f = "#[no_mangle] unsafe fn f(p:*mut u8, x:u8) { p.add(0).write(x); }";
    for import in ["use unrelated::T;", "use unrelated::T as _;"] {
        let src = format!("{import} mod nested {{ {f} }}");
        assert_eq!(raw(&src, store), Status::Proved);
        assert!(matches!(raw(&src, &[0x70, 0x47]), Status::Mismatch(_)));
        let src = format!("mod nested {{ {import} {f} }}");
        assert!(matches!(raw(&src, store), Status::Unsupported(_)));
    }
}

#[test]
fn array_copies_have_distinct_storage() {
    let source = "#[no_mangle] fn f(x:u32)->u32 { let mut a = [x; 4]; let b = a; a[2] = 0; b[2] }";
    assert_eq!(raw(source, &[0x70, 0x47]), Status::Proved);
    assert!(matches!(raw(source, &[0, 0x20, 0x70, 0x47]), Status::Mismatch(_)));
    let large = "#[no_mangle] fn f(x:u32)->u32 { let a = [x; 0xffff_ffff]; a[2] }";
    assert!(matches!(raw(large, &[0x70, 0x47]), Status::Unsupported(_)));
}

#[test]
fn iterator_step_is_separate_from_item_binding() {
    let source = r#"#[no_mangle] fn f(x:u32)->u32 {
        let mut value = 0u32;
        for (mut i, &word) in [2u32, x, 8].iter().enumerate() {
            if i == 0 { continue; }
            if i == 2 { break; }
            i = 0;
            value ^= word ^ (i as u32);
        }
        value
    }"#;
    assert_eq!(raw(source, &[0x70, 0x47]), Status::Proved);
    assert!(matches!(raw(source, &[1, 0x30, 0x70, 0x47]), Status::Mismatch(_)));
    let source = format!("use crate::other::Trait; {source}");
    assert!(matches!(raw(&source, &[0x70, 0x47]), Status::Unsupported(_)));
}

#[test]
fn slice_bounds_must_hold_even_for_an_unused_or_empty_slice() {
    let code = &[0, 0x20, 0x70, 0x47]; // movs r0, #0; bx lr
    let test = |range: &str| {
        raw(
            &format!("#[no_mangle] fn f(a:&[u32;4], i:usize)->usize {{ let _=&a[{range}]; 0 }}"),
            code,
        )
    };
    for valid in ["..", "4..", "4..4", "0..4", "3..=2", "..=3", "1..=3"] {
        assert_eq!(test(valid), Status::Proved, "{valid}");
    }
    for invalid in ["..=usize::MAX", "..=4", "5..", "4..3", "4..=2", "i..i", "0..i", "..=i"] {
        let status = test(invalid);
        assert!(matches!(status, Status::Unsupported(_)), "{invalid}: {status:?}");
    }
    let src = "#[no_mangle] fn f(a:&[u32;4])->u32 { let b=&a[1..2]; b[1] }";
    assert!(matches!(raw(src, code), Status::Unsupported(_)));
}

#[test]
fn split_point_can_equal_the_length() {
    let zero = &[0, 0x20, 0x70, 0x47];
    let src = "#[no_mangle] fn f(a:&[u32],i:usize)->usize { let (_, b)=a.split_at(a.len()); b.len() }";
    assert_eq!(raw(src, zero), Status::Proved);
    let unchecked = src.replace("a.len()", "i");
    assert!(matches!(raw(&unchecked, zero), Status::Unsupported(_)));
    let read = src.replace("b.len()", "b[0] as usize");
    assert!(matches!(raw(&read, zero), Status::Unsupported(_)));
}

#[test]
fn slice_writes_require_all_bounds() {
    let test = |body: &str| {
        let src = format!("#[no_mangle] fn f(a:&mut [u32;4], i:usize) {{ {body} }}");
        raw(&src, &[0x70, 0x47])
    };
    for stmt in [
        "a.copy_within(.., 0);",
        "a.copy_within(4.., 4);",
        "a.swap(3, 3);",
        "a.rotate_left(0);",
        "a.rotate_right(4);",
        "a[2..2].rotate_left(0);",
        "a[..0].fill(3);",
    ] {
        assert_eq!(test(stmt), Status::Proved, "{stmt}");
    }
    for stmt in [
        "a.swap(0, i);",
        "a.rotate_left(5);",
        "a.rotate_right(i);",
        "a[2..2].rotate_right(1);",
        "a.copy_within(..2, 3);",
        "a.copy_within(..2, usize::MAX);",
        "a.copy_within(2..1, 1);",
        "a.copy_within(..=4, 0);",
        "a.copy_within(4.., 5);",
        "a.copy_from_slice(&[0u32;3]);",
        "a.swap_with_slice(&mut [0u32;3]);",
    ] {
        let status = test(stmt);
        assert!(matches!(status, Status::Unsupported(_)), "{stmt}: {status:?}");
    }
}

#[test]
fn slice_rotation_endpoints_and_helper_code() {
    let ret = &[0x70, 0x47];
    let src = "#[no_mangle] fn f(a:&mut [u16]) { a.rotate_left(a.len()); a.rotate_right(0); }";
    assert_eq!(raw(src, ret), Status::Proved);
    let unbounded = src.replace("a.rotate_left(a.len());", "if a.len()>1 { a.rotate_left(1); }");
    assert!(matches!(raw(&unbounded, ret), Status::Unsupported(_)));

    // A helper name permits execution of its code. It does not
    // establish that the two words really changed places.
    let src = "#[no_mangle] fn f(a:&mut [u32;2]) { a.rotate_left(1); }";
    let symbol = "_RNvMNtCs77lLW6x7EPN_4core5sliceSm11rotate_leftC3app";
    let mut code = vec![0x10, 0xb5, 0x00, 0xf0, 0x01, 0xf8, 0x10, 0xbd]; // push; bl 0x1008; pop
    let mut missing = Image::from_raw(&code, 0x1000, "00001000 T f\n").unwrap();
    missing.externals.insert(0x1008, symbol.into());
    assert!(matches!(
        slice_status(&memory_report(src, &missing), "f"),
        Status::Unsupported(_)
    ));
    let names = format!("00001000 T f\n00001008 t {symbol}\n");
    code.extend([0x01, 0x68, 0x42, 0x68, 0x02, 0x60, 0x41, 0x60, 0x70, 0x47]);
    let status = |code: &[u8]| {
        let image = Image::from_raw(code, 0x1000, &names).unwrap();
        slice_status(&memory_report(src, &image), "f")
    };
    assert_eq!(status(&code), Status::Proved);
    code[8..10].copy_from_slice(ret);
    assert!(matches!(status(&code), Status::Mismatch(_)));
}

#[test]
fn thumb_slice_rotations() {
    if let Some(why) = toolchain::arm_link_missing() {
        eprintln!("skipping linked Rust rotations: {why}");
        return;
    }
    let file = "rust_rotations.rs";
    let cases = &[
        ("bytes", "a.rotate_left(1)", "a.rotate_right(1)"),
        ("words", "w.rotate_right(1)", "w.rotate_right(2)"),
        ("middle", "[1..5]", "[2..6]"),
        ("wide", "w.rotate_left(2);", "w.rotate_left(2); w[1] ^= 1u128 << 120;"),
        ("doublewords", "a.rotate_left(3)", "a.rotate_right(3)"),
        ("short", "a.len() <= 5", "a.len() < 5"),
        ("bounded", "a.rotate_right(n)", "a.rotate_left(n)"),
        ("halves", "a.len() == 4", "a.len() == 3"),
        ("once", "wrapping_add(1)", "wrapping_add(5)"),
    ];
    for target in ["thumbv7em-none-eabi", "thumbv6m-none-eabi"] {
        thumb_objects(file, target, &["2", "z"], |level, src, obj, _, _| {
            let image = Image::from_elf(&minilib::read(obj)).unwrap();
            let report = memory_report(src, &image);
            check_thumb_mutants(file, cases, level, src, &image, &report);
            // One routine of core before Rust 1.101 (`ptr_rotate`), two since
            // (`ptr_rotate_dispatch`, `ptr_rotate_memmove`), where any is out of line.
            returning_helpers_are_noticed(file, cases, level, src, &image, "4core5slice6rotate");
        });
    }
}

#[test]
fn absence_is_a_value_until_unwrapped() {
    let src = "#[no_mangle] fn f(a:&[u32; 1])->u32 { a.get(usize::MAX).copied().unwrap_or(5) }";
    let five = &[5, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, five), Status::Proved);
    let empty = src.replace("[u32; 1]", "[u32; 0]").replace("get(usize::MAX)", "last()");
    assert_eq!(raw(&empty, five), Status::Proved);
    let panic = src.replace("unwrap_or(5)", "unwrap()");
    assert!(matches!(raw(&panic, five), Status::Unsupported(_)));
    let panic = "#[no_mangle] fn f(a:&[u32])->u32 { *a.first().unwrap() }";
    // The load agrees on every nonempty slice. The empty case can still panic.
    let status = raw(panic, &[0x00, 0x68, 0x70, 0x47]);
    assert!(matches!(status, Status::Unsupported(_)), "{status:?}");
}

#[test]
fn volatile_f32_accesses_preserve_word_width_order_and_nan_payloads() {
    let read = "#[no_mangle] unsafe fn f(p:*const f32)->u32 { p.read_volatile().to_bits() }";
    // ldr r0, [r0] versus ldrh r0, [r0]
    assert_eq!(raw(read, &[0, 0x68, 0x70, 0x47]), Status::Proved);
    assert!(matches!(raw(read, &[0, 0x88, 0x70, 0x47]), Status::Mismatch(_)));

    let pair = read.replace(
        "p.read_volatile().to_bits()",
        "core::ptr::read_volatile(p).to_bits() ^ p.add(1).read_volatile().to_bits()",
    );
    // Both orders give the same xor, but only one has the right events.
    assert_eq!(
        raw(&pair, &[1, 0x68, 0x40, 0x68, 0x48, 0x40, 0x70, 0x47]),
        Status::Proved
    );
    let reversed = raw(&pair, &[0x41, 0x68, 0, 0x68, 0x48, 0x40, 0x70, 0x47]);
    assert!(matches!(reversed, Status::Mismatch(_)), "{reversed:?}");

    let write = "#[no_mangle] unsafe fn f(p:*mut f32,b:u32) { core::ptr::write_volatile(p, f32::from_bits(b)); }";
    let store = &[1, 0x60, 0x70, 0x47]; // str r1, [r0]
    assert_eq!(raw(write, store), Status::Proved);
    let changed = write.replace(
        "from_bits(b)",
        "from_bits(if b == 0x7fc01234 { 0x7fc01235 } else { b })",
    );
    let status = raw(&changed, store);
    assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    let double = "#[no_mangle] unsafe fn f(p:*mut f64) { p.write_volatile(1.0); }";
    assert!(matches!(raw(double, store), Status::Unsupported(_)));
}

#[test]
fn volatile_accesses_are_observable() {
    let load = &[0, 0x68, 0x70, 0x47]; // ldr r0, [r0]; bx lr
    let store = &[1, 0x60, 0x70, 0x47]; // str r1, [r0]; bx lr
    let read = "#[no_mangle] unsafe fn f(p:*const u32)->u32 { p.read_volatile() }";
    let write = "#[no_mangle] unsafe fn f(p:*mut u32,x:u32) { p.write_volatile(x); }";
    assert_eq!(raw(read, load), Status::Proved);
    assert_eq!(raw(write, store), Status::Proved);
    let missing_read = read.replace("p.read_volatile()", "let _ = p.read_volatile(); p.read_volatile()");
    let missing_write = write.replace("p.write_volatile(x)", "p.write_volatile(0); p.write_volatile(x)");
    for status in [raw(&missing_read, load), raw(&missing_write, store)] {
        assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    }
    let order = read.replace("p.read_volatile()", "p.read_volatile() ^ p.read_volatile()");
    assert!(matches!(raw(&order, load), Status::Mismatch(_)));
    let twice = &[1, 0x68, 0, 0x68, 0x48, 0x40, 0x70, 0x47];
    assert_eq!(raw(&order, twice), Status::Proved);
    let local = "#[no_mangle] unsafe fn f(x:u32)->u32 { let p = &x as *const u32; p.read_volatile() }";
    assert!(matches!(raw(local, &[0x70, 0x47]), Status::Unsupported(_)));
    let zero = "#[no_mangle] unsafe fn f(x:u32) { let p = 0usize as *mut u32; p.write_volatile(x); }";
    assert_eq!(raw(zero, &[0, 0x21, 0x08, 0x60, 0x70, 0x47]), Status::Proved);
    assert!(matches!(raw(zero, &[0x70, 0x47]), Status::Mismatch(_)));
}

#[test]
fn core_memory_paths_and_aliases() {
    thumb_fixture("rust_core_memory.rs", |level, src, image, report| {
        for name in [
            "via_alias",
            "imported_slice",
            "imported_array",
            "imported_writer",
            "addressed",
            "via_slice",
            "via_mut_slice",
            "inner_copy",
            "object_layout",
            "bytes_in_slice",
            "element_alignment",
            "layout_prelude",
            "explicit_slice",
            "explicit_string",
            "fixed_view",
            "layout_once",
            "offset_constant",
            "offset_nested",
            "offset_borrow",
            "explicit_array_layout",
            "explicit_read",
            "same_address",
            "is_null",
            "from_ref",
        ] {
            let f = report.funcs.iter().find(|f| f.name == name).unwrap();
            assert_eq!(f.status, Status::Proved, "{name} at {level}");
            assert!(f.assumes.iter().any(|s| s.contains("standard core library")), "{name}");
        }
        // The std re-exports and a no_std crate explicitly aliasing
        // core as std must have the same semantics on this image.
        let std = src.replace("core::", "std::");
        for source in [
            std.clone(),
            std.replace("#![no_std]", "#![no_std] extern crate core as std;"),
        ] {
            let p = cverif::rust::parse_text("rust_core_memory.rs", &source).unwrap();
            let reexported = verify(&p, image, &Options::default());
            assert_eq!(reexported.funcs.len(), report.funcs.len());
            for f in &reexported.funcs {
                assert_eq!(f.status, Status::Proved, "{} at {level}", f.name);
                assert!(f.assumes.iter().any(|s| s.contains("std re-exports")), "{}", f.name);
            }
        }
        let altered = src
            .replace("x ^ 0x12", "x ^ 0x13")
            .replace("a[i]", "a[i] ^ 1")
            .replace("a[0] = v", "a[0] = !v")
            .replace("size_of::<()>()", "size_of::<u16>()")
            .replace("size_of_val::<[u32]>", "align_of_val::<[u32]>")
            .replace("size_of_val::<str>", "align_of_val::<str>")
            .replace("size_of_val::<[u16]>", "align_of_val::<[u16]>")
            .replace("n.wrapping_add(1)", "n.wrapping_add(2)")
            .replace("0.1.word", "0.1.byte")
            .replace("Header, 1.byte", "Header, 1.word")
            .replace("Pair, word", "Pair, byte")
            .replace("size_of::<[u16; 7]>", "size_of::<[u16; 8]>")
            .replace("core::mem::size_of_val(a)", "core::mem::align_of_val(a)")
            .replace("core::ptr::eq(x, y)", "core::ptr::eq(x, x)");
        let p = cverif::rust::parse_text("rust_core_memory.rs", &altered).unwrap();
        let r = verify(&p, image, &Options::default());
        for name in [
            "via_alias",
            "via_slice",
            "via_mut_slice",
            "layout_prelude",
            "explicit_slice",
            "explicit_string",
            "fixed_view",
            "layout_once",
            "offset_constant",
            "offset_nested",
            "offset_borrow",
            "explicit_array_layout",
            "bytes_in_slice",
            "same_address",
        ] {
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(
                matches!(f.status, Status::Mismatch(_)),
                "{name} at {level}: {:?}",
                f.status
            );
        }
    });
}

#[test]
fn do_not_interpret_shadowed_core_paths_as_intrinsics() {
    let code = &[0, 0x68, 0x70, 0x47]; // ldr r0, [r0]; bx lr
    let f = "#[no_mangle] unsafe fn f(p:*const u32)->u32 { core::ptr::read_volatile(p) }";
    let local = "mod core { pub mod ptr { pub unsafe fn read_volatile(p:*const u32)->u32 { 9 } } }";
    assert_eq!(raw(&format!("{local} {f}"), &[9, 0x20, 0x70, 0x47]), Status::Proved);
    assert!(matches!(raw(&format!("{local} {f}"), code), Status::Mismatch(_)));
    for src in [
        format!("extern crate other as core; {f}"),
        format!("use unknown::core; {f}"),
        f.replace("core::ptr", "external::core::ptr"),
    ] {
        let status = raw(&src, code);
        assert!(matches!(status, Status::Unsupported(_)), "{src}: {status:?}");
    }
}

#[test]
fn std_memory_reexports_require_unshadowed_paths() {
    let pair = "#[repr(C)] struct Pair { a:u8, b:u32 }";
    let code = &[4, 0x20, 0x70, 0x47];
    for value in [
        "std::mem::offset_of!(Pair,b)",
        "std::mem::size_of::<u32>()",
        "unsafe { std::mem::transmute::<f32,usize>(f32::from_bits(4)) }",
        "unsafe { *std::ptr::from_ref(&x) as usize }",
        "unsafe { std::slice::from_raw_parts(&x as *const u32,1)[0] as usize }",
    ] {
        let src = format!("{pair} #[no_mangle] fn f()->usize {{ let x = 4u32; {value} }}");
        assert_eq!(raw(&src, code), Status::Proved, "{src}");
        for wrong in [
            format!("mod std {{}} {src}"),
            format!("extern crate other as std; {src}"),
            format!("use other as std; {src}"),
            src.replace("std::", "external::std::"),
        ] {
            // A macro under another root is not read, and the crate with it.
            if value.contains('!') {
                let refused = cverif::rust::parse_text("input.rs", &wrong).err().unwrap();
                assert!(
                    refused.contains("offset_of!' on line 1 may add items"),
                    "{wrong}: {refused}"
                );
                continue;
            }
            assert!(matches!(raw(&wrong, code), Status::Unsupported(_)), "{wrong}");
        }
    }
}

#[test]
fn copy_with_overlap_preserves_the_original_source() {
    // Copy word zero, then word one. If dst == src + 1, the first store
    // overwrites the next source word before the load.
    let code = &[2, 0x68, 10, 0x60, 0x42, 0x68, 0x4a, 0x60, 0x70, 0x47];
    let src = "#[no_mangle] unsafe fn f(p:*const u32,q:*mut u32) { p.copy_to(q, 2); }";
    assert!(matches!(raw(src, code), Status::Mismatch(_)));
    let disjoint = src.replace("copy_to", "copy_to_nonoverlapping");
    assert_eq!(raw(&disjoint, code), Status::Proved);
}

#[test]
fn offsets_require_known_fields_and_unshadowed_paths() {
    let code = &[4, 0x20, 0x70, 0x47];
    let pair = "#[repr(C)] struct Pair { a:u8, b:u32 }";
    for (prefix, value) in [
        ("", "core::mem::offset_of!(Pair,b)"),
        ("use core::mem::offset_of;", "offset_of!(Pair,b)"),
        ("use core::mem as m;", "m::offset_of![Pair,b,]"),
        ("use core::mem::offset_of as at;", "at!{Pair,b}"),
    ] {
        let src = format!("{prefix} {pair} #[no_mangle] fn f()->usize {{ {value} }}");
        assert_eq!(raw(&src, code), Status::Proved, "{src}");
        for wrong in [
            src.replace("#[repr(C)]", ""),
            src.replace("(C)", "(packed)"),
            src.replace("Pair,b", "Pair,c"),
            src.replace("Pair,b", "Pair,a.b"),
            src.replace("Pair,b", "&Pair,b"),
        ] {
            assert!(matches!(raw(&wrong, code), Status::Unsupported(_)), "{wrong}");
        }
        // Under another root the macro is not the standard one, and one
        // that is not read could add an item to the crate.
        for wrong in [
            src.replace("core::", "external::core::"),
            format!("mod core {{}} {src}"),
        ] {
            let refused = cverif::rust::parse_text("input.rs", &wrong).err().unwrap();
            assert!(refused.contains("may add items to the crate"), "{wrong}: {refused}");
        }
    }
    // A local macro takes precedence over an imported name in both
    // constant definitions and function bodies.
    for body in [
        "const N:usize=at!(Pair,b); #[no_mangle] fn f()->usize {N}",
        "#[no_mangle] fn f()->usize {at!(Pair,b)}",
    ] {
        let src = format!("{pair} use core::mem::offset_of as at; macro_rules! at {{(Pair,b)=>{{9usize}}}} {body}");
        assert_eq!(raw(&src, &[9, 0x20, 0x70, 0x47]), Status::Proved, "{src}");
        assert!(matches!(raw(&src, code), Status::Mismatch(_)), "{src}");
        let failed = src.replace("(Pair,b)=>", "(Pair,a)=>");
        assert!(matches!(raw(&failed, code), Status::Unsupported(_)), "{failed}");
    }
}

#[test]
fn prelude_layout_names_and_explicit_value_types() {
    let code = &[4, 0x20, 0x70, 0x47];
    let f = "#[no_mangle] fn f()->usize {size_of::<u32>()}";
    assert_eq!(raw(f, code), Status::Proved);
    assert_eq!(raw(&format!("mod m {{ {f} }}"), code), Status::Proved);
    let local = format!("fn size_of<T>() -> usize {{9}} {f}");
    assert_eq!(raw(&local, &[9, 0x20, 0x70, 0x47]), Status::Proved);
    assert!(matches!(raw(&local, code), Status::Mismatch(_)));
    for prefix in [
        "use other::size_of;",
        "use other::layout as size_of;",
        "struct size_of;",
        "type size_of = u32;",
        "extern \"C\" {fn size_of();}",
    ] {
        let src = format!("{prefix} {f}");
        assert!(matches!(raw(&src, code), Status::Unsupported(_)), "{src}");
    }
    assert_eq!(raw(&f.replace("u32", "()"), &[0, 0x20, 0x70, 0x47]), Status::Proved);
    assert_eq!(
        raw(&f.replace("size_of::<u32>", "align_of::<()>"), &[1, 0x20, 0x70, 0x47]),
        Status::Proved
    );
    for arg in ["u32", "[u16]", "[u32;2]", "str"] {
        let src = format!("#[no_mangle] fn f(a:&[u32])->usize {{ core::mem::align_of_val::<{arg}>(a) }}");
        assert!(matches!(raw(&src, code), Status::Unsupported(_)), "{src}");
    }
}

#[test]
fn layout_queries_require_a_known_representation() {
    let eight = &[8, 0x20, 0x70, 0x47];
    let src = "struct Pair { byte:u8, word:u32 } #[no_mangle] fn f()->usize { core::mem::size_of::<Pair>() }";
    assert!(matches!(raw(src, eight), Status::Unsupported(_)));
    assert_eq!(raw(&format!("#[repr(C)] {src}"), eight), Status::Proved);
}

#[test]
fn wrapping_addresses_can_pass_through_zero() {
    let f = "#[no_mangle] fn f()->usize { (0xffff_fffcusize as *const u32).wrapping_add(1).addr() }";
    let zero = &[0, 0x20, 0x70, 0x47];
    assert_eq!(raw(f, zero), Status::Proved);
    assert!(matches!(raw(&f.replace("add(1)", "add(2)"), zero), Status::Mismatch(_)));
    let back = f.replace("0xffff_fffcusize", "4usize").replace("add(1)", "sub(1)");
    assert_eq!(raw(&back, zero), Status::Proved);
}

#[test]
fn reference_comparisons_do_not_compare_addresses() {
    // The two cells can contain identical words even at different addresses.
    let f = "#[no_mangle] fn f(p:&u32,q:&u32)->u32 { (p == q) as u32 }";
    let cmp = &[0x88, 0x42, 0x01, 0xd0, 0, 0x20, 0x70, 0x47, 1, 0x20, 0x70, 0x47];
    assert_eq!(raw(&f.replace("&u32", "*const u32"), cmp), Status::Proved);
    assert!(matches!(raw(f, cmp), Status::Mismatch(_)));
}

#[test]
fn static_initializers_and_persistent_storage() {
    thumb_fixture("rust_statics.rs", |level, src, image, report| {
        for name in [
            "read_const",
            "read_indirect",
            "read_view",
            "static_index",
            "table_address",
            "from_private",
            "reset",
            "count",
            "update",
            "record",
            "bump",
            "register",
            "get_address",
            "static_str",
            "static_bytes",
            "static_fixed",
            "static_copy",
        ] {
            let f = report.funcs.iter().find(|f| f.name == name).unwrap();
            assert_eq!(f.status, Status::Proved, "{name} at {level}");
        }
        assert!(report.data_unverified.is_empty(), "{:?}", report.data_unverified);
        assert_eq!(report.data_checked, 12);
        assert!(report.data_issues.is_empty(), "{:?}", report.data_issues);
        let altered = src
            .replace("0x1234_5678", "0x1234_5679")
            .replace("0x1133", "0x1134")
            .replace("COUNTER = v", "COUNTER = !v")
            .replace("COUNTER ^= v", "COUNTER ^= !v")
            .replace("11, 17", "11, 18")
            .replace("SCALE * 6", "SCALE * 5")
            .replace("BUFFER[i & 3]", "BUFFER[i & 2]")
            .replace("café", "cafè")
            .replace("aBcD", "aBcE")
            .replace("Hi", "Ho")
            .replace("RUST", "rust");
        let p = cverif::rust::parse_text("rust_statics.rs", &altered).unwrap();
        let r = verify(&p, image, &Options::default());
        for name in [
            "ticks",
            "BUFFER",
            "rust_statics::bar::TABLE",
            "ANSWER",
            "TEXT",
            "BYTES",
            "FIXED",
            "COPY",
        ] {
            assert!(
                r.data_issues.iter().any(|d| d.starts_with(name)),
                "{name}: {:?}",
                r.data_issues
            );
        }
        for name in ["read_const", "reset", "update", "record"] {
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{name}: {:?}", f.status);
        }
    });
}

#[test]
fn static_mut_is_not_reset_on_entry() {
    let source = "#[no_mangle] static mut STATE: u32 = 11; #[no_mangle] unsafe fn f()->u32 { STATE }";
    let p = cverif::rust::parse_text("input.rs", source).unwrap();
    let image = Image::from_raw(
        &[11, 0x20, 0x70, 0x47, 11, 0, 0, 0],
        0x1000,
        "00001000 T f\n00001004 D STATE\n",
    )
    .unwrap();
    let report = verify(&p, &image, &Options::default());
    assert_eq!(report.data_checked, 1);
    assert!(report.data_issues.is_empty());
    assert!(matches!(report.funcs[0].status, Status::Mismatch(_)));
}

#[test]
fn static_names_need_the_full_module_path() {
    let source = "mod a { pub static mut G:u32=1; } mod b { pub static mut G:u32=2; }";
    let p = cverif::rust::parse_text("app.rs", source).unwrap();
    let bind = |names: &str| {
        let image = Image::from_raw(&[1, 0, 0, 0, 2, 0, 0, 0], 0x1000, names).unwrap();
        cverif::c::exec::bind_symbols(&p, &image).globals
    };
    for names in [
        "1000 D _RNvNtCs5_3app1a1G\n1004 D _RNvNtCs5_3app1b1G\n",
        "1000 D _ZN3app1a1G17h0123456789abcdefE\n1004 D _ZN3app1b1G17hf123456789abcdefE\n",
    ] {
        assert_eq!(bind(names), [Some(0x1000), Some(0x1004)]);
    }
    for names in [
        "1000 D _RNvNtCs5_3app1a1G\n1004 D _RNvNtCs6_3app1a1G\n",
        "1000 D _RNvNtCs5_3app1c1G\n1004 D _RNvCs5_3app1G\n",
        "1000 T _RNvNtCs5_3app1a1G\n1004 T _RNvNtCs5_3app1b1G\n",
    ] {
        assert_eq!(bind(names), [None, None]);
    }
}

#[test]
fn unreadable_static_is_never_assumed_to_be_zero() {
    let source = "const fn g()->u32 { other::value() } static STATE: u32 = g(); #[no_mangle] fn f()->u32 { STATE }";
    let p = cverif::rust::parse_text("input.rs", source).unwrap();
    let image = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let report = verify(&p, &image, &Options::default());
    assert!(report.data_unverified.iter().any(|d| d.contains("input::STATE")));
    assert!(matches!(report.funcs[0].status, Status::Unsupported(_)));
}

#[test]
fn static_linkage_across_c_and_rust() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-static-link");
    std::fs::create_dir_all(&dir).unwrap();
    let mut files = [dir.join("state.c"), dir.join("lib.rs")];
    // ldr r0, [pc, #4]; ldr r0, [r0]; bx lr; nop; .word &state; .word 11
    let image = Image::from_raw(
        &[1, 0x48, 0, 0x68, 0x70, 0x47, 0, 0xbf, 12, 16, 0, 0, 11, 0, 0, 0],
        0x1000,
        "00001000 T f\n0000100c D state\n",
    )
    .unwrap();
    for (c, rust) in [
        (
            "unsigned state=11;",
            r#"unsafe extern "C" { #[link_name="state"] static mut VALUE: u32; } #[no_mangle] unsafe fn f()->u32 { VALUE }"#,
        ),
        (
            "extern unsigned state; unsigned f(void) { return state; }",
            r#"#[unsafe(export_name="state")] pub static mut VALUE:u32 = 11;"#,
        ),
    ] {
        std::fs::write(&files[0], c).unwrap();
        std::fs::write(&files[1], rust).unwrap();
        for _ in 0..2 {
            let p = cverif::c::parse_files(&files, &Default::default()).unwrap();
            assert_eq!(p.globals.len(), 1);
            let report = verify(&p, &image, &Options::default());
            assert!(report.data_issues.is_empty(), "{:?}", report.data_issues);
            assert_eq!(report.data_checked, 1);
            assert_eq!(report.funcs[0].status, Status::Proved);
            files.reverse();
        }
    }
}

#[test]
fn iterator_arguments_are_evaluated_even_when_empty() {
    let source = r#"
        fn bump(n: &mut usize) -> usize { *n = (*n).wrapping_add(1); *n }
        #[no_mangle] fn f(a:&[u8;2])->usize {
            let mut n = 0usize;
            for _ in a.iter().take(0).skip(bump(&mut n)) { return 99; }
            n
        }
    "#;
    // movs r0, #1; bx lr
    assert_eq!(raw(source, &[1, 0x20, 0x70, 0x47]), Status::Proved);
    assert!(matches!(raw(source, &[0, 0x20, 0x70, 0x47]), Status::Mismatch(_)));
}

#[test]
fn iterator_methods_require_known_implementations() {
    let code = &[0, 0x20, 0x70, 0x47]; // movs r0, #0; bx lr
    let source = "#[no_mangle] fn f(a:&[u8;2])->u32 { for _ in a.iter().cloned().rev().skip(1).take(1) {} 0 }";
    assert_eq!(raw(source, code), Status::Proved);
    let shadowed = format!("use crate::other::Trait; {source}");
    assert!(matches!(raw(&shadowed, code), Status::Unsupported(_)));
    let ambiguous = "#[no_mangle] fn f(a:[u8;2])->u32 { for _ in a.into_iter() {} 0 }";
    assert!(matches!(raw(ambiguous, code), Status::Unsupported(_)));

    let prefix = "#[repr(u8)] enum E { A, B } impl Clone for E { fn clone(&self) -> E { E::B } }";
    for stmt in [
        "for _ in a.iter().cloned() {}",
        "let _ = a.first().cloned();",
        "a.fill(E::A);",
        "a.clone_from_slice(b);",
    ] {
        let src = format!("{prefix} #[no_mangle] fn f(a:&mut [E;2], b:&[E;2])->u32 {{ {stmt} 0 }}");
        let status = raw(&src, code);
        assert!(
            matches!(&status, Status::Unsupported(reason) if reason.contains("Clone")),
            "{stmt}: {status:?}"
        );
    }
}

#[test]
fn typed_array_literals_respect_grouping_and_bounds() {
    // movs r0, #3; bx lr
    let code = &[3, 0x20, 0x70, 0x47];
    for expr in ["(&[1, 2, 3])", "&(([1, 2, 3]))", "&[1u8, 2, 3][1..]"] {
        let src = format!("#[no_mangle] fn f()->u32 {{ let a: &[u8] = {expr}; a[a.len()-1] as u32 }}");
        assert_eq!(raw(&src, code), Status::Proved, "{expr}");
    }
    for expr in ["&[1, 2, 3, 4]", "&[1u32, 2, 3]", "&[1; 0xFFFF_FFFF]"] {
        let src = format!("#[no_mangle] fn f()->u32 {{ let a: &[u8; 3] = {expr}; a[2] as u32 }}");
        assert!(matches!(raw(&src, code), Status::Unsupported(_)), "{expr}");
    }
    let source = "#[no_mangle] fn f(out: &mut [u8; 3])->u32 { out.copy_from_slice(&[1, 2]); 3 }";
    assert!(matches!(raw(source, code), Status::Unsupported(_)));
}

#[test]
fn zipped_empty_inputs_and_unsupported_nested_pairs() {
    let source = r#"
        fn bump(n: &mut usize) -> usize { *n = (*n).wrapping_add(1); *n }
        #[no_mangle] fn f(a:&[u8;2])->usize {
            let mut n = 0usize;
            for (_, _) in a.iter().take(0).zip(a.iter().skip(bump(&mut n)),).rev() { return 99; }
            n
        }
    "#;
    let code = &[1, 0x20, 0x70, 0x47];
    assert_eq!(raw(source, code), Status::Proved);
    let ignored = source.replace("skip(bump(&mut n))", "skip(0)");
    assert!(matches!(raw(&ignored, code), Status::Mismatch(_)));
    for suffix in [".zip(a)", ".enumerate()"] {
        let nested = source.replace("skip(bump(&mut n))", &format!("skip(bump(&mut n)){suffix}"));
        assert!(matches!(raw(&nested, code), Status::Unsupported(_)));
    }
}

#[test]
fn step_by_requires_nonzero_even_if_unused() {
    let code = &[0, 0x20, 0x70, 0x47]; // movs r0, #0; bx lr
    let src = "#[no_mangle] fn f(a:&[u8;2], n:usize)->u32 { for _ in a.iter().take(0).step_by(n) {} 0 }";
    assert!(matches!(raw(src, code), Status::Unsupported(_)));
    let zero = src.replace("step_by(n)", "step_by(0)");
    assert!(matches!(raw(&zero, code), Status::Unsupported(_)));
    let guarded = src.replace("for _", "if n == 0 { return 0; } for _");
    assert_eq!(raw(&guarded, code), Status::Proved);
    let src = r#"
        fn bump(n: &mut usize) -> usize { *n = (*n).wrapping_add(1); *n }
        #[no_mangle] fn f(a:&[u8;2])->usize {
            let mut n = 0usize;
            for _ in a.iter().step_by(bump(&mut n)).take(0) {}
            n
        }
    "#;
    assert_eq!(raw(src, &[1, 0x20, 0x70, 0x47]), Status::Proved);
    assert!(matches!(raw(src, code), Status::Mismatch(_)));
}

#[test]
fn rust_slice_inputs_fit_in_a_single_allocation() {
    let code = &[0, 0x20, 0x70, 0x47];
    for (ty, max) in [
        ("&[u32]", "0x1fff_ffff"),
        ("&mut [u16]", "0x3fff_ffff"),
        ("&[u8]", "0x7fff_ffff"),
        ("&str", "0x7fff_ffff"),
    ] {
        let src = format!("#[no_mangle] fn f(a:{ty})->u32 {{ if a.len() > {max} {{ 1 }} else {{ 0 }} }}");
        assert_eq!(raw(&src, code), Status::Proved, "{ty}");
        let boundary = src.replace(" > ", " >= ");
        assert!(matches!(raw(&boundary, code), Status::Mismatch(_)), "{ty}");
    }
}

#[test]
fn entry_slice_limit_does_not_constrain_raw_parts() {
    let code = &[0, 0x20, 0x70, 0x47];
    let source = "#[no_mangle] fn f(a:&[u32], p:*const u32, n:usize)->u32 { if n > 0x1fff_ffff { 1 } else { 0 } }";
    assert!(matches!(raw(source, code), Status::Mismatch(_)));

    // The caller is verified from raw inputs. Following the Rust call
    // must not silently discard any of its input lengths.
    let source = r#"
        fn check(a: &[u32]) -> u32 { if a.len() > 0x1fff_ffff { 1 } else { 0 } }
        #[no_mangle] unsafe fn f(p:*const u32, n:usize)->u32 {
            check(unsafe { core::slice::from_raw_parts(p, n) })
        }
    "#;
    let status = raw(source, code);
    assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
}

#[test]
fn group_width_and_partial_chunk_bounds_are_obligations() {
    let code = &[0, 0x20, 0x70, 0x47];
    for method in [
        "chunks",
        "chunks_mut",
        "chunks_exact",
        "chunks_exact_mut",
        "rchunks",
        "rchunks_mut",
        "rchunks_exact",
        "rchunks_exact_mut",
        "windows",
    ] {
        let source =
            format!("#[no_mangle] fn f(a:&mut [u8;3], n:usize)->u32 {{ for _ in a.{method}(n).take(0) {{}} 0 }}");
        assert!(matches!(raw(&source, code), Status::Unsupported(_)), "{method}");
        let guarded = source.replace("for _", "if n == 0 { return 0; } for _");
        assert_eq!(raw(&guarded, code), Status::Proved, "{method}");
        let source =
            format!("#[no_mangle] fn f(a:&mut [u8;3])->u32 {{ for c in a.{method}(2) {{ let _ = c[1]; }} 0 }}");
        let status = raw(&source, code);
        if method == "windows" || method.contains("exact") {
            assert_eq!(status, Status::Proved, "{method}");
        } else {
            assert!(matches!(status, Status::Unsupported(_)), "{method}: {status:?}");
        }
    }
}

#[test]
fn group_width_evaluates_once_before_adapters() {
    let src = r#"
        fn bump(n: &mut usize) -> usize { *n = (*n).wrapping_add(1); *n }
        #[no_mangle] fn f(a:&[u8;4])->usize {
            let mut n = 0usize;
            let mut x = 0usize;
            for chunk in a.chunks(bump(&mut n)).take(bump(&mut n)) {
                x += chunk.len();
            }
            x + n
        }
    "#;
    let code = &[4, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    assert!(matches!(raw(&src.replace("x + n", "x"), code), Status::Mismatch(_)));
    let shadowed = format!("use crate::other::Trait; {src}");
    assert!(matches!(raw(&shadowed, code), Status::Unsupported(_)));
}

#[test]
fn zip_exact_chunks_drops_the_remainder_at_opposite_ends() {
    let src = r#"
        #[no_mangle] fn f(a: &[u32; 5]) -> u32 {
            for (left, right) in a.chunks_exact(2).zip(a.rchunks_exact(2)) {
                return left[1] ^ right[0];
            }
            0
        }
    "#;
    // ldr r1, [r0, #4]; ldr r0, [r0, #12]; eors r0, r1; bx lr
    let code = &[0x41, 0x68, 0xc0, 0x68, 0x48, 0x40, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    let altered = src.replace("rchunks_exact(2)", "chunks_exact(2).rev()");
    assert!(matches!(raw(&altered, code), Status::Mismatch(_)));
}

#[test]
fn thumb_range_adapters() {
    thumb_mutants_at(
        "rust_range.rs",
        &["2", "s", "z"],
        &[
            ("reverse_indices", "(0..4).rev()", "(0..3).rev()"),
            ("reverse_signed", "(-3i8..=2)", "(-3i8..=1)"),
            ("reverse_chars", r"'\u{e001}'", r"'\u{e000}'"),
            ("range_take", "a.len()).rev().take(2)", "a.len()).rev().take(1)"),
            ("enumerate_signed", "(-2i16..3)", "(-2i16..2)"),
            ("zip_range", "3u32..6", "2u32..5"),
            ("zip_indices", "5u32..10", "5u32..9"),
            ("reverse_wide", "fffcu64..=u64::MAX", "fffdu64..=u64::MAX"),
            (
                "short_dynamic",
                "(low..high).rev().take(3)",
                "(low..high).rev().take(2)",
            ),
        ],
    );
}

fn thumb_mutants(file: &str, cases: &[(&str, &str, &str)]) {
    thumb_mutants_at(file, &["2", "s"], cases)
}

fn check_thumb_mutants(file: &str, cases: &[(&str, &str, &str)], level: &str, src: &str, image: &Image, r: &Report) {
    check_thumb_mutants_or(file, cases, level, src, image, r, &[])
}

/// The binary goes round a loop that the source's lookup does not have (it computes where the
/// item is), as often as its inputs say: followed for as long as the bound allows, found equal
/// that far and not proved.  How a compiler skips items is its choice (see
/// `zip_lookups_from_the_back`), so a function whose skip no length bounds is proved or this.
fn counts_where_the_source_computes(status: &Status) -> bool {
    matches!(status, Status::Bounded(why) if why.contains("induction no-source-loop: "))
}

/// As `check_thumb_mutants`, where the functions of `counted` may also be left unproved by a
/// loop of the binary's (`counts_where_the_source_computes`).  Their mutants are differences
/// all the same.
fn check_thumb_mutants_or(
    file: &str,
    cases: &[(&str, &str, &str)],
    level: &str,
    src: &str,
    image: &Image,
    r: &Report,
    counted: &[&str],
) {
    let mut altered = src.to_owned();
    for f in &r.funcs {
        if f.status != Status::Proved {
            eprintln!("{}: {:?}", f.name, f.status);
        }
    }
    for &(name, from, to) in cases {
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        if !(counted.contains(&name) && counts_where_the_source_computes(&f.status)) {
            assert_eq!(f.status, Status::Proved, "{name} at {level}");
        }
        assert!(altered.contains(from));
        altered = altered.replace(from, to);
    }
    let p = cverif::rust::parse_text(file, &altered).unwrap();
    let r = verify(&p, image, &Options::default());
    for &(name, _, _) in cases {
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(
            matches!(f.status, Status::Mismatch(_)),
            "{name} at {level}: {:?}",
            f.status
        );
    }
}

fn thumb_mutants_at(file: &str, levels: &[&str], cases: &[(&str, &str, &str)]) {
    thumb_mutants_following(file, levels, cases, "", &[])
}

/// A part of the name of the routine of core through which Rust 1.101 skips items from the
/// back (`nth_back`, `advance_back_by`), where the compiler leaves it out of line.
const SKIP_FROM_THE_BACK: &str = "20spec_advance_back_by";

/// As `thumb_mutants_at`, for a fixture whose binary may call routines of core that are
/// followed (`helper` is a part of their names: see `returning_helpers_are_noticed`), and
/// whose functions `counted` may be left unproved by a loop of the binary's (see
/// `check_thumb_mutants_or`).
fn thumb_mutants_following(file: &str, levels: &[&str], cases: &[(&str, &str, &str)], helper: &str, counted: &[&str]) {
    let check = |level: &str, src: &str, image: &Image, r: &Report| {
        check_thumb_mutants_or(file, cases, level, src, image, r, counted);
        if !helper.is_empty() {
            returning_helpers_are_noticed(file, cases, level, src, image, helper);
        }
    };
    thumb_levels(file, "thumbv7em-none-eabi", levels, check);
    if levels.contains(&"z") {
        // Thumb-1 can use different helpers and address countdowns.
        thumb_levels(file, "thumbv6m-none-eabi", &["z"], check);
    }
}

/// Where the unconditional branch or the call at `at` goes (`b`, `b.w`, `bl`), and how many
/// bytes the instruction has.
fn branch_target(code: &[u8], i: usize, at: u32) -> (Option<u32>, usize) {
    let half = |i: usize| code.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let Some(hw1) = half(i) else {
        return (None, 2);
    };
    if hw1 >> 11 < 0b11101 {
        let off = (i32::from(hw1 & 0x7ff) << 21 >> 20) as u32;
        return ((hw1 >> 11 == 0b11100).then(|| at.wrapping_add(4).wrapping_add(off)), 2);
    }
    let Some(hw2) = half(i + 2) else {
        return (None, 4);
    };
    if hw1 & 0xf800 != 0xf000 || hw2 & 0x9000 != 0x9000 {
        return (None, 4);
    }
    let s = u32::from(hw1 >> 10 & 1);
    let (i1, i2) = (1 ^ s ^ u32::from(hw2 >> 13 & 1), 1 ^ s ^ u32::from(hw2 >> 11 & 1));
    let off = s << 24 | i1 << 23 | i2 << 22 | u32::from(hw1 & 0x3ff) << 12 | u32::from(hw2 & 0x7ff) << 1;
    let off = ((off << 7) as i32 >> 7) as u32;
    (Some(at.wrapping_add(4).wrapping_add(off)), 4)
}

/// Whether the code of the function `name` goes to one of `targets`, by its own calls and
/// jumps or through the functions those reach.
fn reaches(image: &Image, name: &str, targets: &[u32]) -> bool {
    let entry = |a: u32| {
        image
            .symbols
            .iter()
            .find(|s| s.kind == SymKind::Func && s.addr == a && s.size > 0)
    };
    let mut seen = vec![image.func(name).unwrap().addr];
    let mut next = 0;
    while let Some(&addr) = seen.get(next) {
        next += 1;
        let f = entry(addr).unwrap();
        let seg = image.segment_at(addr).unwrap();
        let code = &seg.data[(addr - seg.addr) as usize..][..f.size as usize];
        let mut i = 0;
        while i < code.len() {
            let (to, len) = branch_target(code, i, addr + i as u32);
            i += len;
            let Some(to) = to.filter(|&a| entry(a).is_some()) else {
                continue;
            };
            if targets.contains(&to) {
                return true;
            }
            if !seen.contains(&to) {
                seen.push(to);
            }
        }
    }
    false
}

/// What a routine of core that the binary calls does is read from its bytes: its name gives it
/// no meaning.  With every function of the image whose name has `part` made to return at
/// once, no function of `cases` whose code goes to one is proved.  (Which routines stay out of
/// line is the compiler's choice: where none does, nothing is asked.)
fn returning_helpers_are_noticed(
    file: &str,
    cases: &[(&str, &str, &str)],
    level: &str,
    src: &str,
    image: &Image,
    part: &str,
) {
    let helpers: Vec<u32> = (image.symbols.iter())
        .filter(|s| s.kind == SymKind::Func && s.size > 0 && s.name.contains(part))
        .map(|s| s.addr)
        .collect();
    let callers: Vec<&str> = (cases.iter().map(|c| c.0))
        .filter(|name| reaches(image, name, &helpers))
        .collect();
    if callers.is_empty() {
        return;
    }
    let mut broken = image.clone();
    for &addr in &helpers {
        let seg = (broken.segments.iter_mut())
            .find(|s| s.addr <= addr && addr - s.addr < s.data.len() as u32)
            .unwrap();
        let i = (addr - seg.addr) as usize;
        seg.data[i..i + 2].copy_from_slice(&[0x70, 0x47]); // bx lr
    }
    let p = cverif::rust::parse_text(file, src).unwrap();
    let r = verify(&p, &broken, &Options::default());
    for name in callers {
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(
            matches!(f.status, Status::Mismatch(_)),
            "{name} at {level}, with every {part} returning at once: {:?}",
            f.status
        );
    }
}

#[test]
fn range_adapter_bounds_are_evaluated_once_and_must_fit() {
    let src = r#"
        fn bump(n: &mut usize) -> usize { *n = (*n).wrapping_add(1); *n }
        #[no_mangle] fn f()->usize {
            let mut n = 0usize;
            let mut x = 0usize;
            for i in (bump(&mut n)..=bump(&mut n)).rev().take(bump(&mut n)) {
                x = x * 10 + i;
            }
            x + n
        }
    "#;
    let code = &[24, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    assert!(matches!(raw(&src.replace(".rev()", ""), code), Status::Mismatch(_)));
    let shadowed = format!("use crate::other::Trait; {src}");
    assert!(matches!(raw(&shadowed, code), Status::Unsupported(_)));
    for range in [
        "0u32..=u32::MAX",
        "i32::MIN..=i32::MAX",
        "0u64..u64::MAX",
        "i64::MIN..=i64::MAX",
    ] {
        let source = format!("#[no_mangle] fn f()->u32 {{ for _ in ({range}).rev() {{ return 1; }} 24 }}");
        assert!(matches!(raw(&source, code), Status::Unsupported(_)), "{range}");
    }
    let empty = "#[no_mangle] fn f()->u32 { for _ in (1u32..=0).rev() { return 1; } 24 }";
    assert_eq!(raw(empty, code), Status::Proved);
}

#[test]
fn thumb_iterator_consumers() {
    thumb_mutants_following(
        "rust_iterator.rs",
        &["2", "s", "z"],
        &[
            ("sum_words", "a.iter().sum::<u32>()", "a.iter().skip(1).sum::<u32>()"),
            (
                "product_words",
                "a.iter().copied().product()",
                "a.iter().copied().sum()",
            ),
            ("count_windows", "windows(3).skip(2)", "windows(3).skip(1)"),
            ("reduce_words", "acc.rotate_left(5)", "acc.rotate_left(6)"),
            ("reduce_backwards", "rfold(7u32", "fold(7u32"),
            ("byte_sum", "s.bytes().take(3)", "s.bytes().take(2)"),
            ("any_large", "v > threshold", "v >= threshold"),
            ("all_nonzero", "v != 0", "v != 1"),
            ("count_probes", "v == 9", "v == 10"),
            ("visit_items", "*word ^= mask", "*word ^= !mask"),
            ("local_predicate", "(word & mask) == 1", "(word & mask) == 2"),
            ("sum_in_expr", "7u32.wrapping_add", "8u32.wrapping_add"),
            ("skip_till", "v < 102", "v <= 102"),
            ("take_till", "v != 103", "v != 104"),
            ("map_till", "checked_sub(105)", "checked_sub(104)"),
            ("take_after_filter", "x < 106", "x <= 106"),
            ("skip_after_filter", "x != 107", "x != 108"),
            ("map_skip_take", "n << 9", "n << 10"),
            ("filtered_indices", "v != 111", "v != 110"),
            ("stepped_map", "x ^ 114 }).step_by(2)", "x ^ 114 }).step_by(3)"),
            ("stepped_filter", "x != 115", "x != 114"),
            (
                "stepped_indices",
                "x + 116).enumerate().step_by(2)",
                "x + 116).step_by(2).enumerate()",
            ),
            (
                "mapped_indices",
                "rotate_left(13)).enumerate().rev()",
                "rotate_left(13)).rev().enumerate()",
            ),
            ("limited_indices", "checked_sub(112)", "checked_sub(111)"),
            (
                "reversed_indices",
                "x ^ 113).rev().enumerate()",
                "x ^ 113).enumerate().rev()",
            ),
            ("matching_word", "word > 76", "word >= 76"),
            ("matching_back", "word < 79", "word <= 79"),
            ("first_valid", "word.checked_sub(83)", "word.checked_sub(84)"),
            ("smallest", "copied().min()", "copied().max()"),
            ("greatest", "iter().max()", "iter().min()"),
            ("matching_nth", "x < 91).nth(1)", "x < 91).nth(0)"),
            ("mapping_last", "96u32", "95u32"),
            ("mapped_back", "probes << 3", "probes << 4"),
            ("mapped_words", "v.rotate_left(7)", "v.rotate_left(8)"),
            ("filtered_words", "v < 7", "v <= 7"),
            ("filtered_position", "v != 3", "v != 4"),
            ("optional_words", "v.checked_add(2)", "v.checked_add(3)"),
            ("mapped_count", "word.rotate_left(13)", "word.rotate_left(14)"),
            ("inspect_hits", "v == 32", "v == 34"),
            ("transformed_loop", "v.rotate_left(9)", "v.rotate_left(10)"),
            ("transformed_range", "v.rotate_left(i)", "v.rotate_right(i)"),
            ("borrowed_filter", "**v == 59", "**v == 60"),
            ("destructured_filter", "v < 61", "v <= 61"),
            ("partially_borrowed", "*v == 65", "*v == 66"),
            ("separate_move_copy", "sum ^ f(71)", "sum ^ f(72)"),
            ("range_count", "(3u32..n)", "(4u32..n)"),
            ("range_fold", "(1u32..5).rev()", "(1u32..4).rev()"),
            ("range_sum", "(2..6)", "(2..5)"),
            ("range_last", "(-7i32..x)", "(-6i32..x)"),
            ("range_position", "(1u32..5).position", "(1u32..4).position"),
            ("lookup_nth", "nth(n).copied()", "nth_back(n).copied()"),
            ("lookup_tail", "nth_back(n).unwrap_or(17)", "nth(n).unwrap_or(17)"),
            ("select_next", "iter_mut().skip(1).next()", "iter_mut().skip(2).next()"),
            ("select_back", "next_back().copied()", "next().copied()"),
            ("last_byte", "bytes().last()", "bytes().next()"),
            ("find_first", "iter().position(", "iter().rposition("),
            ("find_last", "copied().rposition(", "copied().position("),
            ("find_transformed", "skip(1).rposition(", "skip(1).position("),
        ],
        SKIP_FROM_THE_BACK,
        &[],
    );
}

#[test]
fn reductions_short_circuit_and_handle_empty_inputs() {
    let code = &[1, 0x20, 0x70, 0x47];
    let empty = r#"
        #[no_mangle] fn f(a: &[u32; 2])->u32 {
            let mut n = 0u32;
            let hit = a.iter().take(0).any(|&v| { n += 1; v != 0 });
            let all = a.iter().take(0).all(|&v| { n += 1; v == 0 });
            let sum = a.iter().take(0).sum::<u32>();
            let product = a.iter().take(0).product::<u32>();
            if hit || !all { return 7; }
            n + sum + product
        }
    "#;
    assert_eq!(raw(empty, code), Status::Proved);
    let early = r#"
        #[no_mangle] fn f()->u32 {
            let mut n = 0u32;
            let _ = [0u32, 4, 8].iter().all(|&v| { n += 1; v != 0 });
            n
        }
    "#;
    assert_eq!(raw(early, code), Status::Proved);
    assert!(matches!(
        raw(&early.replace("v != 0", "v == 0"), code),
        Status::Mismatch(_)
    ));
    let src = "#[no_mangle] fn f(a:&[u32; 2])->u32 { a.iter().skip(1).sum() }";
    assert_eq!(raw(src, &[0x40, 0x68, 0x70, 0x47]), Status::Proved);
    for invalid in [
        format!("use external::Trait; {src}"),
        src.replace("sum()", "sum::<u8>()"),
        src.replace("sum()", "fold(0u32, |n| n)"),
        src.replace("sum()", "mystery()"),
    ] {
        assert!(matches!(raw(&invalid, code), Status::Unsupported(_)), "{invalid}");
    }
}

#[test]
fn reduction_overflow_follows_the_rust_profile() {
    let code = &[0, 0x20, 0x70, 0x47];
    let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    let mut opts = cverif::c::Options::default();
    opts.rust.overflow_checks = true;
    for reduction in ["[255u8, 1].iter().sum::<u8>()", "[128u8, 2].iter().product::<u8>()"] {
        let src = format!("#[no_mangle] fn f()->u32 {{ {reduction} as u32 }}");
        assert_eq!(raw(&src, code), Status::Proved);
        let prog = cverif::c::parse_text("input.rs", &src, &opts).unwrap();
        let r = verify(&prog, &image, &Options::default());
        assert!(
            matches!(r.funcs[0].status, Status::Unsupported(_)),
            "{reduction}: {:?}",
            r.funcs[0].status
        );
    }
}

#[test]
fn iterator_lookups_do_not_read_absent_items() {
    let code = &[1, 0x20, 0x70, 0x47];
    let src = r#"
        fn bump(n: &mut usize) -> usize { *n = (*n).wrapping_add(1); *n }
        #[no_mangle] fn f(a:&[u32])->usize {
            let mut n = 0usize;
            let hit = a.iter().take(0).nth_back(bump(&mut n));
            if hit.is_some() { return 7; }
            n
        }
    "#;
    assert_eq!(raw(src, code), Status::Proved);
    assert!(matches!(
        raw(&src.replace("bump(&mut n)", "0"), code),
        Status::Mismatch(_)
    ));
    let src = "#[no_mangle] fn f(a:&[u32])->u32 { a.iter().nth(usize::MAX).copied().unwrap_or(1) }";
    assert_eq!(raw(src, code), Status::Proved);
    let panic = src.replace("unwrap_or(1)", "unwrap()");
    assert!(matches!(raw(&panic, code), Status::Unsupported(_)));
    let seek = "#[no_mangle] fn f(a:&[u32;2])->usize { a.iter().skip(2).position(|&x| x == 3).unwrap_or(1) }";
    assert_eq!(raw(seek, code), Status::Proved);
}

#[test]
fn consuming_range_checks() {
    let code = &[14, 0x20, 0x70, 0x47];
    let src = "#[no_mangle] fn f()->u32 { (2..=5).sum::<u32>() }";
    assert_eq!(raw(src, code), Status::Proved);
    assert!(matches!(raw(&src.replace("..=", ".."), code), Status::Mismatch(_)));
    let src = "#[no_mangle] fn f()->u32 { (0u32..=u32::MAX).count() as u32 }";
    assert!(matches!(raw(src, code), Status::Unsupported(_)));
}

#[test]
fn iterator_callbacks_preserve_side_effects_and_capture_modes() {
    let copied = r#"
        #[no_mangle] fn f(mut x:u32)->u32 {
            let mut adjust = move |word:u32| { x ^= word; x };
            let _ = [1u32, 2].iter().copied().map(adjust).sum::<u32>();
            adjust(0)
        }
    "#;
    assert_eq!(raw(copied, &[0x70, 0x47]), Status::Proved);
    let shared = r#"
        #[no_mangle] fn f()->u32 {
            let mut seen = 0u32;
            let _ = [1u32, 2, 3].iter().filter(|&&v| v != 1)
                .map(|&v| { seen += 1; v }).any(|v| v == 2);
            seen
        }
    "#;
    let code = &[1, 0x20, 0x70, 0x47];
    assert_eq!(raw(shared, code), Status::Proved);
    let no_match = shared.replace("v == 2", "v == 9");
    assert!(matches!(raw(&no_match, code), Status::Mismatch(_)));
    let panic = shared.replace("seen += 1", "seen += [1u32][v as usize]");
    assert!(matches!(raw(&panic, code), Status::Unsupported(_)));
    let skipped = panic.replace("v != 1", "v == 0");
    assert_eq!(raw(&skipped, &[0, 0x20, 0x70, 0x47]), Status::Proved);
}

#[test]
fn extrema_retain_the_correct_reference_on_ties() {
    let source = r#"
        #[no_mangle] fn f(x: u32) -> u32 {
            let mut a = [x,x];
            if let Some(v) = a.iter_mut().max() { *v = 0; }
            a[0]
        }
    "#;
    let unchanged = &[0x70, 0x47];
    assert_eq!(raw(source, unchanged), Status::Proved);
    let min = source.replace("max()", "min()");
    assert!(matches!(raw(&min, unchanged), Status::Mismatch(_)));
    assert_eq!(raw(&min, &[0, 0x20, 0x70, 0x47]), Status::Proved);
}

#[test]
fn iterator_calls_check_receiver_and_adapter_trait_ambiguity() {
    let code = &[2, 0x20, 0x70, 0x47];
    let array = "#[no_mangle] fn f(a:&[u32; 2])->usize { a.iter().count() }";
    let range = "#[no_mangle] fn f()->usize { (0usize..2).rev().count() }";
    let search = "#[no_mangle] fn f()->u32 { [2u32,1].iter().max().copied().unwrap_or(0) }";
    let byte = r#"#[no_mangle] fn f()->usize { "ab".bytes().filter(|&x| x != 0).count() }"#;
    let some = "#[no_mangle] fn f(a:&[u32;2])->usize { if a.iter().next().is_some() { 2 } else { 0 } }";
    for (src, method) in [
        (array, "count"),
        (array, "r#iter"),
        (range, "rev"),
        (search, "max"),
        (byte, "filter"),
        (some, "is_some"),
    ] {
        assert_eq!(raw(src, code), Status::Proved, "{src}");
        let unrelated = format!("trait T {{ fn unrelated(&self) -> u32; }} {src}");
        assert_eq!(raw(&unrelated, code), Status::Proved, "{unrelated}");
        for prefix in [
            "use crate::other::Extension as _;",
            "use crate::other::Extension;",
            &format!("trait Extension {{ fn {method}(self) -> usize; }}"),
        ] {
            let status = raw(&format!("{prefix} {src}"), code);
            assert!(matches!(status, Status::Unsupported(_)), "{prefix} {src}: {status:?}");
        }
    }
    // The by-value implementation for an array reference can beat the
    // standard slice method reached by unsizing the array.
    let local = format!(
        r#"
        trait Extension {{ fn iter(self) -> core::ops::Range<u32>; }}
        impl Extension for &[u32;2] {{
            fn iter(self) -> core::ops::Range<u32> {{ 0..9 }}
        }}
        {array}
    "#
    );
    assert!(matches!(raw(&local, code), Status::Unsupported(_)));
    let result_shadow = format!(
        "trait T {{ fn is_some(self) -> bool; }}
         impl T for Option<&u32> {{ fn is_some(self) -> bool {{ false }} }} {some}"
    );
    assert!(matches!(raw(&result_shadow, code), Status::Unsupported(_)));
    let other_impl = format!(
        "struct Other;
         impl Iterator for Other {{
             type Item = usize;
             fn next(&mut self) -> Option<usize> {{ None }}
             fn count(self) -> usize {{ 0 }}
         }} {array}"
    );
    assert_eq!(raw(&other_impl, code), Status::Proved);
    let local_use = array.replace("a.iter()", "use other::Extension as _; a.iter()");
    assert!(matches!(raw(&local_use, code), Status::Unsupported(_)));
    // An unrelated, known free-function import remains usable, as does
    // a method that never appears in this chain.
    for prefix in [
        "use core::mem::size_of as size;",
        "trait T { fn count(self) -> usize; }",
    ] {
        assert_eq!(raw(&format!("{prefix} {search}"), code), Status::Proved);
    }
}

#[test]
fn limiting_callbacks_do_not_pull_extra_items() {
    let src = r#"
        #[no_mangle] fn f()->usize {
            let mut calls = 0usize;
            let n = [1u32, 2, 3].iter().filter(|&&x| { calls += 1; x > 1 }).take(1).count();
            calls + n
        }
    "#;
    assert_eq!(raw(src, &[3, 0x20, 0x70, 0x47]), Status::Proved);
    let none = src.replace("take(1)", "take(0)");
    assert_eq!(raw(&none, &[0, 0x20, 0x70, 0x47]), Status::Proved);
    let skip = src
        .replace("filter", "skip_while")
        .replace("x > 1", "x < 2")
        .replace(".take(1)", "");
    assert_eq!(raw(&skip, &[4, 0x20, 0x70, 0x47]), Status::Proved);
    let take = src
        .replace("filter", "take_while")
        .replace("x > 1", "x < 2")
        .replace(".take(1)", "");
    assert_eq!(raw(&take, &[3, 0x20, 0x70, 0x47]), Status::Proved);
    let rev = "#[no_mangle] fn f(a:&[u32;4])->usize { a.iter().map(|&v| v).take(2).rev().count() }";
    assert!(matches!(raw(rev, &[2, 0x20, 0x70, 0x47]), Status::Unsupported(_)));
}

#[test]
fn enumerate_counts_accepted_items_at_its_position_in_the_chain() {
    let src = r#"
        #[no_mangle] fn f()->usize {
            let mut calls = 0usize;
            let mut n = 0usize;
            for (i, &v) in [2usize, 7, 8, 3, 4, 6].iter()
                .filter(|&&x| { calls += 1; x != 7 })
                .enumerate().skip(1).take(3)
            {
                if v == 3 { continue; }
                n += i * v;
            }
            n + calls
        }
    "#;
    // Entries (1,8), (2,3), (3,4) reach the body. The predicate has
    // already run five times when the outer take stops polling.
    let code = &[25, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    let reordered = src.replace(".enumerate().skip(1)", ".skip(1).enumerate()");
    assert!(matches!(raw(&reordered, code), Status::Mismatch(_)));
    assert_eq!(raw(&reordered, &[13, 0x20, 0x70, 0x47]), Status::Proved);
    let empty = src.replace("take(3)", "take(0)");
    assert_eq!(raw(&empty, &[0, 0x20, 0x70, 0x47]), Status::Proved);
    for invalid in [
        src.replace(".enumerate()", ".enumerate().enumerate()"),
        src.replace(".enumerate()", ".enumerate().rev()"),
        src.replace(".enumerate()", ".enumerate().copied()"),
        src.replace("(i, &v)", "(&i, &v)"),
        format!("trait T {{ fn enumerate(self); }} {src}"),
    ] {
        assert!(matches!(raw(&invalid, code), Status::Unsupported(_)), "{invalid}");
    }
}

#[test]
fn strides_count_only_items_that_reach_them() {
    let src = r#"
        fn bump(n: &mut usize) -> usize { *n += 1; *n }
        #[no_mangle] fn f()->usize {
            let mut calls = 0usize;
            let mut stride = 1usize;
            let mut hits = 0usize;
            let sum = [2usize, 3, 7, 8, 9].iter()
                .filter(|&&x| { calls += 1; x != 7 })
                .step_by(bump(&mut stride))
                .map(|&x| { hits += 1; x })
                .sum::<usize>();
            sum + calls * 10 + hits + stride
        }
    "#;
    // The filter sees all five values, the mapper sees 2 and 8.
    let code = &[64, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    let short = src.replace(".sum::<usize>()", ".take(1).sum::<usize>()");
    assert_eq!(raw(&short, &[15, 0x20, 0x70, 0x47]), Status::Proved);
    let stride_one = src.replace("1usize", "0usize");
    assert_eq!(raw(&stride_one, &[77, 0x20, 0x70, 0x47]), Status::Proved);
    let repeated = src.replace(".map(", ".step_by(usize::MAX).map(");
    assert_eq!(raw(&repeated, &[55, 0x20, 0x70, 0x47]), Status::Proved);
    let empty = src.replace(".step_by(bump(&mut stride))", ".take(0).step_by(0)");
    assert!(matches!(raw(&empty, code), Status::Unsupported(_)));
    let shadow = format!("trait T {{ fn step_by(self, n: usize); }} {src}");
    assert!(matches!(raw(&shadow, code), Status::Unsupported(_)));
    let reversed = src.replace(".map(", ".rev().map(");
    assert!(matches!(raw(&reversed, code), Status::Unsupported(_)));
}

#[test]
fn thumb_iterator_pair_callbacks() {
    thumb_mutants_at(
        "rust_iterator_pairs.rs",
        &["2", "s", "z"],
        &[
            ("zipped_sum", "x.rotate_left(7)", "x.rotate_left(8)"),
            ("zipped_back", ".rfold(11u32", ".fold(11u32"),
            ("indexed_map", ".enumerate().rev().map", ".rev().enumerate().map"),
            ("indexed_any", "(i as u32) + 13", "(i as u32) + 14"),
            ("indexed_filter", "(i as u32) + 16", "(i as u32) + 15"),
            ("selected_indices", "v != 17", "v != 18"),
            ("indexed_loop", "i != 1 &&", "i != 2 &&"),
            ("mapped_loop", "y.rotate_left(5)", "y.rotate_left(6)"),
            ("pair_fields", "23u32", "24u32"),
            ("mutate_indexed", "i as u32 + 29", "i as u32 + 30"),
        ],
    );
}

#[test]
fn pair_callbacks_keep_both_fields_and_short_circuit() {
    let src = r#"
       #[no_mangle] fn f()->u32 {
           let mut calls = 0u32;
           let hit = [1u32, 2, 3].iter().zip([3u32, 2].iter())
               .map(|(&x, &y)| { calls += 1; x * 10 + y })
               .any(|v| v == 13);
           calls + (hit as u32) * 10
       }
    "#;
    let code = &[11, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    let swapped = src.replace("(&x, &y)", "(&y, &x)");
    assert!(matches!(raw(&swapped, code), Status::Mismatch(_)));
    assert_eq!(raw(&swapped, &[2, 0x20, 0x70, 0x47]), Status::Proved);
    let short = src.replace(".map(", ".take(0).map(");
    assert_eq!(raw(&short, &[0, 0x20, 0x70, 0x47]), Status::Proved);
    let indexed = r#"
        #[no_mangle] fn f()->usize {
            let select = |(i, &v)| i + v;
            [2usize, 4, 5].iter().enumerate().map(select).sum()
        }
    "#;
    assert_eq!(raw(indexed, &[14, 0x20, 0x70, 0x47]), Status::Proved);
    let first = indexed.replace("map(select).sum()", "next().is_some() as usize");
    assert_eq!(raw(&first, &[1, 0x20, 0x70, 0x47]), Status::Proved);
    for invalid in [
        src.replace("(&x, &y)", "(&x, &y, _)"),
        src.replace(".map(", ".enumerate().map("),
        src.replace("3u32, 2].iter()", "3u32, 2].iter().enumerate()"),
        src.replace(".map(", ".filter(|pair| pair.0 == pair.1).map("),
        indexed.replace("(i, &v)", "(&i, &v)"),
        format!("trait T {{ fn map(self); }} {indexed}"),
    ] {
        assert!(matches!(raw(&invalid, code), Status::Unsupported(_)), "{invalid}");
    }
}

#[test]
fn thumb_iterator_pair_lookups() {
    thumb_mutants_following(
        "rust_iterator_pair_lookups.rs",
        &["2", "s", "z"],
        &[
            ("indexed", "i as u32 + 11", "i as u32 + 12"),
            ("last_common", ".zip(b).next_back()", ".zip(b).next()"),
            (
                "reverse_then_index",
                ".rev().enumerate().nth_back(n)",
                ".enumerate().rev().nth_back(n)",
            ),
            ("change_indexed", "i as u32 + 29", "i as u32 + 30"),
            ("zipped_range", "7u32..10", "7u32..9"),
            ("find_indexed", "calls * 5", "calls * 7"),
            ("reverse_find", "x > y", "x >= y"),
            ("after_filter", "x != 13", "x != 14"),
            ("observed_zip", "state.rotate_left(9)", "state.rotate_left(8)"),
            ("observed_last", "state.rotate_left(11)", "state.rotate_left(10)"),
            ("mapped_pair", "word < 53", "word < 52"),
            ("dynamic_back", "right.rotate_left(13)", "right.rotate_left(12)"),
            ("reverse_callbacks", "state.rotate_left(15)", "state.rotate_left(14)"),
        ],
        SKIP_FROM_THE_BACK,
        // (Skipping `n` pairs of slices of any length: see `zip_lookups_from_the_back`.)
        &["dynamic_back"],
    );
}

/// `dynamic_back` of rust_iterator_pair_lookups.rs, a lookup from the back of a zip of slices
/// of any length, as two compilers left it at `-C opt-level=z` for ARMv7E-M and ARMv6-M.
///
/// Rust 1.100 counts the skipped pairs down in registers, which is computed in closed form
/// (`thumb::exec::countdown`): proved.  Rust 1.101 skips through core's
/// `spec_advance_back_by`, which calls `next_back` of the zip once per pair.  Both routines
/// are followed, never taken for a call the source does not make, and their loop is one the
/// source's lookup does not have: equal as far as the bound goes, and not proved.  With
/// either compiler, another source and other bytes in the code that counts are differences.
#[test]
fn zip_lookups_from_the_back() {
    let src = r#"
        #[unsafe(no_mangle)]
        pub fn dynamic_back(a: &[u32], b: &[u32], n: usize) -> u32 {
            match a.iter().zip(b).nth_back(n) {
                Some((&left, &right)) => left + right.rotate_left(13),
                None => 61,
            }
        }
    "#;
    let check = |src: &str, code: &[u16], cpu: &str, symbols: &str| {
        let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        let mut image = Image::from_raw(&bytes, 0x1000, symbols).unwrap();
        image.profile = cverif::thumb::arch::Profile::from_cpu(cpu).unwrap();
        let p = cverif::rust::parse_text("pairs.rs", src).unwrap();
        let r = verify(&p, &image, &Options::default());
        r.funcs.into_iter().find(|f| f.name == "dynamic_back").unwrap().status
    };
    let altered = [
        src.replace("rotate_left(13)", "rotate_left(12)"),
        src.replace("nth_back(n)", "nth(n)"),
        src.replace("None => 61", "None => 62"),
    ];
    let differs = |code: &[u16], cpu: &str, symbols: &str, what: &str| {
        for src in &altered {
            let status = check(src, code, cpu, symbols);
            assert!(matches!(status, Status::Mismatch(_)), "{what}: {status:?}\n{src}");
        }
    };

    // rustc 1.100.0: the pairs are counted in r1 (ARMv7E-M), or in r4 with both addresses
    // stepped (ARMv6-M).  `other` at `at` counts by two.
    let whole = "00001000 T dynamic_back\n";
    let counted = |cpu: &str, code: &[u16], at: usize, other: u16| {
        assert_eq!(check(src, code, cpu, whole), Status::Proved, "Rust 1.100, {cpu}");
        differs(code, cpu, whole, &format!("Rust 1.100, {cpu}"));
        let mut code = code.to_vec();
        code[at] = other;
        let status = check(src, &code, cpu, whole);
        assert!(
            matches!(status, Status::Mismatch(_)),
            "Rust 1.100, {cpu}, counting by two: {status:?}"
        );
    };
    let code = [
        0xb5f0, 0xaf03, 0xf84d, 0xbd04, 0x4299, 0xbf38, 0x460b, 0x68b9, 0x425c, 0x43dd, 0x424e, 0x2100, 0x428e, 0xd003,
        0x3901, 0x428d, 0xd1fa, 0xe001, 0x428c, 0xd101, 0x203d, 0xe00b, 0xf06f, 0x0403, 0xeb04, 0x0383, 0x441a, 0x4418,
        0xf852, 0x2021, 0xf850, 0x0021, 0xeb00, 0x40f2, 0xf85d, 0xbb04, 0xbdf0,
    ];
    counted("cortex-m4", &code, 14, 0x3902); // subs r1, #1
    let code = [
        0xb5b0, 0xaf02, 0x4299, 0xd300, 0x4619, 0x0089, 0x1f00, 0x1f12, 0x2304, 0x68bc, 0x2c00, 0xd007, 0x1f1b, 0x18cd,
        0x1e64, 0x1f00, 0x1f12, 0x2d00, 0xd1f6, 0xe002, 0x18cb, 0x2b04, 0xd101, 0x203d, 0xbdb0, 0x5840, 0x5851, 0x2213,
        0x41d1, 0x1808, 0xbdb0,
    ];
    counted("cortex-m0", &code, 14, 0x1ea4); // subs r4, r4, #1

    // rustc 1.101.0: `next_back` of the zip, `spec_advance_back_by`, the function, and for
    // ARMv7E-M the end of `next_back` that the outliner shares.  Each of `others` takes two
    // where the code takes one: the length in `next_back`, the count in the loop.
    let next_back = concat!(
        "4core4iter8adapters3zipINtB5_3ZipINtNtNtBb_5slice4iter4ItermEBW_ENtNtNtB9_6traits",
        "12double_ended19DoubleEndedIterator9next_backCs4q7sHofzWXU_26rust_iterator_pair_lookups"
    );
    let skip = concat!(
        "4core4iter6traits12double_ended19DoubleEndedIterator15advance_back_by",
        "INtNtNtBc_8adapters3zip3ZipINtNtNtBe_5slice4iter4ItermEB20_ENtB4_17SpecAdvanceBackBy",
        "20spec_advance_back_byCs4q7sHofzWXU_26rust_iterator_pair_lookups"
    );
    let called = |cpu: &str, code: &[u16], symbols: &str, others: [(usize, u16); 2]| {
        let status = check(src, code, cpu, symbols);
        assert!(
            status == Status::Proved || counts_where_the_source_computes(&status),
            "Rust 1.101, {cpu}: {status:?}"
        );
        differs(code, cpu, symbols, &format!("Rust 1.101, {cpu}"));
        for (at, other) in others {
            let mut code = code.to_vec();
            code[at] = other;
            let status = check(src, &code, cpu, symbols);
            assert!(
                matches!(status, Status::Mismatch(_)),
                "Rust 1.101, {cpu}, {other:#06x} at {at}: {status:?}"
            );
        }
    };
    let code = [
        0xb580, 0x466f, 0xe9d0, 0x2104, 0x428a, 0xd203, 0x1e4a, 0x6142, 0xf000, 0xb839, 0x2000, 0xbd80, 0xb5b0, 0xaf02,
        0xb139, 0x460c, 0x4605, 0x4628, 0xf7ff, 0xffec, 0xb110, 0x3c01, 0xd1f9, 0x2400, 0x4620, 0xbdb0, 0xb5d0, 0xaf02,
        0xb086, 0x2400, 0x9404, 0x461c, 0x4299, 0xbf38, 0x460c, 0x9000, 0xeb00, 0x0081, 0x68b9, 0x9001, 0x4668, 0x9202,
        0xeb02, 0x0283, 0x9405, 0x9203, 0xf7ff, 0xffdc, 0xb970, 0xe9dd, 0x1004, 0x4281, 0xd20a, 0xf06f, 0x0103, 0x9a02,
        0xeb01, 0x0080, 0x9900, 0x5812, 0x5808, 0xeb00, 0x40f2, 0xe000, 0x203d, 0xb006, 0xbdd0, 0x6803, 0x6880, 0xeb00,
        0x0182, 0xeb03, 0x0082, 0xbd80,
    ];
    let symbols = format!(
        "00001000 00000018 t _RNvXs0_NtNtNtCsa1AXmk2theO_{next_back}\n\
         00001018 0000001c T _RNvXs_NvNtNtNtNtCsa1AXmk2theO_{skip}\n\
         00001034 00000052 T dynamic_back\n\
         00001086 0000000e t OUTLINED_FUNCTION_0\n"
    );
    // subs r2, r1, #1 in `next_back`; subs r4, #1 in the loop.
    called("cortex-m4", &code, &symbols, [(6, 0x1e8a), (21, 0x3c02)]);
    let code = [
        0xb580, 0xaf00, 0x6902, 0x6941, 0x428a, 0xd207, 0x1e49, 0x6141, 0x6882, 0x008b, 0x18d1, 0x6800, 0x18c0, 0xbd80,
        0x2000, 0xbd80, 0xb5f8, 0xaf04, 0x2400, 0x2900, 0xd00a, 0x460d, 0x4606, 0x4630, 0xf7ff, 0xffe6, 0x2800, 0xd002,
        0x1e6d, 0xd1f8, 0xe000, 0x462c, 0x4620, 0xbdf8, 0xb5d0, 0xaf02, 0xb086, 0x2400, 0x9404, 0x4299, 0x460c, 0xd300,
        0x461c, 0x9405, 0x9202, 0x009b, 0x18d2, 0x9203, 0x9000, 0x0089, 0x1840, 0x9001, 0x4668, 0x68b9, 0xf7ff, 0xffd8,
        0x4601, 0x203d, 0x2900, 0xd10c, 0x9905, 0x9a04, 0x428a, 0xd208, 0x0088, 0x1f00, 0x9900, 0x5809, 0x9a02, 0x5810,
        0x2213, 0x41d0, 0x1840, 0xb006, 0xbdd0,
    ];
    let symbols = format!(
        "00001000 00000020 t _RNvXs0_NtNtNtCs9ihrP2E2QP1_{next_back}\n\
         00001020 00000024 T _RNvXs_NvNtNtNtNtCs9ihrP2E2QP1_{skip}\n\
         00001044 00000052 T dynamic_back\n"
    );
    // subs r1, r1, #1 in `next_back`; subs r5, r5, #1 in the loop.
    called("cortex-m0", &code, &symbols, [(6, 0x1e89), (28, 0x1ead)]);
}

#[test]
fn pair_lookups_skip_absent_fields_and_preserve_argument_effects() {
    let code = &[1, 0x20, 0x70, 0x47];
    let src = "#[no_mangle] fn f(a:&[u32])->u32 { a.iter().LOOKUP.is_none() as u32 }";
    for lookup in [
        "enumerate().nth(usize::MAX)",
        "rev().enumerate().take(0).next_back()",
        "zip(a).rev().nth_back(usize::MAX)",
        "zip(a.iter().take(0)).last()",
        "take(0).zip(a).find(|&(&x,&y)| x == y)",
    ] {
        let result = raw(&src.replace("LOOKUP", lookup), code);
        assert_eq!(result, Status::Proved, "{lookup}");
    }
    let src = r#"
        fn bump(n:&mut usize)->usize { *n += 1; *n }
        #[no_mangle] fn f(a:&[u32])->usize {
            let mut n = 0usize;
            let item = a.iter().take(0).zip(a).nth_back(bump(&mut n));
            if item.is_some() { return 99; }
            n
        }
    "#;
    assert_eq!(raw(src, code), Status::Proved);
    assert!(matches!(
        raw(&src.replace("bump(&mut n)", "0"), code),
        Status::Mismatch(_)
    ));
}

#[test]
fn pair_lookups_stop_on_a_match_and_reject_unsupported_patterns() {
    let src = r#"
        #[no_mangle] fn f()->u32 {
            let mut log = 0u32;
            let item = [2u32,3,4].iter().enumerate().find(|&(i,&v)| {
                log = log * 10 + v;
                i == 1
            });
            let Some((i,&v)) = item else { return 99; };
            log + i as u32 + v
        }
    "#;
    let code = &[27, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    let reverse = src.replace(".find(", ".rfind(");
    assert_eq!(raw(&reverse, &[47, 0x20, 0x70, 0x47]), Status::Proved);
    assert!(matches!(raw(&reverse, code), Status::Mismatch(_)));
    for invalid in [
        src.replace("|&(i,&v)|", "|&(i,&v,_)|"),
        src.replace("|&(i,&v)|", "|(i,&v)|"),
        src.replace("Some((i,&v))", "Some((&i,&v))"),
        src.replace("Some((i,&v))", "Some((i,&v,_))"),
        src.replace("Some((i,&v))", "Some((ref i,&v))"),
        src.replace(".enumerate()", ".enumerate().enumerate()"),
        src.replace(".enumerate()", ".enumerate().zip(1u32..3)"),
        reverse.replace(".enumerate()", ".filter(|&&v| v != 2).enumerate()"),
        "#[no_mangle] fn f()->u32 { [1u32].iter().find_map(|&v| Some((v,v,v))).is_some() as u32 }".into(),
        "#[no_mangle] fn f()->u32 { [1u32].iter().find_map(|&v| Some((v,(v,v)))).is_some() as u32 }".into(),
        format!("trait Shadow {{fn find(self);}} {src}"),
    ] {
        let result = raw(&invalid, code);
        assert!(matches!(result, Status::Unsupported(_)), "{invalid} {result:?}");
    }
}

#[test]
fn thumb_iterator_reduction_and_key_selection() {
    thumb_mutants_at(
        "rust_iterator_selection.rs",
        &["2", "s", "z"],
        &[
            ("reduce_word", "x.rotate_left(5)", "x.rotate_left(6)"),
            ("reduce_filtered", "v < 13", "v <= 13"),
            ("reduce_ref", "*x < *y", "*x > *y"),
            ("smallest_key", "x & 7", "x & 3"),
            ("greatest_key", "x >> 3", "x >> 4"),
            ("key_order", "x ^ calls", "x + calls"),
            ("bool_key", "v == 37", "v == 38"),
            ("reduced_range", "(1u32..4)", "(1u32..3)"),
            ("compare_masked", "x & 15", "x & 31"),
            ("compare_signed", "y.cmp(x)", "x.cmp(y)"),
            ("compare_filtered", "log.rotate_left(7) ^ x", "log.rotate_left(7) ^ y"),
        ],
    );
}

#[test]
fn reduction_seeds_from_the_first_accepted_item() {
    let src = r#"
        #[no_mangle] fn f()->u32 {
            let mut calls = 0u32;
            let x = [2u32, 4, 7, 8].iter().copied().filter(|&x| x > 3)
                .reduce(|a, b| { calls += 1; a + b });
            x.unwrap_or(11) + calls * 10
        }
    "#;
    let code = &[39, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    let singleton = src.replace("x > 3", "x > 7");
    assert_eq!(raw(&singleton, &[8, 0x20, 0x70, 0x47]), Status::Proved);
    let empty = src.replace("x > 3", "x > 8");
    assert_eq!(raw(&empty, &[11, 0x20, 0x70, 0x47]), Status::Proved);
    let panic = src.replace("a + b", "a / (b - b)");
    assert!(matches!(raw(&panic, code), Status::Unsupported(_)));
    for invalid in [
        src.replace("a + b", "a == b"),
        src.replace("|a, b|", "|a|"),
        format!("trait T {{ fn reduce(self); }} {src}"),
    ] {
        assert!(matches!(raw(&invalid, code), Status::Unsupported(_)), "{invalid}");
    }
}

#[test]
fn key_selection_computes_once_and_retains_the_correct_tie() {
    let src = r#"
        #[no_mangle] fn f()->u32 {
            let mut calls = 0u32;
            let best = [5u32, 9, 13].iter().min_by_key(|&&x| { calls += 1; x & 3 });
            best.copied().unwrap_or(7) + calls * 10
        }
    "#;
    let code = &[35, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    let max = src.replace("min_by_key", "max_by_key");
    assert!(matches!(raw(&max, code), Status::Mismatch(_)));
    assert_eq!(raw(&max, &[43, 0x20, 0x70, 0x47]), Status::Proved);
    let reverse = max.replace(".max_by_key", ".rev().max_by_key");
    assert_eq!(raw(&reverse, code), Status::Proved);
    let empty = src.replace(".min_by_key", ".take(0).min_by_key");
    assert_eq!(raw(&empty, &[7, 0x20, 0x70, 0x47]), Status::Proved);
    for invalid in [
        src.replace("x & 3", "x as f32"),
        src.replace("x & 3", "(x,x)"),
        src.replace("x & 3", "x / (x - x)"),
        format!("trait T {{ fn min_by_key(self); }} {src}"),
    ] {
        assert!(matches!(raw(&invalid, code), Status::Unsupported(_)), "{invalid}");
    }
}

#[test]
fn iterator_comparators_see_the_previous_winner_and_skip_the_seed() {
    let src = r#"
        #[no_mangle] fn f()->u32 {
            let mut log = 0u32;
            let best = [5u32, 9, 13].iter().min_by(|&&x, &&y| {
                log = log * 10 + x;
                (x & 3).cmp(&(y & 3))
            });
            best.copied().unwrap_or(7) + log
        }
    "#;
    let check = |src: &str, n| assert_eq!(raw(src, &[n, 0x20, 0x70, 0x47]), Status::Proved, "{src}");
    // Equal keys. min_by keeps 5 twice, max_by replaces it with 9 and then 13.
    check(src, 60);
    let max = src.replace(".min_by", ".max_by");
    check(&max, 72);
    check(&max.replace(".max_by", ".rev().max_by"), 144);
    check(&src.replace(".min_by", ".take(0).min_by"), 7);
    check(&src.replace(".min_by", ".take(1).min_by"), 5);
    let panic = src.replace("x & 3", "x / (y - y)");
    check(&panic.replace(".min_by", ".take(1).min_by"), 5);
    for invalid in [
        panic,
        src.replace("(x & 3).cmp(&(y & 3))", "x < y"),
        src.replace("|&&x, &&y|", "|&&x|"),
        format!("trait T {{ fn min_by(self); }} {src}"),
    ] {
        let result = raw(&invalid, &[60, 0x20, 0x70, 0x47]);
        assert!(matches!(result, Status::Unsupported(_)), "{invalid} {result:?}");
    }
}

#[test]
fn thumb_slice_searches() {
    thumb_mutants_at(
        "rust_search.rs",
        &["2", "s", "z"],
        &[
            ("includes", "a.contains(&x)", "a.contains(&x.wrapping_add(1))"),
            ("member", "a.contains(&17)", "a.contains(&18)"),
            ("search", "i + 21", "i + 22"),
            ("reverse", "key.cmp(v)", "v.cmp(&key)"),
            ("low_bits", "x & 7", "x & 3"),
            ("split", "|&v| v < x", "|&v| v <= x"),
            ("calls", "rotate_left(7)", "rotate_left(8)"),
            ("duplicates", "calls + 1", "calls + 2"),
            ("view", "[1..4]", "[1..3]"),
        ],
    );
}

#[test]
fn slice_search_observes_probe_order_and_evaluates_the_target_once() {
    let check = |src: &str, result| assert_eq!(raw(src, &[result, 0x20, 0x70, 0x47]), Status::Proved, "{src}");
    // The probes of a three-element slice with three equal keys are
    // indices 1, 2 and 2. The last probe selects the result.
    let src = r#"
        #[no_mangle] fn f()->u32 {
            let mut calls = 0u32;
            let mut targets = 0u32;
            let result = [1u32, 2, 3].binary_search_by_key(
                &{ targets += 1; 0u32 },
                |&x| { calls = calls * 4 + x; 0u32 },
            );
            match result {
                Ok(i) => calls + i as u32 + targets * 100,
                Err(i) => i as u32 + targets * 10,
            }
        }
    "#;
    check(src, 149);
    check(&src.replace("[1u32, 2, 3]", "[1u32]"), 101);
    check(&src.replace("[1u32, 2, 3]", "[1u32, 2, 3][0..0]"), 10);
    let search = "#[no_mangle] fn f()->usize { [2u32, 4, 6].partition_point(|&v| v <= 4) }";
    check(search, 2);
    check(&search.replace("v <= 4", "v < 2"), 0);
    check(&search.replace("v <= 4", "v < 7"), 3);
    let keyed = r#"
        #[no_mangle] fn f()->usize {
            match [1u16, 2, 3].binary_search_by_key(&3, |&v| v + 1) {
                Ok(i) => i, Err(i) => i + 10,
            }
        }
    "#;
    check(keyed, 1);
    check(&keyed.replace("&3, |&v| v + 1", "&7u16, |_| 10"), 10);
    let contains = "#[no_mangle] fn f()->bool { [1u32, 2, 3].contains(&2) }";
    check(contains, 1);
    check(&contains.replace(".contains", "[0..0].contains"), 0);
    for bad in [
        search.replace("v <= 4", "v"),
        keyed.replace("binary_search_by_key(&3, |&v| v + 1)", "binary_search_by(|&v| v <= 4)"),
        keyed.replace("binary_search_by_key(&3, |&v| v + 1)", "binary_search(&4u32)"),
        keyed.replace("&3, |&v| v + 1", "&3u32, |&v| v + 1"),
        contains.replace("&2", "2u32"),
        format!("trait Shadow {{ fn partition_point(self); }} {search}"),
    ] {
        let status = raw(&bad, &[2, 0x20, 0x70, 0x47]);
        assert!(matches!(status, Status::Unsupported(_)), "{bad} {status:?}");
    }
}

#[test]
fn thumb_sorted_slices_and_iterators() {
    thumb_mutants_at(
        "rust_sorted.rs",
        &["2", "s", "z"],
        &[
            ("ascending", "a.is_sorted()", "a.iter().rev().is_sorted()"),
            ("strict", "x < y", "x <= y"),
            ("reverse_keys", "x & 7", "x & 3"),
            ("until_inversion", "x >= y", "x > y"),
            ("filtered", "x != 17", "x != 18"),
            ("count_keys", "calls += 1", "calls += 2"),
        ],
    );
}

#[test]
fn sortedness_skips_missing_pairs_and_stops_at_the_first_inversion() {
    let src = r#"
        #[no_mangle] fn f()->u32 {
            let mut keys = 0u32;
            let mut visits = 0u32;
            let ok = [3u32, 3, 1, 9].iter().inspect(|_| { visits += 1; })
                .is_sorted_by_key(|&x| { keys += 1; x });
            visits * 10 + keys + ok as u32
        }
    "#;
    let check = |src: &str, n| assert_eq!(raw(src, &[n, 0x20, 0x70, 0x47]), Status::Proved, "{src}");
    check(src, 33);
    check(&src.replace(".inspect", ".take(0).inspect"), 1);
    check(&src.replace(".inspect", ".take(1).inspect"), 12);
    let compare = src.replace(
        "is_sorted_by_key(|&x| { keys += 1; x }",
        "is_sorted_by(|&&x, &&y| { keys += 1; x <= y }",
    );
    check(&compare, 32);
    check(&compare.replace(".inspect", ".take(1).inspect"), 11);
    check(&compare.replace("x <= y", "x < y"), 21);
    for invalid in [
        compare.replace("x <= y", "x.cmp(&y)"),
        compare.replace("x <= y", "x / (y - y) == 1"),
        format!("trait Shadow {{ fn is_sorted_by_key(self); }} {src}"),
    ] {
        let result = raw(&invalid, &[33, 0x20, 0x70, 0x47]);
        assert!(matches!(result, Status::Unsupported(_)), "{invalid} {result:?}");
    }
}

#[test]
fn sorted_helper_requires_its_actual_instructions() {
    let src = "#[no_mangle] fn f()->bool { [3u32, 4].iter().is_sorted_by_key(|&x| x) }";
    let prog = cverif::rust::parse_text("input.rs", src).unwrap();
    let name = "_ZN4core4iter6traits8iterator8Iterator12is_sorted_by17hca885e82ff66a107E";
    let names = format!("1000 8 T f\n1008 4 T {name}\n");
    // push {r4,lr}; bl 0x1008; pop {r4,pc}; movs r0,#n; bx lr
    let check = |n| {
        let code = [0x10, 0xb5, 0, 0xf0, 1, 0xf8, 0x10, 0xbd, n, 0x20, 0x70, 0x47];
        let image = Image::from_raw(&code, 0x1000, &names).unwrap();
        verify(&prog, &image, &Options::default()).funcs.remove(0).status
    };
    assert_eq!(check(1), Status::Proved);
    assert!(matches!(check(0), Status::Mismatch(_)));
}

#[test]
fn sorted_slice_comparisons_borrow_the_actual_elements() {
    let src = r#"
        #[no_mangle] fn f(a: &[u32; 2])->u32 {
            a.is_sorted_by(|x,y| core::ptr::eq(x,&a[0]) && core::ptr::eq(y,&a[1])) as u32
        }
    "#;
    let one = &[1, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, one), Status::Proved);
    assert!(matches!(raw(&src.replace("&a[0]", "&a[1]"), one), Status::Mismatch(_)));
}

#[test]
fn thumb_fallible_iterator_consumers() {
    thumb_mutants_at(
        "rust_iterator_try.rs",
        &["2", "s", "z"],
        &[
            ("try_sum", "n.checked_add(x)", "n.checked_sub(x)"),
            ("try_back", "try_rfold(0u32", "try_fold(0u32"),
            ("try_result", "Err(-17)", "Err(-18)"),
            ("try_error", "e ^ 47", "e ^ 48"),
            ("try_visit", "v == 53", "v == 54"),
            ("try_write", "*x += 7", "*x += 8"),
            ("try_unit", "x != 61", "x != 62"),
            ("try_pair", "unwrap_or(67)", "unwrap_or(68)"),
            ("try_filtered", "x != 71", "x != 72"),
        ],
    );
}

#[test]
fn fallible_consumers_return_the_first_error_and_stop_prior_adapters() {
    let src = r#"
        #[no_mangle] fn f()->u32 {
            let mut mapped = 0u32;
            let mut calls = 0u32;
            let result = [1u32, 3, 5, 0].iter().map(|&v| {
                mapped += 1;
                15 / v
            }).try_for_each(|v| -> Result<(), u32> {
                calls += 1;
                if v < 10 { return Err(v); }
                Ok(())
            });
            mapped * 50 + calls * 10 + result.unwrap_err()
        }
    "#;
    // The second item fails with Err(5). A later error or division by
    // zero in the mapper must never be reached.
    let code = &[125, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    let later = src.replace("v < 10", "v < 5");
    assert!(matches!(raw(&later, code), Status::Mismatch(_)));
    assert_eq!(raw(&later, &[183, 0x20, 0x70, 0x47]), Status::Proved);
    let panic = src.replace("v < 10", "v < 3");
    assert!(matches!(raw(&panic, code), Status::Unsupported(_)));
    let option = r#"
        #[no_mangle] fn f()->u32 {
            let mut calls = 0u32;
            let result = [1u32, 2, 3].iter().try_rfold(6u32, |n, &x| -> Option<u32> {
                calls += 1;
                let y = n.checked_sub(x * 2)?;
                Some(y + 1)
            });
            result.unwrap_or(9) + calls
        }
    "#;
    assert_eq!(raw(option, &[11, 0x20, 0x70, 0x47]), Status::Proved);
    assert_eq!(
        raw(&option.replace("try_rfold", "try_fold"), &[12, 0x20, 0x70, 0x47]),
        Status::Proved
    );
}

#[test]
fn empty_try_fold_evaluates_the_initializer_and_preserves_unit() {
    let src = r#"
        #[no_mangle] fn f()->u32 {
            let mut n = 0u32;
            let result = [0u32].iter().take(0).try_fold(
                { n += 3; () },
                |(), &v| -> Result<(), ()> { n += 7; if v == 0 { Err(()) } else { Ok(()) } }
            );
            n + (result.is_ok() as u32)
        }
    "#;
    let code = &[4, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    let item = src.replace("take(0)", "take(1)");
    assert_eq!(raw(&item, &[10, 0x20, 0x70, 0x47]), Status::Proved);
    let fold = "#[no_mangle] fn f()->u32 { [3u32].iter().try_fold(1u32, |n, &x| Some(n+x)).unwrap() }";
    assert_eq!(raw(fold, code), Status::Proved);
    for invalid in [
        fold.replace("Some(n+x)", "n+x"),
        fold.replace("Some(n+x)", "Some(())"),
        fold.replace("|n, &x|", "|(), &x|"),
        fold.replace("try_fold(1u32, |n, &x| Some(n+x))", "try_for_each(|&x| Some(x))"),
        format!("trait T {{ fn try_fold(self); }} {fold}"),
    ] {
        assert!(matches!(raw(&invalid, code), Status::Unsupported(_)), "{invalid}");
    }
}

#[test]
fn thumb_irrefutable_let_patterns() {
    thumb_mutants(
        "rust_destructure.rs",
        &[
            ("borrowed_packet", "bytes: [_, b, ..]", "bytes: [b, _, ..]"),
            ("copied_triple", "Triple(x, y, ..)", "Triple(x, .., y)"),
            ("update_packet", "*last ^= x", "*last += x"),
            ("borrowed_array", "*tail ^ k", "*tail + k"),
            ("nested_values", "b.rotate_left(5)", "b.rotate_left(6)"),
            ("local_array", "*a += b", "*a -= b"),
            ("tuple_rest", "b.rotate_left(7)", "b.rotate_left(8)"),
            ("rename_member", "Triple(_, b, _)", "Triple(b, _, _)"),
            ("typed_array", "[17, 255]", "[18, 255]"),
            ("rhs_order", "x += 19", "x += 20"),
            ("explicit_borrow", "*alias ^= 23", "*alias ^= 24"),
        ],
    );
}

#[test]
fn let_patterns_evaluate_effectful_places_and_ignored_fields_once() {
    let src = r#"
        fn bump(n: &mut usize) -> usize { *n += 1; *n - 1 }
        #[no_mangle] fn f(x:u32)->u32 {
            let mut n = 0usize;
            let mut a = [x, 7];
            let ref mut field = a[bump(&mut n)];
            *field ^= n as u32;
            a[0] ^ 1
        }
    "#;
    let code = &[0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    assert!(matches!(raw(&src.replace("a[0]", "a[1]"), code), Status::Mismatch(_)));
    let ignored = r#"
        fn values(n:&mut u32) -> [u32; 2] { *n += 1; [*n, *n] }
        #[no_mangle] fn f(mut x:u32)->u32 {
            let [_, ..] = values(&mut x);
            let (a, _, c) = (x, { x += 3; x }, x);
            a ^ c ^ x
        }
    "#;
    let one = &[1, 0x30, 0x70, 0x47];
    assert_eq!(raw(ignored, one), Status::Proved);
    let changed = ignored.replace("values(&mut x);", "[x, x];");
    assert!(matches!(raw(&changed, one), Status::Mismatch(_)));
    let annotated = "#[no_mangle] fn f(x:u32)->u32 { let (x, y): (u32,u32) = (x,0); x ^ y }";
    assert_eq!(raw(annotated, code), Status::Proved);
}

#[test]
fn invalid_or_ambiguous_let_patterns_are_rejected() {
    for statement in [
        "let (a, .., ..) = (x, x, x);",
        "let (x, x) = (x, x);",
        "let (a, b) = [x, x];",
        "let [a, b] = [x, x, x];",
        "let [a, b, .., c] = [x, x];",
        "let [0, ..] = [x, x];",
        "let [KEY, ..] = [x, x];",
        "let Bad { a, .. } = p;",
        "let P { a } = p;",
        "let P { a, a: b, .. } = p;",
        "let P { .., b } = p;",
        "let P { ref a, .. } = p;",
        "let (ref a, _, _) = (x, 0u8, x);",
        "let [mut y, _] = &[x, x];",
    ] {
        let src = format!(
            "const KEY:u32=0; struct P {{ a:u32, b:u32 }} struct Bad {{a:u32}}
             #[no_mangle] fn f(x:u32)->u32 {{ let p = P {{ a:x, b:x }}; {statement} x }}"
        );
        let status = raw(&src, &[0x70, 0x47]);
        assert!(matches!(status, Status::Unsupported(_)), "{statement}: {status:?}");
    }
}

#[test]
fn thumb_tuple_pattern_borrows() {
    thumb_mutants(
        "rust_tuple_borrows.rs",
        &[
            ("original_pair", "rotate_left(7)", "rotate_left(8)"),
            ("update_pair", "x ^ (*a as u32)", "x + (*a as u32)"),
            ("dereferenced_pair", "*lo ^= hi", "*lo += hi"),
            ("local_reference", "19u32", "18u32"),
            ("borrowed_triple", "rotate_right(9)", "rotate_right(10)"),
            ("temporary_pair", "x += 13", "x += 14"),
            ("conditional_temporary", "x < y", "x > y"),
            ("from_call", "rotate_left(3)", "rotate_left(4)"),
            ("value_block", "wrapping_add(23)", "wrapping_add(22)"),
            ("borrowed_block", "wrapping_add(31)", "wrapping_add(30)"),
        ],
    );
}

#[test]
fn tuple_pattern_borrows_preserve_places_and_report_offsets() {
    let simple = "#[no_mangle] fn f(x:u32)->u32 { let (ref a, _) = (x, x); *a }";
    assert_eq!(raw(simple, &[0x70, 0x47]), Status::Proved);
    let src = r#"
        #[no_mangle] fn f(x:u32) -> u32 {
            let mut pair = (1u8, x);
            let (ref a, ref mut b) = (pair);
            *b = (*b).wrapping_add(*a as u32);
            pair.1
        }
    "#;
    let code = &[0x01, 0x30, 0x70, 0x47]; // adds r0, #1; bx lr
    let p = cverif::rust::parse_text("local.rs", src).unwrap();
    let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    let f = verify(&p, &image, &Options::default()).funcs.remove(0);
    assert_eq!(f.status, Status::Proved);
    assert!(
        f.assumes
            .iter()
            .any(|s| s.contains("byte offsets [0, 4]") && s.contains("size=8 align=4"))
    );
    // A block produces a temporary copy. Updating it must leave pair intact.
    let copied = src.replace("= (pair)", "= { pair }");
    assert!(matches!(raw(&copied, code), Status::Mismatch(_)));
    assert_eq!(raw(&copied, &[0x70, 0x47]), Status::Proved);
}

#[test]
fn tuple_pattern_borrows_require_known_storage() {
    let code = &[0x70, 0x47];
    for statement in [
        "let (ref a, ..) = (0u8, x, 1u8);",
        "let (a, ..) = &(x, 0u16, x);",
        "let (ref a, _) = (x, (x, x));",
        "let (ref a, _) = (x, &x);",
        "let (ref a, _) = (3u32, 7u32);",
        "let (a, _) = &(3u32, 7u32);",
        "let (ref a, _) = &(x, x);",
        "let (a, mut b) = &mut (x, x);",
        "let t = (x, x); let (ref a, _) = t; let n = core::mem::size_of_val(&t);",
    ] {
        let src = format!("#[no_mangle] fn f(x:u32)->u32 {{ {statement} x }}");
        let status = raw(&src, code);
        assert!(matches!(status, Status::Unsupported(_)), "{statement}: {status:?}");
    }
    // A local layout assumption cannot authorize a reference crossing
    // the function boundary, even when the field widths coincide.
    let src = "fn read<T:Copy>(v:&T)->T { *v }
        #[no_mangle] fn f(x:u32)->u32 {
            let p = (x,x); let (ref a, _) = p; read(&p).0
        }";
    assert!(matches!(raw(src, code), Status::Unsupported(_)));
    let src = "#[no_mangle] fn f(v:&(u32,u32))->u32 { let (a,b) = v; *a }";
    assert!(matches!(raw(src, code), Status::Unsupported(_)));
}

#[test]
fn thumb_array_rest_bindings() {
    thumb_mutants(
        "rust_array_rest.rs",
        &[
            ("read_middle", "mid[1].rotate_left(3)", "mid[0].rotate_left(3)"),
            ("update_middle", "mid[2] += 7", "mid[1] += 7"),
            ("update_local", "rest[0] += 11", "rest[1] += 11"),
            ("copy_middle", "rest[0] += 17", "rest[0] += 18"),
            ("empty_middle", "empty @ .., _", "empty @ .."),
        ],
    );
}

#[test]
fn named_array_rest_requires_one_known_length() {
    let code = &[3, 0x20, 0x70, 0x47];
    let src = "#[no_mangle] fn f(a:&[u32; 5])->usize { let &[_, ref mid @ .., _] = a; mid.len() }";
    assert_eq!(raw(src, code), Status::Proved);
    for bad in [
        src.replace("ref mid @ .., _", "ref mid @ .., .."),
        src.replace("ref mid @ .., _", "ref mid @ .., other @ .."),
        src.replace("&[_, ref mid @ .., _]", "[_,mid @ ..,_]")
            .replace("u32; 5", "u32"),
        src.replace("u32; 5", "u32; 65536").replace("ref mid", "mid"),
        src.replace("mid.len()", "mid[3] as usize"),
    ] {
        assert!(matches!(raw(&bad, code), Status::Unsupported(_)), "{bad}");
    }
}

#[test]
fn thumb_slice_conversions() {
    thumb_mutants(
        "rust_slice_conversion.rs",
        &[
            ("packet", "a[1..5]", "a[2..6]"),
            ("guarded", "a.len() < 4", "a.len() <= 4"),
            ("exactly_four", "        9", "        8"),
            ("words", "pair[1].rotate_left(1)", "pair[1].rotate_left(3)"),
            ("borrowed", "&a[2..]", "&a[..2]"),
            ("change", "pair[1] = x", "pair[0] = x"),
            ("fallback", "unwrap_or([0; 4])", "unwrap_or([1; 4])"),
            ("optional", "from_be_bytes(data)", "from_le_bytes(data)"),
            ("array_tail", "a[1..].try_into()", "a[..4].try_into()"),
            ("eager", "a[1] = 8", "a[1] = 7"),
        ],
    );
}

#[test]
fn slice_conversion_requires_exact_length_even_if_unused() {
    let code = &[0x70, 0x47];
    let exact = "#[no_mangle] fn f(x:u32, a:&[u8])->u32 {
        if a.len() == 4 { let _: [u8;4] = a.try_into().unwrap(); }
        x
    }";
    assert_eq!(raw(exact, code), Status::Proved);
    for condition in ["a.len() >= 4", "a.len() < 4", "true"] {
        let status = raw(&exact.replace("a.len() == 4", condition), code);
        assert!(matches!(status, Status::Unsupported(_)), "{condition}: {status:?}");
    }
    let short = "#[no_mangle] fn f(x:u32,a:&[u8;3])->u32 {
        let _: [u8;4] = a[..].try_into().expect(\"four\");
        x
    }";
    assert!(matches!(raw(short, code), Status::Unsupported(_)));
    let unchecked = short.replace("a:&[u8;3]", "a:&[u8]").replace("a[..]", "a[..4]");
    assert!(matches!(raw(&unchecked, code), Status::Unsupported(_)));
    let recover = short.replace("expect(\"four\")", "unwrap_or([0;4])");
    assert_eq!(raw(&recover, code), Status::Proved);
}

#[test]
fn slice_conversion_checks_method_resolution_and_types() {
    let code = &[0x70, 0x47];
    let f = "#[no_mangle] fn f(x:u32)->u32 {
        let a = [x];
        let b: [u32;1] = a[..].try_into().unwrap();
        b[0]
    }";
    for prefix in [
        "",
        "use core::convert::TryInto;",
        "use std::convert::TryInto as Convert;",
    ] {
        assert_eq!(raw(&format!("{prefix} {f}"), code), Status::Proved, "{prefix}");
    }
    for prefix in [
        "trait T { fn try_into(self) -> u32; }",
        "trait T { fn r#try_into(self) -> u32; }",
        "trait T { fn unwrap(self) -> u32; }",
        "use other::TryInto;",
        "use other::TryInto as _;",
        "use other as core; use core::convert::TryInto;",
        "use other as std; use std::convert::TryInto;",
    ] {
        let status = raw(&format!("{prefix} {f}"), code);
        assert!(matches!(status, Status::Unsupported(_)), "{prefix}: {status:?}");
    }
    for change in [
        f.replace("a[..]", "(&a)"),
        f.replace("a[..]", "\"abcd\""),
        f.replace("[u32;1]", "[u8;1]"),
        f.replace("try_into()", "try_into(1)"),
        f.replace("unwrap()", "unwrap(1)"),
        f.replace("unwrap()", "expect(123u32)"),
        f.replace("unwrap()", "ok()?"),
    ] {
        let status = raw(&change, code);
        assert!(matches!(status, Status::Unsupported(_)), "{change}: {status:?}");
    }
    assert_eq!(raw(&f.replace("a[..]", "a"), code), Status::Proved);
    let borrowed = f.replace("[u32;1]", "&[u32;1]").replace("a[..]", "(&a)");
    assert_eq!(raw(&borrowed, code), Status::Proved);
}

#[test]
fn slice_conversion_saves_input_once_before_eager_arguments() {
    let f = r#"
        #[no_mangle] fn f(x:u32)->u32 {
            let mut a = [x, 0];
            let mut count = 0u32;
            let b: [u32;1] = a[..{count += 1; 1usize}].try_into().expect({
                a[0] = 7;
                "one"
            });
            b[0] ^ a[0] ^ count
        }
    "#;
    let identity = &[0x70, 0x47];
    assert_eq!(raw(&f.replace("= 7", "= 1"), identity), Status::Proved);
    assert!(matches!(raw(f, identity), Status::Mismatch(_)));
}

#[test]
fn thumb_explicit_conversions() {
    thumb_mutants(
        "rust_explicit_conversion.rs",
        &[
            ("explicit_array", "&a[1..5]", "&a[..4]"),
            ("explicit_alias", "[5; 4]", "[6; 4]"),
            ("explicit_borrow", "expect(\"three\")[1]", "expect(\"three\")[0]"),
            ("explicit_write", "pair[1] = value", "pair[0] = value"),
            ("explicit_temp", "&a[2..]", "&a[..2]"),
            ("explicit_option", "from_ne_bytes(bytes)", "from_be_bytes(bytes)"),
            ("explicit_into", "unwrap()[2]", "unwrap()[0]"),
            ("convertible", ".is_ok()", ".is_err()"),
            ("wrong_length", "[u16; 2]>::try_from(a)", "[u16; 3]>::try_from(a)"),
        ],
    );
}

#[test]
fn explicit_conversions_check_trait_paths_and_qualified_inputs() {
    let f = "#[no_mangle] fn f(x:u32)->u32 {
        let a = [x];
        <[u32;1] as TryFrom<&[u32]>>::try_from(&a).unwrap()[0]
    }";
    let code = &[0x70, 0x47];
    assert_eq!(raw(f, code), Status::Proved);
    for root in ["core", "std"] {
        let qualified = f.replace("TryFrom", &format!("{root}::convert::TryFrom"));
        assert_eq!(raw(&qualified, code), Status::Proved, "{qualified}");
        let alias = format!("use {root}::convert::TryFrom as T; {}", f.replace("TryFrom", "T"));
        assert_eq!(raw(&alias, code), Status::Proved, "{alias}");
        let shadow = format!("mod {root} {{}} {qualified}");
        assert!(matches!(raw(&shadow, code), Status::Unsupported(_)), "{shadow}");
    }
    let simple = f.replace(" as TryFrom<&[u32]>", "").replace("&a)", "&a[..])");
    assert_eq!(raw(&simple, code), Status::Proved);
    for changed in [
        f.replace("TryFrom", "other::TryFrom"),
        f.replace("TryFrom", "other::core::convert::TryFrom"),
        f.replace("TryFrom", "core::hash::Hash"),
        f.replace("TryFrom", "TryInto"),
        f.replace("&[u32]", "&[u16]"),
        f.replace("try_from(&a)", "try_from(&a, &a)"),
        f.replace("try_from(&a)", "try_into(&a)"),
        simple.replace("[u32;1]", "[u32;2]"),
        format!("trait Other {{ fn try_from(a:&[u32])->[u32;1]; }} {simple}"),
        format!("trait Other {{ fn r#try_from(a:&[u32])->[u32;1]; }} {simple}"),
        format!("trait TryFrom<T> {{ fn try_from(a:T)->[u32;1]; }} {f}"),
        format!("use other::TryFrom; {simple}"),
    ] {
        let status = raw(&changed, code);
        assert!(matches!(status, Status::Unsupported(_)), "{changed}: {status:?}");
    }
}

#[test]
fn thumb_native_slice_returns() {
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        thumb_fixture_target("rust_slice_returns.rs", target, |level, src, image, report| {
            for f in &report.funcs {
                if f.status != Status::Proved {
                    eprintln!("{target} at {level} {}: {:?}", f.name, f.status);
                }
            }
            for (name, old, changed) in [
                ("inside", "&a[1..4]", "&a[2..5]"),
                ("inside", "&a[1..4]", "&a[1..5]"),
                ("words", "&a[2..]", "&a[1..]"),
                ("empty", "&a[4..]", "&a[3..3]"),
                ("update", "a[0] = value", "a[1] = value"),
                ("update", "&mut a[1..]", "&mut a[..3]"),
                ("choose", "if select", "if !select"),
                ("text", "    s\n", "    &s[..0]\n"),
                ("bytes", "s.as_bytes()", "&s.as_bytes()[..0]"),
                ("floats", "&a[3..7]", "&a[2..6]"),
                ("greeting", "hello", "hello!"),
                ("greeting", "hello", "jello"),
                ("marker", "wire", "wires"),
                ("middle_byte", "middle(a)[1]", "middle(a)[0]"),
                ("local", "middle(&data)[0]", "middle(&data)[1]"),
                ("prefix", "n & 3", "n & 2"),
                ("indexed", "a[index & 3]", "a[index & 2]"),
                ("by_data", "key[0] & 3", "key[0] & 2"),
            ] {
                let f = report.funcs.iter().find(|f| f.name == name).unwrap();
                assert_eq!(f.status, Status::Proved, "{target} at {level} {name}");
                assert!(
                    f.assumes
                        .iter()
                        .any(|a| a.contains("Rust native slice") && a.contains("r0") && a.contains("r1")),
                    "{f:?}"
                );
                assert!(src.contains(old));
                let p = cverif::rust::parse_text("slices.rs", &src.replace(old, changed)).unwrap();
                let mut opts = Options::default();
                opts.only.push(name.into());
                let altered = verify(&p, image, &opts);
                let f = altered.funcs.iter().find(|f| f.name == name).unwrap();
                assert!(matches!(f.status, Status::Mismatch(_)), "{target} at {level} {f:?}");
            }
            let p = cverif::rust::parse_text("slices.rs", src).unwrap();
            let mut opts = Options::default();
            for (name, secret) in [
                ("inside", "a"),
                ("prefix", "n"),
                ("update", "value"),
                ("text", "*s"),
                ("indexed", "index"),
                ("by_data", "*key"),
            ] {
                opts.only.push(name.into());
                opts.ct.funcs.push((name.into(), vec![secret.into()]));
            }
            cverif::ct::validate(&p, &opts.ct).unwrap();
            let checked = verify(&p, image, &opts);
            for (name, public) in [("inside", false), ("prefix", false), ("update", true), ("text", true)] {
                let f = checked.funcs.iter().find(|f| f.name == name).unwrap();
                assert_eq!(f.status, Status::Proved, "{f:?}");
                let ct = f.constant_time.as_ref().unwrap();
                assert_eq!(ct.claim, "proved", "{f:?}");
                assert_eq!(ct.public_return, public, "{f:?}");
            }
            for name in ["indexed", "by_data"] {
                let f = checked.funcs.iter().find(|f| f.name == name).unwrap();
                assert!(matches!(f.status, Status::CtViolation(_)), "{f:?}");
            }
        });
    }
}

#[test]
fn slice_returns_check_both_registers_even_for_empty_views() {
    let identity = &[0x70, 0x47];
    let set_len = &[0, 0x21, 0x70, 0x47];
    let increment = &[1, 0x30, 0x70, 0x47];
    for ty in ["&[u8]", "&mut [u8]", "&[u32]", "&[f64]", "&str"] {
        let f = format!("#[no_mangle] fn f(a:{ty})->{ty}{{a}}");
        assert_eq!(raw(&f, identity), Status::Proved, "{f}");
        for code in [set_len.as_slice(), increment.as_slice()] {
            assert!(matches!(raw(&f, code), Status::Mismatch(_)), "{f}");
        }
        let c_abi = f.replace("fn f", "extern \"C\" fn f");
        assert!(matches!(raw(&c_abi, identity), Status::Unsupported(_)), "{c_abi}");
    }
    let f = "#[no_mangle] fn f<'a>(a:&'a [u8;3])->&'a [u8]{&a[..0]}";
    assert_eq!(raw(f, set_len), Status::Proved);
    assert!(matches!(
        raw(&f.replace("[..0]", "[1..1]"), set_len),
        Status::Mismatch(_)
    ));
    let unchecked = "#[no_mangle] fn f(a:&[u8])->&[u8]{&a[..4]}";
    assert!(matches!(raw(unchecked, &[4, 0x21, 0x70, 0x47]), Status::Unsupported(_)));
}

#[test]
fn inlined_raw_slice_lengths_stay_unconstrained() {
    let src = r#"
        unsafe fn view(p:*mut u8,n:usize) -> &'static mut [u8] {
            unsafe { core::slice::from_raw_parts_mut(p,n) }
        }
        #[no_mangle] unsafe fn f(p:*mut u8,n:usize) -> usize {
            unsafe { view(p,n) }.len()
        }
    "#;
    // mov r0,r1; bx lr. The inlined helper carries the caller's entire
    // length, just like constructing a local slice in f.
    let good = &[0x08, 0x46, 0x70, 0x47];
    assert_eq!(raw(src, good), Status::Proved);
    // lsls r0,r1,#1; lsrs r0,r0,#1; bx lr. Dropping bit 31 would
    // incorrectly pass if the internal view narrowed the input range.
    let truncated = &[0x48, 0x00, 0x40, 0x08, 0x70, 0x47];
    assert!(matches!(raw(src, truncated), Status::Mismatch(_)));
    let escaped = src.replace("-> usize", "-> &'static mut [u8]").replace(".len()", "");
    assert!(matches!(raw(&escaped, &[0x70, 0x47]), Status::Unsupported(ref why) if why.contains("isize::MAX")));
}

#[test]
fn slice_returns_reject_expired_storage_and_invalid_byte_lengths() {
    let one = &[1, 0x20, 0x70, 0x47];
    let f = r#"
        fn view(x:u8) -> &'static [u8] {
            let local = [x];
            unsafe { core::slice::from_raw_parts(local.as_ptr(), 1) }
        }
        #[no_mangle] fn f(x:u8) -> usize { view(x).len() }
    "#;
    let bad = raw(f, one);
    assert!(
        matches!(bad,Status::Unsupported(ref msg) if msg.contains("expired local")),
        "{bad:?}"
    );
    let valid = f.replace("local.as_ptr()", "b\"z\".as_ptr()");
    assert_eq!(raw(&valid, one), Status::Proved);
    // A raw view can be constructed from arbitrary values. Its caller
    // cannot assume that an unchecked returned length fits in isize.
    let f = r#"
        #[no_mangle] unsafe fn f(p:*const u16,n:usize) -> &'static [u16] {
            unsafe { core::slice::from_raw_parts(p,n) }
        }
    "#;
    let bad = raw(f, &[0x70, 0x47]);
    assert!(
        matches!(bad,Status::Unsupported(ref msg) if msg.contains("isize::MAX")),
        "{bad:?}"
    );
}

#[test]
fn thumb_wide_views_and_string_boundaries() {
    thumb_mutants(
        "rust_wide_views.rs",
        &[
            ("wide_owned", "pair[0] >> 64", "pair[1] >> 64"),
            ("wide_mut", "pair[1] = value", "pair[0] = value"),
            ("wide_fallback", "[9u128]", "[8u128]"),
            ("wide_return", "&a[1..]", "&a[..1]"),
            ("text_prefix", "&s[..i]", "&s[i..]"),
            ("text_suffix", "s.get(i..)", "s.get(..i)"),
        ],
    );
}

#[test]
fn returned_views_need_utf8_boundaries_and_wide_byte_extents() {
    let f = "#[no_mangle] fn f(s:&str)->&str {if s.len() >= 2 { let _=&s[2..]; } s}";
    let identity = &[0x70, 0x47];
    let status = raw(f, identity);
    assert!(
        matches!(status,Status::Unsupported(ref why) if why.contains("UTF-8")),
        "{status:?}"
    );
    assert_eq!(
        raw(&f.replace("s.len() >= 2", "s.is_char_boundary(2)"), identity),
        Status::Proved
    );
    let f = "#[no_mangle] fn f(a:&[u128])->&[u128] { if a.len() > 0x7ff_ffff { &a[1..] } else { a } }";
    assert_eq!(raw(f, identity), Status::Proved);
    assert!(matches!(raw(&f.replace(" > ", " >= "), identity), Status::Mismatch(_)));
}

#[test]
fn external_rust_views_are_non_null_and_cannot_wrap() {
    let zero = &[0, 0x20, 0x70, 0x47];
    let image = Image::from_raw(zero, 0x1000, "00001000 T f\n").unwrap();
    for abi in ["", "extern \"C\""] {
        for ty in ["&[u16]", "&mut [u8]", "&str"] {
            let src = format!(
                r#"
                #[no_mangle] {abi} fn f(a:{ty})->bool {{
                    let p = a.as_ptr();
                    let end = p.wrapping_add(a.len());
                    p.is_null() || (end as usize) < (p as usize)
                }}
            "#
            );
            let p = cverif::rust::parse_text("input.rs", &src).unwrap();
            let report = verify(&p, &image, &Options::default());
            let f = &report.funcs[0];
            assert_eq!(f.status, Status::Proved, "{src}: {f:?}");
            assert!(
                f.assumes
                    .iter()
                    .any(|s| s.contains("non-null") && s.contains("non-wrapping") && s.contains("C ABI")),
                "{f:?}"
            );
        }
    }
    let raw_parts = r#"
        #[no_mangle] unsafe fn f(data:*const u16,len:usize)->bool {
            let a=unsafe { core::slice::from_raw_parts(data,len) };
            let p=a.as_ptr();
            let end=p.wrapping_add(a.len());
            p.is_null() || (end as usize) < (p as usize)
        }
    "#;
    let status = raw(raw_parts, zero);
    assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
}

#[test]
fn c_callers_cannot_inherit_external_rust_slice_assumptions() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-slice-caller");
    std::fs::create_dir_all(&dir).unwrap();
    let mut files = [dir.join("caller.c"), dir.join("length.rs")];
    std::fs::write(
        &files[0],
        r#"
        struct Bytes { const unsigned char *data; unsigned len; };
        extern unsigned length(struct Bytes);
        unsigned caller(struct Bytes x) { return length(x); }
    "#,
    )
    .unwrap();
    std::fs::write(
        &files[1],
        r#"
        #[no_mangle] pub extern "C" fn length(a:&[u8])->usize { a.len() }
    "#,
    )
    .unwrap();
    let image = Image::from_raw(
        &[0, 0xe0, 0, 0xbf, 8, 0x46, 0x70, 0x47],
        0x1000,
        "00001000 T caller\n00001004 T length\n",
    )
    .unwrap();
    for _ in 0..2 {
        let mut p = cverif::c::parse_files(&files, &Default::default()).unwrap();
        let length = p.funcs.iter().position(|f| &*f.name == "length").unwrap();
        for opaque in [false, true] {
            p.funcs[length].opaque = opaque;
            let r = verify(&p, &image, &Options::default());
            let caller = r.funcs.iter().find(|f| f.name == "caller").unwrap();
            assert!(
                matches!(caller.status, Status::Unsupported(ref why) if why.contains("C call")),
                "{caller:?}"
            );
        }
        files.reverse();
    }
}

#[test]
fn thumb_native_slice_variants() {
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        thumb_fixture_target("rust_slice_variants.rs", target, |level, src, image, report| {
            let mut altered = src.to_owned();
            for f in &report.funcs {
                if f.status != Status::Proved {
                    eprintln!("{}: {:?}", f.name, f.status);
                }
            }
            let cases = [
                ("prefix", "Some(&a[..n])", "Some(&a[n..])"),
                ("suffix", "Ok(&a[n..])", "Ok(&a[..n])"),
                ("inverse", "if flag", "if !flag"),
                ("text", "s.get(i..)", "s.get(..i)"),
                ("change", "a[0] ^= 17", "a[0] ^= 19"),
                ("count", "None => 7", "None => 8"),
                ("count_result", "Err(_) => 11", "Err(_) => 12"),
                ("propagate", "as u32 ^ 5", "as u32 ^ 6"),
                ("stack", "None => 13", "None => 14"),
                ("fallback", "a.unwrap_or(other)", "a.unwrap_or(&other[..0])"),
                ("recover", "a.unwrap_or(backup)", "a.unwrap_or(&backup[..0])"),
                ("table_lookup", "bytes[0] & 3", "bytes[0] & 2"),
                ("pass_optional", "    view\n", "    None\n"),
            ];
            for (name, old, new) in cases {
                let f = report.funcs.iter().find(|f| f.name == name).unwrap();
                assert_eq!(f.status, Status::Proved, "{target} at {level} {name}");
                assert!(
                    f.assumes
                        .iter()
                        .any(|s| s.contains("null pointer") && s.contains("unspecified length")),
                    "{f:?}"
                );
                assert!(altered.contains(old));
                altered = altered.replace(old, new);
            }
            let p = cverif::rust::parse_text("variants.rs", &altered).unwrap();
            let r = verify(&p, image, &Options::default());
            for (name, _, _) in cases {
                let f = r.funcs.iter().find(|f| f.name == name).unwrap();
                assert!(matches!(f.status, Status::Mismatch(_)), "{target} at {level} {f:?}");
            }
            let p = cverif::rust::parse_text("variants.rs", src).unwrap();
            for (secret, public) in [("view", false), ("*view", true)] {
                let mut opts = Options::default();
                opts.only.push("pass_optional".into());
                opts.only.push("table_lookup".into());
                opts.ct.funcs.push(("pass_optional".into(), vec![secret.into()]));
                opts.ct.funcs.push(("table_lookup".into(), vec!["*key".into()]));
                cverif::ct::validate(&p, &opts.ct).unwrap();
                let r = verify(&p, image, &opts);
                let pass = r.funcs.iter().find(|f| f.name == "pass_optional").unwrap();
                assert_eq!(pass.status, Status::Proved, "{pass:?}");
                assert_eq!(pass.constant_time.as_ref().unwrap().public_return, public, "{pass:?}");
                let lookup = r.funcs.iter().find(|f| f.name == "table_lookup").unwrap();
                assert!(matches!(lookup.status, Status::CtViolation(_)), "{lookup:?}");
            }
        });
    }
}

#[test]
fn absent_slice_variants_ignore_exactly_the_second_word() {
    let none = "#[no_mangle] fn f()->Option<&'static [u8]> { None }";
    for f in [
        none.to_string(),
        none.replace("Option<&'static [u8]> { None", "Result<&'static str,()> { Err(())"),
        none.replace("Option<&'static [u8]> { None", "Result<(),&'static [u8]> { Ok(())"),
    ] {
        for code in [&[0, 0x20, 0x70, 0x47][..], &[0, 0x20, 7, 0x21, 0x70, 0x47]] {
            assert_eq!(raw(&f, code), Status::Proved, "{f}");
        }
        assert!(matches!(raw(&f, &[1, 0x20, 0x70, 0x47]), Status::Mismatch(_)), "{f}");
    }
    let empty = "#[no_mangle] fn f(a:&[u8])->Option<&[u8]> { Some(&a[..0]) }";
    assert_eq!(raw(empty, &[0, 0x21, 0x70, 0x47]), Status::Proved);
    assert!(matches!(
        raw(empty, &[0, 0x20, 0, 0x21, 0x70, 0x47]),
        Status::Mismatch(_)
    ));
    assert!(matches!(raw(empty, &[1, 0x21, 0x70, 0x47]), Status::Mismatch(_)));
    // cmp r0, #0; bne return; adds r1, #1; bx lr
    let pass = "#[no_mangle] fn f(a:Option<&[u8]>)->Option<&[u8]> { a }";
    assert_eq!(raw(pass, &[0, 0x28, 0, 0xd1, 1, 0x31, 0x70, 0x47]), Status::Proved);
    assert!(matches!(
        raw(pass, &[0, 0x28, 0, 0xd0, 1, 0x31, 0x70, 0x47]),
        Status::Mismatch(_)
    ));
    // The high length bit may be set for None. Constraining it to
    // isize::MAX on this path could wrongly prove this binary.
    let zero = "#[no_mangle] fn f(a:Option<&[u8]>)->u32 { 0 }";
    // cmp r0,#0; bne zero; lsrs r0,r1,#31; bx lr; zero: movs r0,#0; bx lr
    let bad = &[0, 0x28, 1, 0xd1, 0xc8, 0x0f, 0x70, 0x47, 0, 0x20, 0x70, 0x47];
    assert!(matches!(raw(zero, bad), Status::Mismatch(_)));
}

#[test]
fn rejected_rust_slice_variant_layouts_and_null_payloads() {
    let identity = &[0x70, 0x47];
    for f in [
        "#[no_mangle] extern \"C\" fn f(a:Option<&[u8]>)->Option<&[u8]>{a}",
        "#[no_mangle] extern \"C\" fn f(a:Result<&str,()>)->Result<&str,()>{a}",
        "#[no_mangle] fn f(a:Result<&str,u8>)->Result<&str,u8>{a}",
        "#[no_mangle] fn f(a:Result<&[u8],u32>)->Result<&[u8],u32>{a}",
        "#[no_mangle] fn f(a:Option<&[u16]>)->Option<&[u8]>{a}",
        "#[no_mangle] fn f(a:Option<&[u8]>)->&[u8]{a.unwrap()}",
        "#[no_mangle] unsafe fn f(p:*const u8)->Option<&'static [u8]>{Some(unsafe{core::slice::from_raw_parts(p,0)})}",
    ] {
        let status = raw(f, identity);
        assert!(matches!(status, Status::Unsupported(_)), "{f}: {status:?}");
    }
}

#[test]
fn thumb_slice_range_lookup() {
    thumb_mutants(
        "rust_slice_get_range.rs",
        &[
            ("between", "a.get(start..end)", "a.get(start..=end)"),
            ("through", "a.get(first..=last)", "a.get(first..last)"),
            ("remainder", "a.get(i..)", "a.get(..i)"),
            ("update", "sub[0] = 12", "sub[0] = 13"),
            ("read_header", "from_be_bytes(data", "from_le_bytes(data"),
            ("fallible", "a.get(..=index)", "a.get(..index)"),
            ("fixed", "return 99", "return 98"),
            ("count_wide", "None => 7", "None => 8"),
        ],
    );
}

#[test]
fn slice_range_lookup_respects_empty_bounds_and_expression_order() {
    let zero = &[0, 0x20, 0x70, 0x47];
    for expression in [
        "a.get(1..=0).unwrap().len()",
        "a.get(2..2).unwrap().len()",
        "a.get(2..).unwrap().len()",
        "a.get(..0).unwrap().len()",
        "a.get(2..1).is_some() as usize",
        "a.get(..=usize::MAX).is_some() as usize",
        "a.get(usize::MAX..=usize::MAX).is_some() as usize",
        "a.get(3..3).is_some() as usize",
        "a.get(..).unwrap().len() - 2",
    ] {
        let src = format!("#[no_mangle] fn f(a:&[u8;2])->usize{{{expression}}}");
        assert_eq!(raw(&src, zero), Status::Proved, "{expression}");
    }
    let src = "#[no_mangle] fn f(a:&[u8;2])->usize {
        let mut n=0usize;
        let _=a.get({n+=1;3usize}..{n*=3;2usize});
        n
    }";
    assert_eq!(raw(src, &[3, 0x20, 0x70, 0x47]), Status::Proved);
    let bad = "#[no_mangle] fn f(a:&[u8],n:usize)->usize { a.get(n..).unwrap().len() }";
    // subs r0, r1, r2; bx lr. Correct only when the suffix exists.
    let status = raw(bad, &[0x88, 0x1a, 0x70, 0x47]);
    assert!(matches!(status, Status::Unsupported(_)), "{status:?}");
    let bad = "#[no_mangle] fn f(a:&str)->u32 {a.get(0).is_none() as u32}";
    assert!(matches!(raw(bad, zero), Status::Unsupported(_)));
}

#[test]
fn thumb_fixed_slice_variants() {
    thumb_mutants(
        "rust_fixed_views.rs",
        &[
            ("fixed_suffix", "a.get(begin..)", "a.get(..begin)"),
            ("fixed_change", "a.get_mut(..end)", "a.get_mut(..=end)"),
            ("fixed_result", "Ok(&a[1..3])", "Ok(&a[2..4])"),
            ("fixed_empty", "Some(&a[5..])", "Some(&a[4..4])"),
        ],
    );
}

#[test]
fn external_mutable_slices_have_disjoint_nonempty_byte_ranges() {
    let zero = &[0, 0x20, 0x70, 0x47];
    let image = Image::from_raw(zero, 0x1000, "00001000 T f\n").unwrap();
    for (a, b) in [
        ("&[u8]", "&mut [u16]"),
        ("&mut [u32]", "&[u8]"),
        ("&mut [u16]", "&mut [u64]"),
        ("&str", "&mut [u8]"),
        ("&mut [u8]", "&str"),
        ("&[f32]", "&mut [f64]"),
        ("&'a [u8]", "&'a mut [u128]"),
    ] {
        let lifetime = if a.contains("'a") { "<'a>" } else { "" };
        for abi in ["", "extern \"C\""] {
            let src = format!(
                r#"
                #[no_mangle] {abi} fn f{lifetime}(a:{a},b:{b})->bool {{
                    let x = a.as_ptr();
                    let y = b.as_ptr();
                    !a.is_empty() && !b.is_empty()
                      && (x as usize) < (y.wrapping_add(b.len()) as usize)
                      && (y as usize) < (x.wrapping_add(a.len()) as usize)
                }}
            "#
            );
            let p = cverif::rust::parse_text("src.rs", &src).unwrap();
            let r = verify(&p, &image, &Options::default());
            let f = &r.funcs[0];
            assert_eq!(f.status, Status::Proved, "{src}: {f:?}");
            assert!(
                f.assumes
                    .iter()
                    .any(|s| s.contains("disjoint byte ranges") && s.contains("mutable slice")),
                "{f:?}"
            );
        }
    }
}

#[test]
fn slice_disjointness_does_not_hide_valid_aliases() {
    let zero = &[0, 0x20, 0x70, 0x47];
    let same = "#[no_mangle] fn f(a:&[u8], b:&mut [u8])->bool {
        !a.is_empty() && !b.is_empty() && a.as_ptr() == b.as_ptr()
    }";
    assert_eq!(raw(same, zero), Status::Proved);
    for src in [
        same.replace("&mut [u8]", "&[u8]"),
        same.replace("&mut [u8]", "&[u8], c:&mut [u8]"),
        same.replace("!a.is_empty()", "a.is_empty()"),
        same.replace("!b.is_empty()", "b.is_empty()"),
        same.replace("!b.is_empty()", "b.len()>1")
            .replace("!a.is_empty()", "a.is_empty()")
            .replace("b.as_ptr()", "b.as_ptr().wrapping_add(1)"),
        same.replace("b.as_ptr()", "b.as_ptr().wrapping_add(b.len())"),
        format!("type Bytes = &'static mut [u8]; {}", same.replace("&mut [u8]", "Bytes")),
        format!("type Bytes = &'static [u8]; {}", same.replace("a:&[u8]", "a:Bytes")),
        format!("type Byte = u8; {}", same.replace("&mut [u8]", "&mut [Byte]")),
        "#[no_mangle] fn f(a:*const u8,b:&mut [u8])->bool { !b.is_empty() && a==b.as_ptr() }".into(),
        "#[no_mangle] fn f(a:&[u8;2],b:&mut [u8])->bool { !b.is_empty() && a.as_ptr()==b.as_ptr() }".into(),
        "#[no_mangle] fn f(a:&[u8], b:&mut[u8], c:&[u8])->bool {
            !a.is_empty() && !c.is_empty() && a.as_ptr()==c.as_ptr()
        }"
        .into(),
        r#"
            fn helper(a:&[u8],b:&mut [u8])->bool { a.as_ptr()==b.as_ptr() }
            #[no_mangle] unsafe fn f(a:*const u8,b:*mut u8)->bool {
                unsafe { helper(core::slice::from_raw_parts(a,1),core::slice::from_raw_parts_mut(b,1)) }
            }
        "#
        .into(),
    ] {
        let status = raw(&src, zero);
        assert!(matches!(status, Status::Mismatch(_)), "{src}: {status:?}");
    }
    for elem in ["core::cell::UnsafeCell<u8>", "core::sync::atomic::AtomicU8"] {
        let src = same.replace("a:&[u8]", &format!("a:&[{elem}]"));
        let status = raw(&src, zero);
        assert!(matches!(status, Status::Unsupported(_)), "{src}: {status:?}");
    }
}

#[test]
fn thumb_mutable_slice_borrows() {
    thumb_mutants(
        "rust_slice_borrows.rs",
        &[
            ("pair", "src[2], src[3]", "src[3], src[2]"),
            ("split", "src[1] >> 8", "src[1] >> 7"),
            ("replace", "a[0] ^ old", "a[0] | old"),
            ("first", "dst[0] = 21", "dst[0] = 20"),
        ],
    );
}

#[test]
fn cached_slice_proof_depends_on_parameter_mutability() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-borrow-cache");
    let _ = std::fs::remove_dir_all(&dir);
    let mut opts = Options::default();
    opts.cache = Some(dir);
    let image = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let src = "#[no_mangle] fn f(a:&[u8], b:&mut [u8])->bool {
        !a.is_empty() && !b.is_empty() && a.as_ptr() == b.as_ptr()
    }";
    let p = cverif::rust::parse_text("src.rs", src).unwrap();
    for cached in [false, true] {
        let r = verify(&p, &image, &opts);
        let f = &r.funcs[0];
        assert_eq!(f.cached, cached);
        assert_eq!(f.status, Status::Proved);
        assert!(f.assumes.iter().any(|s| s.contains("disjoint byte ranges")));
    }
    // Without the mutable borrow these arguments may point at the same element.
    let p = cverif::rust::parse_text("src.rs", &src.replace("&mut ", "&")).unwrap();
    let r = verify(&p, &image, &opts);
    let f = &r.funcs[0];
    assert!(!f.cached);
    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    assert!(f.assumes.iter().all(|s| !s.contains("disjoint byte ranges")));
}

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

fn thumb_memory_helpers(file: &str, names: &[&str], mut test: impl FnMut(&str, &str, &Image, &Report)) {
    thumb_objects(
        file,
        "thumbv7em-none-eabi",
        &["2", "s"],
        |level, src, obj, _, report| {
            for &name in names {
                let f = report.funcs.iter().find(|f| f.name == name).unwrap();
                assert!(
                    matches!(&f.status, Status::Unsupported(why) if why.contains("mem")),
                    "{level}: {f:?}"
                );
            }
            if let Some(why) = toolchain::arm_link_missing() {
                eprintln!("skipping linked Rust memory test: {why}");
                return;
            }
            let image = Image::from_elf(&minilib::read(obj)).unwrap();
            let r = memory_report(src, &image);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{level}: {f:?}");
            }
            for &name in names {
                assert!(r.funcs.iter().any(|f| f.name == name));
            }
            test(level, src, &image, &r);
        },
    );
}

fn memory_report(src: &str, image: &Image) -> Report {
    let p = cverif::rust::parse_text("memory.rs", src).unwrap();
    verify(&p, image, &Options::default())
}

#[test]
fn thumb_dynamic_slice_copies_need_a_verified_memory_helper() {
    let names = ["octets", "words", "trunc", "slide", "by_pointer", "mark"];
    thumb_memory_helpers("rust_slice_copy.rs", &names, |level, src, image, r| {
        assert!(r.funcs.iter().any(|f| f.name.contains("memcpy")));
        let altered = src
            .replace(
                "dst.copy_from_slice(&src[..dst.len()]);",
                "let n = dst.len() - 1; dst[..n].copy_from_slice(&src[..n]);",
            )
            .replace("copy_within(1.., 0)", "copy_within(2.., 0)")
            .replace("dst[0] = 0x5a", "dst[0] = 0x5b");
        let wrong = memory_report(&altered, image);
        for name in ["trunc", "slide", "mark"] {
            let f = wrong.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{level}: {f:?}");
        }
        // Keep the routine's name and return immediately instead of copying.
        let mut broken = image.clone();
        let addr = broken
            .func("__aeabi_memcpy")
            .or_else(|| broken.func("memcpy"))
            .unwrap()
            .addr;
        let seg = broken
            .segments
            .iter_mut()
            .find(|s| s.addr <= addr && (addr - s.addr) < s.data.len() as u32)
            .unwrap();
        let i = (addr - seg.addr) as usize;
        seg.data[i..i + 2].copy_from_slice(&[0x70, 0x47]);
        let r = memory_report(src, &broken);
        let f = r.funcs.iter().find(|f| f.name == "octets").unwrap();
        assert_ne!(f.status, Status::Proved, "{level}: {f:?}");
    });
}

#[test]
fn thumb_fill_with() {
    thumb_mutants_at(
        "rust_fill_with.rs",
        &["2", "s", "z"],
        &[
            ("next_words", "n.wrapping_add(3)", "n.wrapping_add(4)"),
            ("sequence", "dst[1..5]", "dst[2..6]"),
            ("copied", "next()", "n"),
            ("window", "dst.len() <= 5", "dst.len() < 5"),
            ("empty", "dst[1..1]", "dst[1..2]"),
            ("local", "dst[0] ^ dst[3]", "dst[1] ^ dst[3]"),
            ("toggle", "n = !n", "n = n"),
            ("update_counter", "(*out).wrapping_add(2)", "(*out).wrapping_add(3)"),
            ("timestamps", "n.wrapping_add(17)", "n.wrapping_add(18)"),
            ("rotate", "n.rotate_left(32)", "n.rotate_right(32)"),
            ("ordered", "fill_with(move ||", "fill_with(||"),
            ("inferred_range", "n.wrapping_add(9)", "n.wrapping_add(6)"),
            ("inferred_fill", "a[1..3]", "a[1..4]"),
            ("skip_zero", "return 10", "return 11"),
        ],
    );
}

#[test]
fn thumb_captured_byte_fills() {
    if let Some(why) = toolchain::arm_link_missing() {
        eprintln!("skipping linked Rust fills: {why}");
        return;
    }
    let file = "rust_captured_fill.rs";
    // At -O2 rustc calls __aeabi_memset. At -Oz it can instead
    // keep the loop, including inside an outlined slice helper.
    thumb_objects(
        file,
        "thumbv7em-none-eabi",
        &["2", "z"],
        |level, src, obj, _, unlinked| {
            let image = Image::from_elf(&minilib::read(obj)).unwrap();
            let report = memory_report(src, &image);
            let cases = &[
                ("captured", "|| x);", "|| x ^ 1);"),
                ("moved", "wrapping_add(3)", "wrapping_add(4)"),
                ("last", "x ^ 7", "x ^ 6"),
            ];
            check_thumb_mutants(file, cases, level, src, &image, &report);
            if let Some(helper) = image.func("__aeabi_memset")
                && report
                    .funcs
                    .iter()
                    .any(|f| f.name == "captured" && f.modulo.iter().any(|(n, _)| n == &helper.name))
            {
                assert!(matches!(slice_status(unlinked, "captured"), Status::Unsupported(_)));
                let addr = helper.addr & !1;
                let mut broken = image.clone();
                let seg = broken
                    .segments
                    .iter_mut()
                    .find(|s| s.addr <= addr && addr - s.addr < s.data.len() as u32)
                    .unwrap();
                let at = (addr - seg.addr) as usize;
                seg.data[at..at + 2].copy_from_slice(&0x4770u16.to_le_bytes()); // bx lr
                assert_ne!(slice_status(&memory_report(src, &broken), "captured"), Status::Proved);
            }
            // The first byte agrees, then the callback changes its
            // capture. A single memset cannot represent this loop.
            let changing = src
                .replace("x: u8", "mut x: u8")
                .replace("|| x);", "|| { let y = x; x = x.wrapping_add(1); y });");
            let wrong = memory_report(&changing, &image);
            assert!(matches!(slice_status(&wrong, "captured"), Status::Mismatch(_)));
        },
    );
}

#[test]
fn fill_with_requires_a_known_method_and_safe_callback() {
    let src = "#[no_mangle] fn f(a:&mut [u32;2], i:usize) { a[..0].fill_with(|| [7u32][i]); }";
    let ret = &[0x70, 0x47];
    // A skipped callback cannot trigger its index check.
    assert_eq!(raw(src, ret), Status::Proved);
    for bad in [
        src.replace("[..0]", "[..1]"),
        src.replace("||", "|x|"),
        src.replace("|| [7u32][i]", "|| false"),
        format!("trait T {{ fn fill_with(&mut self); }} {src}"),
        format!("use external::T; {src}"),
    ] {
        let status = raw(&bad, ret);
        assert!(matches!(status, Status::Unsupported(_)), "{bad}: {status:?}");
    }
}

#[test]
fn inferred_fills_require_consistent_types_and_bounds() {
    let src = "#[no_mangle] fn f()->u32 { let mut a = [0; 4]; a[1..].fill_with(|| 7u16); a[3] as u32 }";
    let code = &[7, 0x20, 0x70, 0x47];
    for src in [src.to_string(), src.replace("fill_with(|| 7u16)", "fill(7u16)")] {
        assert_eq!(raw(&src, code), Status::Proved);
        assert!(matches!(
            raw(&src.replace("[1..]", "[1..3]"), code),
            Status::Mismatch(_)
        ));
        for bad in [
            src.replace("[1..]", "[1..5]"),
            src.replace("[0; 4]", "[0.0; 4]"),
            src.replace("7u16", "true"),
            src.replace("a[3] as u32", "u32::from_le_bytes(a)"),
            format!("use external::T; {src}"),
        ] {
            let status = raw(&bad, code);
            assert!(matches!(status, Status::Unsupported(_)), "{bad}: {status:?}");
        }
    }
}

#[test]
fn thumb_dynamic_slice_fills_need_a_verified_memory_helper() {
    let names = [
        "paint",
        "clear",
        "ones",
        "quarters",
        "wide",
        "raw_bytes",
        "marker",
        "generated",
    ];
    thumb_memory_helpers("rust_slice_fill.rs", &names, |level, src, image, r| {
        assert!(r.funcs.iter().any(|f| f.name.contains("memset")));
        let p = cverif::rust::parse_text("fills.rs", src).unwrap();
        let mut opts = Options::default();
        for (name, secret) in [("paint", "x"), ("clear", "dst")] {
            opts.only.push(name.into());
            opts.ct.funcs.push((name.into(), vec![secret.into()]));
        }
        cverif::ct::validate(&p, &opts.ct).unwrap();
        let checked = verify(&p, image, &opts);
        let paint = checked.funcs.iter().find(|f| f.name == "paint").unwrap();
        assert_eq!(paint.status, Status::Proved, "{level}: {paint:?}");
        assert_eq!(paint.constant_time.as_ref().unwrap().claim, "proved");
        let clear = checked.funcs.iter().find(|f| f.name == "clear").unwrap();
        assert!(matches!(clear.status, Status::CtViolation(_)), "{level}: {clear:?}");
        let altered = src
            .replace("dst.fill(x)", "dst.fill(x ^ 1)")
            .replace("|| 0x5a", "|| 0x5b")
            .replace("dst.fill(0)", "dst.fill(!0)")
            .replace("dst.fill(0xffff)", "dst.fill(0x2121)")
            .replace("dst.fill(0x41414141)", "dst.fill(0x40404040)")
            .replace("write_bytes(x,", "write_bytes(x ^ 4,")
            .replace("return dst[0]", "return 41");
        let wrong = memory_report(&altered, image);
        for name in names {
            let f = wrong.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{level}: {f:?}");
        }
    });
}

#[test]
fn rust_dynamic_fill_checks_all_element_bytes_and_the_byte_count() {
    let ret = &[0x70, 0x47];
    for (ty, value) in [
        ("u16", "0x0123"),
        ("u32", "0x00010000"),
        ("u64", "0x0001000000000000"),
        ("u128", "0x01000000000000000000000000000000"),
        ("u128", "0x00000000010000000000000000000000"),
    ] {
        let src = format!("#[no_mangle] fn f(dst:&mut [{ty}]){{ dst.fill({value}); }}");
        let status = raw(&src, ret);
        assert!(
            matches!(&status, Status::Unsupported(why) if why.contains("repeated byte")),
            "{src}: {status:?}"
        );
    }
    let src = "#[no_mangle] unsafe fn f(dst:*mut u32,n:usize){
        unsafe {core::ptr::write_bytes(dst,0,n);}
    }";
    let status = raw(src, ret);
    assert!(
        matches!(&status, Status::Unsupported(why) if why.contains("wrap")),
        "{status:?}"
    );
}

#[test]
fn rust_dynamic_copies_require_representable_and_disjoint_byte_ranges() {
    let ret = &[0x70, 0x47];
    let src = "#[no_mangle] unsafe fn f(src:*const u32,dst:*mut u32,n:usize){
        unsafe {core::ptr::copy_nonoverlapping(src,dst,n);}
    }";
    let status = raw(src, ret);
    assert!(
        matches!(&status, Status::Unsupported(why) if why.contains("wrap")),
        "{status:?}"
    );
    let src = "type Bytes=&'static [u8]; #[no_mangle] fn f(a: Bytes, b:&mut [u8]){
        if a.len()==b.len() { b.copy_from_slice(a); }
    }";
    let status = raw(src, ret);
    assert!(
        matches!(&status, Status::Unsupported(why) if why.contains("overlap")),
        "{status:?}"
    );
    let src = src.replace("a: Bytes", "a: &[u8]");
    let status = raw(&src, ret);
    assert!(
        matches!(&status, Status::Unsupported(why) if why.contains("helper")),
        "{status:?}"
    );
    let no_op = "#[no_mangle] fn f(b:&mut [u8]) { b.copy_within(..,0); }";
    assert_eq!(raw(no_op, ret), Status::Proved);
}

/// Four source iterations per machine iteration, after zero to three
/// individual swaps. The machine can split a u64 into two word stores.
#[test]
fn thumb_unrolled_in_place_swaps() {
    let file = "rust_unrolled_swaps.rs";
    thumb_levels(file, "thumbv7em-none-eabi", &["3"], |_, src, image, report| {
        let names = ["reverse16", "reverse32", "reverse64", "reverse128"];
        for name in names {
            let f = report.funcs.iter().find(|f| f.name == name).unwrap();
            assert_eq!(f.status, Status::Proved, "{f:?}");
        }
        // Preserve the number and sizes of stores. An error only on the
        // eighth word also leaves every short input unchanged.
        let late = src
            .replace("for word in words", "for (i, word) in words.iter_mut().enumerate()")
            .replace("word.to_be()", "if i == 7 { *word } else { word.to_be() }");
        for changed in [src.replace("to_be", "to_le"), late] {
            let prog = cverif::rust::parse_text(file, &changed).unwrap();
            let wrong = verify(&prog, image, &Options::default());
            for name in names {
                let f = wrong.funcs.iter().find(|f| f.name == name).unwrap();
                assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
            }
        }
    });
}

/// LLVM unrolls both inner loops four times, with up to three
/// remaining elements to handle before returning to the caller.
/// Keep the caller's bias live across two inlined functions.
#[test]
fn thumb_unrolled_loops_inside_inlined_calls() {
    thumb_levels(
        "rust_unrolled_calls.rs",
        "thumbv7em-none-eabi",
        &["3"],
        |_, src, image, report| {
            let check = |name: &str, from: &str, to: &str| {
                let f = report.funcs.iter().find(|f| f.name == name).unwrap();
                assert_eq!(f.status, Status::Proved, "{f:?}");
                let changed = src.replace(from, to);
                let prog = cverif::rust::parse_text("unrolled.rs", &changed).unwrap();
                let mut opts = Options::default();
                opts.only.push(name.into());
                let wrong = verify(&prog, image, &opts);
                let f = wrong.funcs.iter().find(|f| f.name == name).unwrap();
                assert!(matches!(f.status, Status::Mismatch(_)), "{from}: {f:?}");
            };
            check("encode_signed", "to_be_bytes", "to_le_bytes");
            check("adjust", "wrapping_add(*n)", "wrapping_sub(*n)");
            check("adjust", "wrapping_add(7)", "wrapping_add(8)");
            check("adjust", "rotate_left(3)", "rotate_left(4)");
        },
    );
}

#[test]
fn thumb_unrolled_little_endian_u128_writes_check_the_high_bytes() {
    let target = "thumbv7em-none-eabi";
    if !thumb_installed(target) {
        return;
    }
    let file = "rust_unrolled_u128.rs";
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(file);
    let src = std::fs::read_to_string(&source).unwrap();
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{}-unrolled-u128.o", std::process::id()));
    // With dead code retained rustc emits a four-way unroll plus a
    // remainder, as in byteorder, instead of calling __aeabi_memcpy.
    compile_thumb_object(target, "3", &source, &path, &["-Clink-dead-code=yes"]);
    let image = Image::from_elf(&std::fs::read(&path).unwrap()).unwrap();
    std::fs::remove_file(path).unwrap();
    let name = "write_u128_into";
    let mut opts = Options::default();
    opts.only.push(name.into());
    opts.rust_panic_abort = true;
    let check = |source: &str| {
        let prog = cverif::rust::parse_text(file, source).unwrap();
        slice_status(&verify(&prog, &image, &opts), name)
    };
    assert_eq!(check(&src), Status::Proved);
    for i in [8, 15] {
        let changed = src.replace("bytes());", &format!("bytes()); chunk[{i}] ^= 1;"));
        let status = check(&changed);
        assert!(matches!(status, Status::Mismatch(_)), "byte {i}: {status:?}");
    }
}

#[test]
fn thumb_big_endian_chunk_writes_use_a_fresh_array_each_iteration() {
    for target in ["thumbv6m-none-eabi", "thumbv7em-none-eabi"] {
        thumb_levels("rust_zip_encode.rs", target, &["s"], |_, src, image, report| {
            let changed = src.replace("to_be_bytes", "to_le_bytes");
            let prog = cverif::rust::parse_text("encode.rs", &changed).unwrap();
            let wrong = verify(&prog, image, &Options::default());
            for name in ["encode16", "encode32", "encode64", "encode128"] {
                let good = report.funcs.iter().find(|f| f.name == name).unwrap();
                let bad = wrong.funcs.iter().find(|f| f.name == name).unwrap();
                assert_eq!(good.status, Status::Proved, "{target} {name}");
                assert!(
                    matches!(bad.status, Status::Mismatch(_)),
                    "{target} {name}: {:?}",
                    bad.status
                );
            }
        });
    }
}

#[test]
fn thumb_size_optimized_zip_follows_the_chunk_copy_helpers() {
    if let Some(why) = toolchain::arm_link_missing() {
        eprintln!("skipping linked Rust zip test: {why}");
        return;
    }
    thumb_objects(
        "rust_zip_encode.rs",
        "thumbv7em-none-eabi",
        &["z"],
        |_, src, obj, _, unlinked| {
            // At -Oz rustc calls ZipImpl::new and copy_from_slice_impl.
            // The latter still needs the actual __aeabi_memcpy code.
            let mut image = Image::from_elf(&minilib::read(obj)).unwrap();
            let good = memory_report(src, &image);
            let wrong = memory_report(&src.replace("to_be_bytes", "to_le_bytes"), &image);
            for name in ["encode16", "encode32", "encode64", "encode128"] {
                assert_ne!(slice_status(unlinked, name), Status::Proved, "{name}");
                assert_eq!(slice_status(&good, name), Status::Proved, "{name}");
                assert!(matches!(slice_status(&wrong, name), Status::Mismatch(_)), "{name}");
            }
            // A helper's symbol lets us follow its code, even if the code
            // returns without copying any bytes.
            let Some(helper) = image.symbols.iter().find(|s| {
                s.name.contains("20copy_from_slice_impl") && !s.name.contains("len_mismatch_fail") && s.size > 0
            }) else {
                return;
            };
            let addr = helper.addr & !1;
            let segment = image
                .segments
                .iter_mut()
                .find(|s| s.addr <= addr && (addr - s.addr) < s.data.len() as u32)
                .unwrap();
            let i = (addr - segment.addr) as usize;
            segment.data[i..i + 2].copy_from_slice(&0x4770u16.to_le_bytes()); // bx lr
            let broken = memory_report(src, &image);
            assert!(
                matches!(slice_status(&broken, "encode32"), Status::Mismatch(_)),
                "{broken:?}"
            );
        },
    );
}

#[test]
fn thumb_zipped_copies_compare_the_shorter_length_and_byte_order() {
    if let Some(why) = toolchain::arm_link_missing() {
        eprintln!("skipping linked Rust zip test: {why}");
        return;
    }
    let check_object = |level: &str, src: &str, obj: &Path, _: &Image, report: &Report| {
        let names = ["decode", "encode", "words", "signed_bytes", "signed_words"];
        for name in names {
            let f = report.funcs.iter().find(|f| f.name == name).unwrap();
            assert_ne!(f.status, Status::Proved, "{level}: {f:?}");
        }
        let image = Image::from_elf(&minilib::read(obj)).unwrap();
        let check = |source: &str| {
            let prog = cverif::rust::parse_text("zip.rs", source).unwrap();
            verify(&prog, &image, &Options::default())
        };
        let r = check(src);
        for name in names {
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert_eq!(f.status, Status::Proved, "{level}: {f:?}");
        }
        assert!(
            r.funcs
                .iter()
                .any(|f| f.name.contains("memcpy") && f.status == Status::Proved)
        );
        let altered = src
            .replace("from_le_bytes", "from_be_bytes")
            .replace("to_ne_bytes", "to_be_bytes")
            .replace("*s as u8;", "*s as u8 ^ 1;")
            .replace("*s as i16;", "*s as i16 ^ 1;")
            .replace("*b = *a;", "*b = *a ^ 1;");
        for f in &check(&altered).funcs {
            if names.contains(&f.name.as_str()) {
                assert!(matches!(f.status, Status::Mismatch(_)), "{level}: {f:?}");
            }
        }
        let mut opts = Options::default();
        opts.only.push("decode".into());
        let shadowed = src.replace("<$ty>::from_le_bytes", "u32::from_le_bytes")
            + "\nmod u32 { pub fn from_le_bytes(_: [u8;4])->u32 { 7 } }";
        let prog = cverif::rust::parse_text("zip.rs", &shadowed).unwrap();
        let r = verify(&prog, &image, &opts);
        let f = r.funcs.iter().find(|f| f.name == "decode").unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{level}: {f:?}");
        for (before, after) in [
            ("chunks_exact(4)", "chunks_exact(2)"),
            ("chunks_exact(4)", "chunks_exact(4).skip(1)"),
            ("chunks_exact(4)", "chunks_exact(4).rev()"),
            ("chunks_exact(4)", "chunks_exact(4).step_by(2)"),
            ("chunks_exact(4)", "chunks_exact(4).take(1)"),
        ] {
            let prog = cverif::rust::parse_text("zip.rs", &src.replace(before, after)).unwrap();
            let r = verify(&prog, &image, &opts);
            let f = r.funcs.iter().find(|f| f.name == "decode").unwrap();
            assert_ne!(f.status, Status::Proved, "{level}: {after} {f:?}");
        }
    };
    thumb_objects("rust_zip_copy.rs", "thumbv7em-none-eabi", &["2", "s"], check_object);
}

#[test]
fn thumb_size_optimized_zip_uses_the_shorter_input() {
    if let Some(why) = toolchain::arm_link_missing() {
        eprintln!("skipping linked Rust zip test: {why}");
        return;
    }
    thumb_objects(
        "rust_zip_copy.rs",
        "thumbv7em-none-eabi",
        &["z"],
        |_, src, obj, _, _| {
            // At -Oz these loops compare the lengths once and keep
            // the minimum throughout the loop.
            let mut image = Image::from_elf(&minilib::read(obj)).unwrap();
            let good = memory_report(src, &image);
            let short = memory_report(&src.replace(".zip(", ".take(5).zip("), &image);
            for name in ["decode", "encode", "words", "signed_bytes", "signed_words"] {
                assert_eq!(slice_status(&good, name), Status::Proved, "{name}");
                assert!(matches!(slice_status(&short, name), Status::Mismatch(_)), "{name}");
            }

            // The chunk count may discard bit 31 of a slice length.
            // Dropping bit 30 too would skip valid copies over 1 GiB.
            let f = image.func("encode").unwrap();
            let addr = f.addr & !1;
            let Some(offset) = image
                .read(addr, f.size)
                .unwrap()
                .windows(4)
                .position(|w| w == 0x7fff_fffeu32.to_le_bytes())
            else {
                return;
            };
            let segment = image
                .segments
                .iter_mut()
                .find(|s| s.addr <= addr && (addr - s.addr) < s.data.len() as u32)
                .unwrap();
            segment.data[(addr - segment.addr) as usize + offset + 3] = 0x3f;
            let mut opts = Options::default();
            opts.only.push("encode".into());
            let prog = cverif::rust::parse_text("zip.rs", src).unwrap();
            let wrong = slice_status(&verify(&prog, &image, &opts), "encode");
            assert!(matches!(wrong, Status::Mismatch(_)), "{wrong:?}");
        },
    );
}

#[test]
fn zip_copy_checks_names_and_hygiene() {
    fn annotated(src: &str) -> bool {
        let p = cverif::rust::parse_text("zip-names.rs", src).unwrap();
        let f = p.funcs.iter().find(|f| f.name.as_ref() == "words").unwrap();
        assert!(f.unsupported.is_none(), "{f:?}");
        p.funcs.iter().any(|f| f.name.as_ref() == "__builtin_rust.zip_copy")
    }
    let src = r#"
        macro_rules! transfer {
            ($source:expr, $target:expr, $other:ident) => {{
                for (a, b) in $source.iter().zip($target.iter_mut()) {
                    *b = *a;
                }
            }};
        }
        #[no_mangle] fn words(src:&[u32],dst:&mut [u32],a:&u32,b:&mut u32) {
            transfer!(src, dst, a);
        }
    "#;
    assert!(annotated(src));
    assert!(!annotated(&src.replace("*b = *a;", "*b = *$other;")));
    let captured = src
        .replace(", dst, a);", ", dst, b);")
        .replace("*b = *a;", "*$other = *a;");
    assert!(!annotated(&captured));
    let decode = r#"
        #[no_mangle] fn words(src:&[u8],dst:&mut [u32]) {
            for (a, b) in src.chunks_exact(4).zip(dst.iter_mut()) {
                *b = u32::from_le_bytes(a.try_into().unwrap());
            }
        }
    "#;
    assert!(annotated(decode));
    let shadowed = format!("mod u32 {{ pub fn from_le_bytes(a:[u8;4])->u32 {{ 7 }} }} {decode}");
    assert!(!annotated(&shadowed));
    assert!(annotated(&shadowed.replace("u32::", "<u32>::")));
    let alias = format!("type Word = u32; {}", decode.replace("u32::", "Word::"));
    let p = cverif::rust::parse_text("zip-alias.rs", &alias).unwrap();
    assert!(p.funcs.iter().all(|f| f.name.as_ref() != "__builtin_rust.zip_copy"));
    let cast = r#"
        #[no_mangle] fn words(dst:&mut [u32], src:&[i32]) {
            for (d, s) in dst.iter_mut().zip(src.iter()) {
                *d = *s as u32;
            }
        }
    "#;
    assert!(annotated(cast));
    for ty in ["f32", "i16", "u64"] {
        assert!(!annotated(&cast.replace("i32", ty)));
    }
}

/// rust-lld keeps the compiler_builtins wrapper as a local function. Its
/// branch target has a Rust name. A proof must still depend on the actual
/// entry reached and follow its jump into the implementation.
#[test]
fn rust_local_memcpy_wrapper_requires_its_body() {
    check_local_memcpy_wrapper("dst.copy_from_slice(src);");
}

/// A short copy can execute a local wrapper and its target directly.
/// Corrupting the target must still invalidate the caller.
#[test]
fn rust_short_copy_executes_the_local_wrapper() {
    let src = "#[no_mangle] fn copy(dst:&mut [u8;3], src:&[u8;3]) { dst.copy_from_slice(src); }";
    let prog = cverif::rust::parse_text("copy.rs", src).unwrap();
    let mut opts = Options::default();
    opts.only.push("copy".into());
    let check = |wrapper: [u16; 4], store: u16| {
        let code = [
            0x2203, 0xe7ff, // movs r2, #3; b __aeabi_memcpy
            wrapper[0], wrapper[1], wrapper[2], wrapper[3], 0x2a00, 0xd005, // cmp r2, #0; beq done
            0x780b, store, // ldrb r3, [r1]; strb r3, [r0]
            0x3101, 0x3001, 0x3a01, 0xd1f9, // advance, decrement, repeat
            0x4770, // bx lr
        ];
        let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
        let symbols = "1000 T copy\n1004 t __aeabi_memcpy\n100c t _RNvNtCs1TB6rWNpcUQ_17compiler_builtins3mem6memcpy\n";
        let image = Image::from_raw(&bytes, 0x1000, symbols).unwrap();
        let report = verify(&prog, &image, &opts);
        assert_eq!(report.funcs.len(), 1, "{:?}", report.funcs);
        report.funcs.into_iter().next().unwrap().status
    };
    for wrapper in [
        [0xb510, 0xf000, 0xf801, 0xbd10], // push; bl 0x100c; pop
        [0xe002, 0xbf00, 0xbf00, 0xbf00], // b 0x100c
    ] {
        assert_eq!(check(wrapper, 0x7003), Status::Proved);
        assert!(matches!(check(wrapper, 0x7002), Status::Mismatch(_)));
    }
}

/// The name of a jump target alone does not say that the binary
/// replaced a loop with a call to the ABI copy routine.
#[test]
fn rust_zipped_copy_through_a_local_memcpy_wrapper() {
    check_local_memcpy_wrapper("for (a, b) in src.iter().zip(dst.iter_mut()) { *b = *a; }");
}

fn check_local_memcpy_wrapper(body: &str) {
    let src = format!(
        "#[no_mangle] pub fn copy(dst: &mut [u8], src: &[u8]) {{
            if dst.len() == src.len() {{ {body} }}
        }}"
    );
    let prog = cverif::rust::parse_text("copy.rs", &src).unwrap();
    let check = |store: u16, extra: &str| {
        let code = [
            0x4299, 0xd102, // cmp r1,r3 / bne return
            0x4611, 0x461a, // mov r1,r2 / mov r2,r3
            0xe000, 0x4770, // b __aeabi_memcpy / bx lr
            0xe7ff, // __aeabi_memcpy: b body
            0x2a00, 0xd005, // cmp r2,#0 / beq done
            0x780b, store, // ldrb r3,[r1] / strb r3,[r0]
            0x3101, 0x3001, 0x3a01, 0xd1f9, // advance, decrement, repeat
            0x4770, 0x4770, // bx lr
        ];
        let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
        let symbols = format!("1000 T copy\n100c t __aeabi_memcpy\n100e t body\n{extra}");
        let image = Image::from_raw(&bytes, 0x1000, &symbols).unwrap();
        assert!(!image.func("__aeabi_memcpy").unwrap().global);
        let mut opts = Options::default();
        opts.only.push("copy".into());
        verify(&prog, &image, &opts)
    };
    let r = check(0x7003, "");
    for name in ["copy", "__aeabi_memcpy"] {
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        assert_eq!(f.status, Status::Proved, "{f:?}");
        if name == "copy" {
            assert!(f.modulo.iter().any(|(n, s)| n == "__aeabi_memcpy" && s == "PROVED"));
        }
    }
    // The body stores the remaining count instead of the source byte.
    for bad in [check(0x7002, ""), check(0x7003, "1020 t __aeabi_memcpy\n")] {
        let f = bad.funcs.iter().find(|f| f.name == "copy").unwrap();
        assert_ne!(f.status, Status::Proved, "{f:?}");
    }
}

/// Let rustc link its own compiler_builtins. The unaligned case of the
/// thumbv7em runtime shifts neighboring words and copies four words per
/// loop. A wrong shift in the body must invalidate the caller even
/// with the original ABI wrapper still in place.
#[test]
fn thumb_linked_compiler_builtins_copy() {
    linked_copy("thumbv7em-none-eabi");
}

/// Thumbv6-M spills the advancing source pointer and a temporary
/// word in the loop. Advancing that pointer by half the step must
/// invalidate the proof, even though the first pair is copied correctly.
#[test]
fn thumbv6m_linked_compiler_builtins_copy() {
    linked_copy("thumbv6m-none-eabi");
}

fn linked_runtime(target: &str, file: &str, flags: &[&str]) -> Option<(String, Image)> {
    if !thumb_installed(target) {
        return None;
    }
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(file);
    // rustc drops the suffix after `.rs` in `file.rs-{target}.elf`
    // when naming its .rcgu.o files. Parallel builds for different
    // cores must never link each other's intermediate objects.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust_memory").join(target);
    std::fs::create_dir_all(&dir).unwrap();
    // Independent toolchain runs can exercise the same target in parallel.
    let elf = dir.join(format!("{}-{file}", std::process::id())).with_extension("elf");
    let output = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=bin",
            "--target",
            target,
            "-Cpanic=abort",
        ])
        .args(flags)
        .arg(&source)
        .arg("-o")
        .arg(&elf)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let src = std::fs::read_to_string(source).unwrap();
    let image = Image::from_elf(&std::fs::read(&elf).unwrap()).unwrap();
    std::fs::remove_file(elf).unwrap();
    Some((src, image))
}

#[test]
fn thumbv6m_packed_access_executes_linked_helpers() {
    let file = "rust_runtime_unaligned.rs";
    let flags = [
        "-Copt-level=z",
        "-Clink-arg=--entry=read4",
        "-Clink-arg=-uread8",
        "-Clink-arg=-uwrite4",
        "-Clink-arg=-uwrite8",
    ];
    let Some((src, image)) = linked_runtime("thumbv6m-none-eabi", file, &flags) else {
        return;
    };
    let prog = cverif::rust::parse_text(file, &src).unwrap();
    let report = verify(&prog, &image, &Options::default());
    for name in ["read4", "read8", "write4", "write8"] {
        let f = report.funcs.iter().find(|f| f.name == name).unwrap();
        assert_eq!(f.status, Status::Proved, "{f:?}");
        // Some compilers inline the byte accesses. When they emit a
        // call, returning from that helper immediately must fail.
        let Some(helper) = image.func(&format!("__aeabi_u{name}")) else {
            continue;
        };
        let mut mutant = image.clone();
        let seg = mutant
            .segments
            .iter_mut()
            .find(|s| helper.addr >= s.addr && ((helper.addr - s.addr) as usize) < s.data.len())
            .unwrap();
        let at = (helper.addr - seg.addr) as usize;
        seg.data[at..at + 2].copy_from_slice(&0x4770u16.to_le_bytes());
        let broken = verify(&prog, &mutant, &Options::default());
        let f = broken.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

fn linked_copy(target: &str) {
    let file = "rust_runtime_copy.rs";
    let Some((src, image)) = linked_runtime(target, file, &["-O", "-Clink-arg=--entry=copy"]) else {
        return;
    };
    let prog = cverif::rust::parse_text(file, &src).unwrap();
    let mut opts = Options::default();
    opts.only.push("copy".into());
    opts.rust_panic_abort = true;
    opts.work_limit = 30_000;
    opts.time_limit = std::time::Duration::from_secs(3600);
    let report = verify(&prog, &image, &opts);
    let helper = "__aeabi_memcpy";
    for name in ["copy", helper] {
        let f = report.funcs.iter().find(|f| f.name == name).unwrap();
        assert_eq!(f.status, Status::Proved, "{f:?}");
        if name == "copy" {
            assert!(f.modulo.iter().any(|(n, s)| n == helper && s == "PROVED"));
        }
    }
    let body = image
        .symbols
        .iter()
        .find(|s| s.name.contains("compiler_builtins") && s.name.ends_with("3mem6memcpy"))
        .or_else(|| image.func(helper))
        .unwrap();
    let (entry, size) = (body.addr, body.size as usize);
    let segment = image
        .segments
        .iter()
        .position(|s| entry >= s.addr && ((entry - s.addr) as usize) < s.data.len())
        .unwrap();
    let seg = &image.segments[segment];
    let at = (entry - seg.addr) as usize;
    let code = &seg.data[at..at + size];
    // Corrupt a spilled source pointer, a word loaded ahead or a
    // shift. For other implementations, return before copying.
    let ahead = [0xa4, 0x68, 0x06, 0x94, 0x01, 0x95]; // ldr r4, [r4,#8]; str r4, [sp,#24]; str r5, [sp,#4]
    let increment = [0x08, 0x9c, 0x08, 0x34, 0x08, 0x94]; // ldr r4, [sp,#32]; adds r4, #8; str r4, [sp,#32]
    let changes = if let Some(i) = code.windows(increment.len()).step_by(2).position(|w| w == increment) {
        vec![
            (2 * i + 2, 0x3404u16), // advance four bytes instead of eight
            (2 * i + 4, 0x9406),    // overwrite the saved shift count
            (2 * i + 4, 0x9412),    // overwrite saved r7
            (2 * i + 4, 0x9414),    // store into the caller's frame
        ]
    } else if let Some(i) = code.windows(ahead.len()).step_by(2).position(|w| w == ahead) {
        vec![(2 * i + 2, 0x9506)] // save r5 in place of the word just loaded (rustc 1.95)
    } else if let Some(i) = code.windows(4).step_by(2).position(|w| w == [0x00, 0xf0, 0x18, 0x08]) {
        vec![(2 * i + 2, 0x0810)] // and.w r8, r0, #24 to #16
    } else {
        vec![(0, 0x4770)] // bx lr
    };
    for (offset, instruction) in changes {
        let mut mutant = image.clone();
        let pos = at + offset;
        mutant.segments[segment].data[pos..pos + 2].copy_from_slice(&instruction.to_le_bytes());
        let broken = verify(&prog, &mutant, &opts);
        for name in ["copy", helper] {
            let f = broken.funcs.iter().find(|f| f.name == name).unwrap();
            assert_ne!(f.status, Status::Proved, "{instruction:04x}: {f:?}");
        }
    }
}

#[test]
fn explicit_record_alignment() {
    let file = "rust_record_alignment.rs";
    for target in ["thumbv6m-none-eabi", "thumbv7em-none-eabi"] {
        thumb_fixture_target(file, target, |level, src, image, report| {
            assert_eq!(report.funcs.len(), 4, "{:?}", report.absent);
            let changed = src
                .replace("C, packed", "C")
                .replace("packed(2), C", "C")
                .replace("align(16)", "align(8)");
            let p = cverif::rust::parse_text(file, &changed).unwrap();
            let other = verify(&p, image, &Options::default());
            for f in &report.funcs {
                assert_eq!(f.status, Status::Proved, "{target} {level}: {f:?}");
                let bad = other.funcs.iter().find(|g| g.name == f.name).unwrap();
                assert!(matches!(bad.status, Status::Mismatch(_)), "{target} {level}: {bad:?}");
            }
        });
    }
}

#[test]
fn record_alignment_requires_a_known_order_and_calling_convention() {
    let code = &[8, 0x20, 0x70, 0x47];
    for repr in [
        "align(8)",
        "packed(2)",
        "C, packed(3)",
        "C, align(0)",
        "C, align(4), packed",
        "C, unknown",
    ] {
        let src = format!("#[repr({repr})] struct T(u8,u32); #[no_mangle] fn f()->usize {{size_of::<T>()}}");
        assert!(matches!(raw(&src, code), Status::Unsupported(_)), "{repr}");
    }
    for repr in ["C, packed", "C, align(16)"] {
        let src = format!("#[repr({repr})] struct T(u8,u32); #[no_mangle] fn f(t:T)->usize {{8}}");
        assert!(matches!(raw(&src, code), Status::Unsupported(_)), "{repr}");
    }
}

#[test]
fn linked_alignment_helper_requires_the_correct_inverse() {
    let symbol = "_RNvNvNtCs77lLW6x7EPN_4core3ptr12align_offset7mod_inv";
    let src = "#[no_mangle] fn f(p:*const [u8;3])->usize{p.align_offset(4)}";
    let p = cverif::rust::parse_text("alignment.rs", src).unwrap();
    let status = |i: &Image| {
        verify(&p, i, &Options::default())
            .funcs
            .into_iter()
            .find(|f| f.name == "f")
            .unwrap()
            .status
    };
    // Save p, call mod_inv(3, 4), then return (-p * inverse) & 3.
    let mut bytes: Vec<_> = [
        0xb510u16, 0x4604, 0x2003, 0x2104, 0xf000, 0xf805, 0x4360, 0x4240, 0x2103, 0x4008, 0xbd10,
    ]
    .into_iter()
    .flat_map(u16::to_le_bytes)
    .collect();
    let mut i = Image::from_raw(&bytes, 0x1000, "00001000 T f\n").unwrap();
    i.externals.insert(0x1016, symbol.into());
    assert!(matches!(status(&i), Status::Unsupported(_)));
    let symbols = format!("00001000 T f\n00001016 t {symbol}\n");
    // Three is its own inverse modulo four.
    bytes.extend([3, 0x20, 0x70, 0x47]);
    let correct = Image::from_raw(&bytes, 0x1000, &symbols).unwrap();
    assert_eq!(status(&correct), Status::Proved);
    bytes[0x16] = 1;
    let wrong = Image::from_raw(&bytes, 0x1000, &symbols).unwrap();
    assert!(matches!(status(&wrong), Status::Mismatch(_)));
}

#[test]
fn thumb_optional_slice_splits() {
    thumb_fixture("rust_slice_split.rs", |level, src, image, report| {
        assert_eq!(report.funcs.len(), 11, "{:?}", report.absent);
        let bad: Vec<_> = report
            .funcs
            .iter()
            .filter(|f| f.status != Status::Proved)
            .map(|f| (&f.name, &f.status))
            .collect();
        assert!(bad.is_empty(), "{level}: {bad:?}");
        let changed = src
            .replace("split_first()", "split_last()")
            .replace("split_last() {\n        *word", "split_first() {\n        *word")
            .replace("tail.split_last_mut()", "tail.split_first_mut()")
            .replace("split_at_checked(i)", "split_at_checked(2)")
            .replace("split_at_mut_checked(i)", "split_at_mut_checked(1)")
            .replace("head[2]", "head[1]")
            .replace("tail[0]", "tail[1]")
            .replace("end[1]", "end[2]")
            .replace("^ 67", "^ 66")
            .replace("wrapping_add(1)", "wrapping_add(2)");
        let p = cverif::rust::parse_text("rust_slice_split.rs", &changed).unwrap();
        let r = verify(&p, image, &Options::default());
        assert_eq!(r.funcs.len(), 11);
        for f in r.funcs {
            assert!(
                matches!(f.status, Status::Mismatch(_)),
                "{level}: {} {:?}",
                f.name,
                f.status
            );
        }
    });
}

#[test]
fn thumb_slice_chunk_views() {
    thumb_mutants_at(
        "rust_chunk_views.rs",
        &["2", "s", "z"],
        &[
            ("lengths", "::<WIDTH>()", "::<2>()"),
            ("forward", "g[1] ^ tail", "g[0] ^ tail"),
            ("backward", "groups[1][2]", "groups[0][2]"),
            ("fill_front", "tail[1] =", "tail[0] ="),
            ("fill_end", "groups[0][0] =", "groups[0][1] ="),
            ("words", "as_rchunks::<4>().1", "as_chunks::<4>().0"),
            ("tail", "as_chunks::<4>().1", "as_chunks::<2>().1"),
            ("flatten", "[[u16; 3]]", "[[u16; 2]]"),
            ("flatten_mut", "as_flattened_mut()[3]", "as_flattened_mut()[2]"),
            ("once", "calls.wrapping_add(1)", "calls.wrapping_add(2)"),
            ("decode", "from_be_bytes", "from_le_bytes"),
            ("update_pairs", "pair[1].wrapping_add(43)", "pair[1].wrapping_add(47)"),
        ],
    );
}

#[test]
fn chunk_view_bounds_and_empty_addresses() {
    let zero = &[0, 0x20, 0x70, 0x47];
    for body in [
        "let (chunks, rest) = a.as_chunks::<5>(); chunks.len() | (rest.len() ^ 4)",
        "let (head, chunks) = a.as_rchunks::<5>(); chunks.len() | (head.len() ^ 4)",
        "let (_, tail) = a.as_chunks::<2>(); (tail.as_ptr() as usize) ^ (a[4..].as_ptr() as usize)",
        "let (_, chunks) = a.as_rchunks::<5>(); (chunks.as_ptr() as usize) ^ (a[4..].as_ptr() as usize)",
        "let (chunks, rest) = a[0..0].as_chunks::<1>(); chunks.len() | rest.len()",
    ] {
        let src = format!("#[no_mangle] fn f(a:&[u32;4])->usize {{ {body} }}");
        assert_eq!(raw(&src, zero), Status::Proved, "{body}");
    }
    for body in [
        "a.as_chunks::<0>(); 0",
        "a.as_rchunks::<0>(); 0",
        "a.as_chunks::<16385>(); 0",
        "a.as_chunks::<2>().0[2][0]",
        "a.as_chunks::<2>().1[0]",
        "a.as_rchunks::<3>().0[1]",
        "a.as_chunks::<2>().0.as_flattened()[4]",
    ] {
        let src = format!("#[no_mangle] fn f(a:&[u32;4])->u32 {{ {body} }}");
        assert!(matches!(raw(&src, zero), Status::Unsupported(_)), "{body}");
    }
}

#[test]
fn checked_split_bounds_and_tuple_patterns() {
    let zero = &[0, 0x20, 0x70, 0x47];
    for body in [
        "a.split_at_checked(usize::MAX).is_some() as u32",
        "a.split_first_chunk::<5>().is_some() as u32",
        "a.last_chunk::<0>().unwrap().len() as u32",
        "let Some((_, tail)) = a.split_at_checked(4) else { return 1; }; tail.len() as u32",
        "match a.split_last() { Some((_, r)) if r.len() == 3 => 0, _ => 1 }",
        "match Some(3u32).zip(Some(3u32)) { Some((x,y)) => x ^ y, None => 1 }",
    ] {
        let src = format!("#[no_mangle] fn f(a:&[u32;4])->u32 {{ {body} }}");
        assert_eq!(raw(&src, zero), Status::Proved, "{body}");
    }
    for pattern in ["(v, v)", "(v, w, x)", "(ref v, _)", "(&1, _)", "(foo, .., ..)", "(v)"] {
        let src = format!(
            "#[no_mangle] fn f(a:&[u32;4])->u32 {{ if let Some({pattern}) = a.split_first() {{ 0 }} else {{ 0 }} }}"
        );
        assert!(matches!(raw(&src, zero), Status::Unsupported(_)), "{pattern}");
    }
    for method in ["first_chunk::<5>", "split_first", "split_at_checked", "as_chunks::<2>"] {
        let (name, arg) = if method == "split_at_checked" {
            (method, "2")
        } else {
            (method.split("::").next().unwrap(), "")
        };
        let src =
            format!("trait T {{ fn {name}(self); }} #[no_mangle] fn f(a:&[u32;4])->u32 {{ a.{method}({arg}); 0 }}");
        assert!(matches!(raw(&src, zero), Status::Unsupported(_)), "{method}");
    }
}

#[test]
fn thumb_mapped_zip_inputs() {
    thumb_mutants_at(
        "rust_zip_inputs.rs",
        &["2", "s", "z"],
        &[
            ("mapped_left", "x + 1", "x + 2"),
            ("mapped_right", "n * 19", "n * 17"),
            ("mapped_both", "y * 9", "y * 11"),
            ("mapped_back", ".rfold(7u32", ".fold(7u32"),
            ("mapped_take", ".take(2)", ".take(1)"),
            ("mapped_find", "x ^ 47", "x ^ 49"),
            ("mapped_nth", ".nth(1)", ".nth(2)"),
            ("mapped_order", "rotate_left(13)", "rotate_left(14)"),
        ],
    );
}

#[test]
fn mapped_zip_inputs_keep_state_and_do_not_pull_after_a_stop() {
    let src = r#"
        #[no_mangle] fn f()->u32 {
            let mut left = 0u32;
            let mut right = 0u32;
            let n = [2u32,3,4].iter()
                .map(|&x| { left += x; left })
                .zip([5u32,6,7].iter().map(|&y| { right += y; right }))
                .skip(1)
                .take(1)
                .map(|(x,y)| x + y)
                .sum::<u32>();
            left + right + n
        }
    "#;
    let expect = |s: &str, n| assert_eq!(raw(s, &[n, 0x20, 0x70, 0x47]), Status::Proved, "{s}");
    expect(src, 32);
    expect(&src.replace(".skip(1)", ""), 14);
    expect(&src.replace(".take(1)", ".take(0)"), 0);
    expect(&src.replace(".skip(1)", ".rev().skip(1)"), 40);
    expect(&src.replace("[2u32,3,4]", "[2u32,3]"), 32);
    expect(&src.replace(".map(|(x,y)| x + y)", ".map(|(_,_)| 1u32)"), 17);
    expect(
        &src.replace(".skip(1)", ".step_by(2)").replace(".take(1)", ".take(2)"),
        61,
    );
}

#[test]
fn mapped_zip_rejects_unproved_dropped_callbacks_and_filters() {
    let src = r#"
        #[no_mangle] fn f()->u32 {
            let mut n = 0u32;
            for (_,_) in [1u32,2,3].iter().map(|&x| { n += 1; x })
                .zip([4u32,5].iter()) {}
            n
        }
    "#;
    let code = &[2, 0x20, 0x70, 0x47];
    // This loop calls the mapper three times in Rust 1.89 and twice in
    // 1.95 and 1.100. Neither possible count should be certified.
    for n in [2, 3] {
        assert!(matches!(raw(src, &[n, 0x20, 0x70, 0x47]), Status::Unsupported(_)));
    }
    let p = cverif::rust::parse_text("input.rs", src).unwrap();
    let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    let mut opts = Options::default();
    opts.rust_panic_abort = true;
    let report = verify(&p, &image, &opts);
    assert!(matches!(&report.funcs[0].status, Status::Unsupported(why) if why.contains("unmatched item")));
    let equal = src.replace("1u32,2,3", "1u32,2");
    assert_eq!(raw(&equal, code), Status::Proved);
    let inspect = equal.replace(".map(|&x| { n += 1; x })", ".inspect(|&&x| { n += 1; })");
    assert_eq!(raw(&inspect, code), Status::Proved);
    let checked = src
        .replace("1u32,2,3", "1u32,2,u32::MAX")
        .replace("{ n += 1; x }", "x + 1")
        .replace(" {}", " { n += 1; }");
    assert_eq!(raw(&checked, code), Status::Proved);
    let mut source_opts = cverif::c::Options::default();
    source_opts.rust.overflow_checks = true;
    let p = cverif::c::parse_text("input.rs", &checked, &source_opts).unwrap();
    let report = verify(&p, &image, &opts);
    assert!(matches!(&report.funcs[0].status, Status::Unsupported(why) if why.contains("unmatched item")));
    for unsupported in [
        src.replace("n += 1; x", "n = n + x; x"),
        src.replace("n += 1; x", "assert!(x < 3); x"),
        src.replace("n += 1; x", "8u32 / (3 - x)"),
        src.replace("n += 1; x", "if x == 3 {n = 7;} x"),
        src.replace("[1u32,2,3].iter().map(|&x| { n += 1; x })", "[1u32,2].iter()")
            .replace("[4u32,5].iter())", "[4u32,5,6].iter().map(|&x| {n+=1; x})).rev()"),
        equal.replace(".map(", ".filter(|&&x| x!=0).map("),
        equal.replace("[4u32,5].iter()", "[4u32,5].iter().filter(|&&x| x!=4)"),
        equal.replace(".zip(", ".skip(1).zip("),
        equal.replace(".zip(", ".enumerate().zip("),
        equal.replace(" {}", ".zip([1u32].iter()) {}"),
        format!("trait Shadow {{ fn zip(self); }} {equal}"),
    ] {
        let status = raw(&unsupported, code);
        assert!(matches!(status, Status::Unsupported(_)), "{unsupported} got {status:?}");
    }
}

#[test]
fn mapped_zip_lengths_can_follow_from_earlier_conditions() {
    let src = r#"
        #[no_mangle] fn f(a:&[u32], b:&[u32])->u32 {
            if a.len() != 1 || b.len() < 1 { return 1; }
            let mut n = 0u32;
            for (_,_) in a.iter().map(|&v| { n+=1; v }).zip(b) {}
            n
        }
    "#;
    let code = &[1, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    let len = src.replace(" || b.len() < 1", "");
    assert!(matches!(raw(&len, code), Status::Unsupported(_)));
}

#[test]
fn thumb_array_windows() {
    thumb_mutants_at(
        "rust_array_windows.rs",
        &["2", "s", "z"],
        &[
            ("count_windows", "::<WIDTH>()", "::<2>()"),
            ("lookup", "window[2]", "window[1]"),
            ("back", "nth_back(1)", "nth_back(0)"),
            ("decode", "from_be_bytes", "from_le_bytes"),
            ("reverse", ".enumerate().rev()", ".enumerate()"),
            ("adjacent", "w[0] > w[1]", "w[0] >= w[1]"),
            ("zipped", ".step_by(2)", ".step_by(1)"),
            ("once", ".skip(n)", ".skip(1)"),
            ("borrow_pair", "rotate_left(7)", "rotate_left(11)"),
            ("copy_triple", "x, _, z", "x, z, _"),
        ],
    );
}

#[test]
fn array_windows_require_valid_widths_and_positions() {
    let zero = &[0, 0x20, 0x70, 0x47];
    for body in [
        "a.array_windows::<5>().count()",
        "a[0..0].array_windows::<1>().rev().next().is_some() as usize",
        "a.array_windows::<2>().nth(usize::MAX).is_some() as usize",
        "a.array_windows::<3>().nth_back(2).is_some() as usize",
        "a.array_windows::<4>().count() ^ 1",
        "a.array_windows::<1>().count() ^ 4",
        "a.array_windows::<2>().nth(1).unwrap().as_ptr() as usize ^ a[1..].as_ptr() as usize",
        "for [_, y] in a.array_windows::<2>() { return y as *const u32 as usize ^ a[1..].as_ptr() as usize; } 1",
        "for [_, tail @ ..] in a.array_windows::<3>() { return tail.as_ptr() as usize ^ a[1..].as_ptr() as usize; } 1",
    ] {
        let src = format!("#[no_mangle] fn f(a:&[u32;4])->usize {{ {body} }}");
        assert_eq!(raw(&src, zero), Status::Proved, "{body}");
    }
    for body in [
        "a.array_windows::<0>().take(0).count()",
        "for _ in a.array_windows::<0>() {} 0",
        "a.array_windows::<16385>().count()",
        "a.array_windows::<2>().nth(3).unwrap()[1] as usize",
        "a.array_windows::<2>().next().unwrap()[2] as usize",
        "for &[x, y] in a.array_windows::<3>() {} 0",
        "for [x, x] in a.array_windows::<2>() {} 0",
    ] {
        let src = format!("#[no_mangle] fn f(a:&[u32;4])->usize {{ {body} }}");
        assert!(matches!(raw(&src, zero), Status::Unsupported(_)), "{body}");
    }
    let src =
        "trait T { fn array_windows(self); } #[no_mangle] fn f(a:&[u32;4])->usize { a.array_windows::<5>().count() }";
    assert!(matches!(raw(src, zero), Status::Unsupported(_)));
}

#[test]
fn nested_zip_keeps_both_index_ranges() {
    thumb_fixture("rust_nested_zip.rs", |level, src, image, report| {
        assert_eq!(report.funcs.len(), 2, "{:?}", report.absent);
        for f in &report.funcs {
            assert_eq!(f.status, Status::Proved, "{level}: {f:?}");
        }
        let changed = src.replace("skip(1)", "skip(0)").replace("3usize..6", "4usize..6");
        let p = cverif::rust::parse_text("rust_nested_zip.rs", &changed).unwrap();
        let r = verify(&p, image, &Options::default());
        assert_eq!(r.funcs.len(), 2);
        for f in &r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{level}: {f:?}");
        }
    });
}

#[test]
fn nested_zip_evaluates_the_length_once() {
    let src = r#"
        fn bump(n:&mut usize)->usize { *n=(*n).wrapping_add(1); *n }
        fn offsets(n:usize)->impl Iterator<Item=(usize,usize)> {
            (0..n).step_by(2).zip((1..n).rev().take(3))
        }
        #[no_mangle] fn f(a:&[u8;2])->usize {
            let mut count=0usize;
            for (_, (i,j)) in a.iter().zip(offsets(bump(&mut count))) { return i+j; }
            count
        }
    "#;
    let code = &[1, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    for bad in [
        src.replace("step_by(2)", "step_by(0)"),
        src.replace("(0..n)", "(0..bump(&mut n))"),
        format!("trait Iterator {{type Item;}} {src}"),
        format!("trait Other {{fn step_by(self,n:usize);}} {src}"),
    ] {
        let status = raw(&bad, code);
        assert!(matches!(status, Status::Unsupported(_)), "{bad}: {status:?}");
    }
}

#[test]
fn linked_iterator_nth_requires_the_code_and_checks_its_answer() {
    let src = "#[no_mangle] fn f()->usize {
        for i in (0usize..6).step_by(2).skip(1) { return i; } 0
    }";
    let p = cverif::rust::parse_text("indices.rs", src).unwrap();
    let check = |i: &Image| {
        verify(&p, i, &Options::default())
            .funcs
            .into_iter()
            .find(|f| f.name == "f")
            .unwrap()
            .status
    };
    for symbol in [
        "_RNvXs4_NtNtCs5vsvttNGqS8_4core4iter5rangeINtNtNtB9_3ops5range5RangejENtNtNtB7_6traits8iterator8Iterator3nthC3app",
        concat!(
            "_RNvXs_NtNtNtCsa1AXmk2theO_4core4iter8adapters7step_byINtB4_6StepBy",
            "INtNtB6_3rev3RevINtNtB6_4take4TakeINtNtNtBa_3ops5range5RangejEEEE",
            "NtNtNtB8_6traits8iterator8Iterator3nthCseSOMhucOxPv_5probe"
        ),
        "_ZN105_$LT$core..iter..adapters..step_by..StepBy$LT$I$GT$$u20$as$u20$core..iter..traits..iterator..Iterator$GT$3nth17h0790eaadd3daa0b6E",
        "_ZN4core4iter5range101_$LT$impl$u20$core..iter..traits..iterator..Iterator$u20$for$u20$core..ops..range..Range$LT$A$GT$$GT$3nth17ha74ab2564cc49927E",
    ] {
        // Call an outlined helper and return its index from r1.
        let mut bytes: Vec<_> = [0xb510u16, 0xf000, 0xf802, 0x4608, 0xbd10]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut missing = Image::from_raw(&bytes, 0x1000, "00001000 T f\n").unwrap();
        missing.externals.insert(0x100a, symbol.into());
        let status = check(&missing);
        assert!(matches!(status, Status::Unsupported(_)), "{status:?}");
        let symbols = format!("00001000 T f\n0000100a t {symbol}\n");
        bytes.extend([1, 0x20, 2, 0x21, 0x70, 0x47]);
        assert_eq!(
            check(&Image::from_raw(&bytes, 0x1000, &symbols).unwrap()),
            Status::Proved
        );
        bytes[12] = 3;
        let status = check(&Image::from_raw(&bytes, 0x1000, &symbols).unwrap());
        assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    }
}

#[test]
fn thumb_nested_zip_callbacks() {
    thumb_mutants(
        "rust_nested_callbacks.rs",
        &[
            ("zip_sum", "11 * z", "13 * z"),
            ("zip_back", ".rfold(7u32", ".fold(7u32"),
            ("zip_filter", "x ^ y == z", "x ^ y != z"),
            ("zip_indices", "(1..n)", "(2..n)"),
        ],
    );
}

#[test]
fn nested_zip_callbacks_keep_evaluation_order_and_require_scalar_fields() {
    let src = r#"
        fn bump(n: &mut usize) -> usize { *n += 1; *n }
        #[no_mangle] fn f()->usize {
            let mut n = 0usize;
            let total = [2usize,3,4].iter()
                .zip([5usize,6,7].iter().skip(bump(&mut n)).zip([8usize,9,10].iter().take(bump(&mut n))))
                .map(|(&x, (&y, &z))| { n += 1; n * x + y + z })
                .sum::<usize>();
            total + n
        }
    "#;
    // The inner inputs skip one and take two. The mapper sees n = 3, 4.
    let code = &[52, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    assert!(matches!(raw(&src.replace("n * x", "n + x"), code), Status::Mismatch(_)));
    let inspected = src.replace(".zip([8usize", ".inspect(|_| {}).zip([8usize");
    assert_eq!(raw(&inspected, code), Status::Proved);
    let clipped = src.replace(".skip(", ".map(|v| v).skip(");
    assert_eq!(raw(&clipped, code), Status::Proved);
    for (limit, expected) in [(0, 2), (1, 23)] {
        let limited = src.replace(".sum", &format!(".take({limit}).sum"));
        assert_eq!(raw(&limited, &[expected, 0x20, 0x70, 0x47]), Status::Proved);
    }
    for bad in [
        src.replace("(&y, &z)", "(&y, &z, _)"),
        src.replace("(&y, &z)", "&(&y, &z)"),
        src.replace("(&y, &z)", "(&y, (&z, _))"),
        src.replace(".zip([8usize", ".filter(|_| true).zip([8usize"),
        src.replace(".map(|(&x", ".map(|value| value).map(|(&x"),
        src.replace(".skip(", ".map(|v| v).step_by(2).skip("),
        src.replace(".take(bump(&mut n))", ".zip([1usize,2,3].iter())"),
        "#[no_mangle] fn f(a:&[u8;2])->usize { a.iter().zip(a.iter().zip(a)).next().is_some() as usize }".into(),
        format!("trait Shadow {{ fn zip(self); }} {src}"),
    ] {
        let status = raw(&bad, code);
        assert!(matches!(status, Status::Unsupported(_)), "{bad}: {status:?}");
    }
}

#[test]
fn nested_zip_reverses_after_clipping_both_inputs() {
    let src = r#"
        #[no_mangle] fn f()->u32 {
            for (&x, (&y, &z)) in [3u32,7,11].iter().zip([2u32,5].iter().zip([17u32,19,23].iter())).rev() {
                return x + y + z;
            }
            0
        }
    "#;
    let code = &[31, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, code), Status::Proved);
    assert!(matches!(raw(&src.replace(".rev()", ""), code), Status::Mismatch(_)));
}

#[test]
fn thumb_nested_zip_inputs() {
    thumb_mutants(
        "rust_nested_inputs.rs",
        &[
            ("nested_order", "rotate_left(7)", "rotate_left(8)"),
            ("nested_back", ".rfold(1u32", ".fold(1u32"),
            ("nested_loop", "rotate_left(5)", "rotate_left(4)"),
            ("nested_enumerate", ".enumerate().rev()", ".rev().enumerate()"),
            ("nested_flat", "z * 41", "z * 43"),
            ("nested_take", ".take(1)", ".take(2)"),
        ],
    );
}

#[test]
fn nested_zip_checks_unmatched_callbacks_in_each_direction() {
    let src = r#"
        #[no_mangle] fn f()->u32 {
            let mut n = 0u32;
            let _ = [1u32,2].iter()
                .zip([3u32,4].iter().zip([5u32,6,7].iter().inspect(|_| { n += 1; })))
                .count();
            n
        }
    "#;
    let two = &[2, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, two), Status::Proved);
    let simple_inner = src
        .replace("1u32,2].iter()", "1u32,2].iter().map(|&x| { n += 1; x })")
        .replace("3u32,4", "3u32,4,8")
        .replace(".inspect(|_| { n += 1; })", "")
        .replace(".count()", ".rev().count()");
    assert_eq!(raw(&simple_inner, two), Status::Proved);
    let rev_inner = src.replace("})))", "})).rev())");
    let rev_outer = src.replace(".count()", ".rev().count()");
    // In each of these the inner zip is visited forwards. Its rightmost
    // item is never requested, even when the outer left input is reversed.
    for forward in [
        src.replace("1u32,2].iter()", "1u32,2].iter().rev()"),
        rev_inner.replace(".count()", ".rev().count()"),
    ] {
        assert_eq!(raw(&forward, two), Status::Proved, "{forward}");
    }
    // A backwards pull can discard the inner right suffix. The test
    // must also hold when the outer left input is itself reversed.
    for rejected in [
        rev_inner,
        rev_outer.clone(),
        rev_outer.replace("1u32,2].iter()", "1u32,2].iter().rev()"),
        src.replace("3u32,4].iter()", "3u32,4].iter().rev()")
            .replace(".count()", ".rev().count()"),
        // A longer inner left input can be pulled once too often.
        src.replace("3u32,4].iter()", "3u32,4,8].iter().inspect(|_| { n += 1; })")
            .replace("5u32,6,7].iter().inspect(|_| { n += 1; })", "5u32,6].iter()"),
        // The inner lengths agree, but the outer right input is longer.
        rev_outer.replace("3u32,4", "3u32,4,8"),
    ] {
        for n in [2, 3] {
            let status = raw(&rejected, &[n, 0x20, 0x70, 0x47]);
            assert!(
                matches!(status, Status::Unsupported(ref why) if why.contains("unmatched item")),
                "{rejected}: {status:?}"
            );
        }
    }
}

#[test]
fn thumb_nested_zip_limits() {
    thumb_mutants(
        "rust_nested_limits.rs",
        &[
            ("nested_limited", "y ^ 7", "y ^ 6"),
            ("nested_back", ".take(4)", ".take(3)"),
            ("nested_enum", ".skip(2)", ".skip(1)"),
            ("nested_dynamic", "total += x", "total += x + 1"),
        ],
    );
}

#[test]
fn nested_zip_limits_preserve_count_evaluation_and_reject_discarded_effects() {
    let src = r#"
        fn bump(n: &mut usize) -> usize { *n += 1; *n }
        #[no_mangle] fn f()->usize {
            let mut n = 0usize;
            let mut total = 0usize;
            let _ = [1usize,2,3].iter().take(bump(&mut n))
                .zip([4usize,5,6].iter().inspect(|&&y| { total += y; }).take(bump(&mut n))
                    .zip([7usize,8,9].iter().map(|&z| z + 3).take(bump(&mut n))).take(1))
                .count();
            total + n
        }
    "#;
    let seven = &[7, 0x20, 0x70, 0x47];
    assert_eq!(raw(src, seven), Status::Proved);
    for forward in [
        src.replace(".take(1)", ".take(1).skip(0)"),
        src.replace("4usize,5,6].iter()", "6usize,5,4].iter().rev()")
            .replace("}).take(bump", "}).skip(0).take(bump"),
    ] {
        assert_eq!(raw(&forward, seven), Status::Proved, "{forward}");
    }
    let empty = src.replace(".take(1)", ".take(0)");
    assert_eq!(raw(&empty, &[3, 0x20, 0x70, 0x47]), Status::Proved);
    assert!(matches!(raw(&empty, seven), Status::Mismatch(_)));

    // Each reversal can pull a discarded suffix through Inspect. Skipping
    // a prefix can also run callbacks, even in the forward direction.
    for rejected in [
        src.replace(".count()", ".rev().count()"),
        src.replace(".take(1)", ".rev().take(1)"),
        src.replace(".take(1)", ".skip(1)"),
        src.replace("}).take(bump", "}).skip(1).take(bump"),
        src.replace("4usize,5,6].iter()", "4usize,5,6].iter().rev()")
            .replace("}).take(bump", "}).skip(1).take(bump"),
    ] {
        let status = raw(&rejected, seven);
        assert!(
            matches!(status, Status::Unsupported(ref why) if why.contains("unmatched item")),
            "{rejected}: {status:?}"
        );
    }
}

const VEC_LENGTH: &str = r#"
#![no_std]
#[macro_use] extern crate alloc;
#[no_mangle] pub fn f() -> usize {
    let x: alloc::vec::Vec<u8> = vec![1, 2];
    x.len()
}
"#;

const FORMAT_LENGTH: &str = r#"
#![no_std]
#[macro_use] extern crate alloc;
#[no_mangle] pub fn f() -> usize {
    let x = format!("ab");
    x.len()
}
"#;

#[test]
fn rust_literal_vec_and_format_length_follow_the_linked_shim() {
    // rustc 1.96 -Copt-level=2, thumbv7em-none-eabi. The shim precedes f.
    let shim = "_RNvCsGIExRX8pES_7___rustc35___rust_no_alloc_shim_is_unstable_v2";
    let code = [
        0xb580u16, 0x466f, 0xbd80, 0xb580, 0x466f, 0xf7ff, 0xfff9, 0x2002, 0xbd80,
    ];
    let check = |source: &str, code: &[u16], callee: &str| {
        let bytes: Vec<_> = code.iter().copied().flat_map(u16::to_le_bytes).collect();
        let symbols = format!("1000 6 T {callee}\n1006 c T f\n");
        let image = Image::from_raw(&bytes, 0x1000, &symbols).unwrap();
        let program = cverif::rust::parse_text("vec.rs", source).unwrap();
        let r = verify(&program, &image, &Options::default());
        r.funcs.into_iter().find(|f| f.name == "f").unwrap()
    };
    let mut trap = code;
    trap[0] = 0xde00; // udf #0
    let import = [0x10, 0xb5, 0x00, 0xf0, 0x01, 0xf8, 0x10, 0xbd];
    let mut missing = Image::from_raw(&import, 0x1000, "00001000 T f\n").unwrap();
    missing.externals.insert(0x1008, shim.into());
    let alloc = "_RNvCsGIExRX8pES_7___rustc12___rust_alloc";
    for source in [
        VEC_LENGTH,
        &VEC_LENGTH.replace(": alloc::vec::Vec<u8>", ""),
        FORMAT_LENGTH,
        &VEC_LENGTH.replace(
            "let x: alloc::vec::Vec<u8> = vec![1, 2];\n    x.len()",
            "vec![1, 2].len()",
        ),
        &FORMAT_LENGTH.replace("let x = format!(\"ab\");\n    x.len()", "format!(\"ab\").len()"),
    ] {
        let f = check(source, &code, shim);
        assert_eq!(f.status, Status::Proved);
        assert!(f.assumes.iter().any(|s| s.contains("elide allocation")));
        let wrong = source.replace("1, 2", "1, 2, 3").replace("ab", "abc");
        assert!(matches!(check(&wrong, &code, shim).status, Status::Mismatch(_)));

        // A different shim body must be executed, even under the same symbol.
        assert_ne!(check(source, &trap, shim).status, Status::Proved);
        // An unresolved shim is no evidence of what it does.
        let r = memory_report(source, &missing);
        assert!(
            r.funcs
                .iter()
                .any(|f| f.name == "f" && matches!(&f.status, Status::Unsupported(why) if why.contains(shim)))
        );
        assert!(matches!(check(source, &code, alloc).status, Status::Unsupported(_)));
    }
}

#[test]
fn rust_vec_length_in_a_nested_move_requires_ownership() {
    let two = &[2, 0x20, 0x70, 0x47];
    for source in [VEC_LENGTH, &VEC_LENGTH.replace(": alloc::vec::Vec<u8>", "")] {
        let borrowed = source.replace("x.len()", "let g = || || x.len(); 2");
        assert_eq!(raw(&borrowed, two), Status::Proved);
        for body in [
            "move || x.len()",
            "{ let inner = move || r#x.len(); inner() }",
            "async move { x.is_empty() }",
            r#"move || alloc::format!("{x:?}")"#,
        ] {
            let src = source.replace("x.len()", &format!("let g = || {body}; 2"));
            let result = raw(&src, two);
            assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
        }
    }
}

#[test]
fn rust_temporary_lengths_evaluate_the_receiver_at_the_call() {
    let two = &[2, 0x20, 0x70, 0x47];
    let one = &[1, 0x20, 0x70, 0x47];
    let source = |body: &str| {
        format!(
            r#"#![no_std]
            #[macro_use] extern crate alloc;
            #[no_mangle] fn f(n: u8) -> usize {{ {body} }}"#
        )
    };
    for body in [
        "vec![1, 2].len()",
        "let len = alloc::vec![n; 2].len(); len",
        "use alloc::vec as bytes; bytes![n, 7].len()",
        "let n = 1; vec![n, 2u8].len() + (!n) as usize - 254",
        "vec![n; 0].is_empty() as usize + 1",
        r#"format!("é").len()"#,
        r#"let length = ::alloc::format!("{}", "xy").len(); length"#,
        r#"use alloc::format as text; text!("{{}}").len()"#,
        r#"if n == 0 { vec![n, n].len() } else { format!("ab").len() }"#,
    ] {
        let src = source(body);
        assert_eq!(raw(&src, two), Status::Proved, "{body}");
        assert!(matches!(raw(&src, one), Status::Mismatch(_)), "{body}");
    }
    for body in [
        "vec![n; 2].capacity()",
        "vec![unsafe { core::ptr::read_volatile(&n) }; 0].len()",
        r#"format!("{n}").len()"#,
        r#"format!("ab").as_ptr() as usize"#,
        "use core::stringify as vec; vec![1, 2].len()",
    ] {
        assert!(matches!(raw(&source(body), two), Status::Unsupported(_)), "{body}");
    }
}

#[test]
fn rust_vec_repeat_count_resolves_usize_constants() {
    let two = &[2, 0x20, 0x70, 0x47];
    let one = &[1, 0x20, 0x70, 0x47];
    let repeat = |items: &str, count: &str| {
        VEC_LENGTH
            .replace("#[no_mangle]", &format!("{items} #[no_mangle]"))
            .replace("1, 2", &format!("0; {count}"))
    };
    for s in [
        repeat("const N: usize = 2;", "N"),
        repeat("mod m { pub const N: usize = 2; }", "m::N"),
        repeat("mod m { pub const N: usize = 2; } use m::N as WIDTH;", "WIDTH"),
        repeat("struct Packet; impl Packet { const N: usize = 2; }", "Packet::N"),
        repeat("const N: usize = 1;", "N").replace("x.len()", "const N: usize = 2; x.len()"),
    ] {
        assert_eq!(raw(&s, two), Status::Proved, "{s}");
        assert!(matches!(raw(&s, one), Status::Mismatch(_)), "{s}");
        let changed = s.replace("usize = 2", "usize = 1");
        assert!(matches!(raw(&changed, two), Status::Mismatch(_)), "{changed}");
    }
    for s in [
        repeat("", "n").replace("f()", "f(n: usize)"),
        repeat("static N: usize = 2;", "N"),
        repeat("extern \"C\" { fn count() -> usize; }", "unsafe { count() }"),
        repeat("const N: usize = 2147483648;", "N"),
    ] {
        assert!(matches!(raw(&s, two), Status::Unsupported(_)), "{s}");
    }
}

#[test]
fn rust_literal_vec_only_exposes_the_length() {
    let two = &[2, 0x20, 0x70, 0x47];
    let one = &[1, 0x20, 0x70, 0x47];
    for init in ["vec![1, 2,]", "alloc::vec![0; 2]", "vec![42u8; 2usize]"] {
        let source = VEC_LENGTH.replace("vec![1, 2]", init);
        assert_eq!(raw(&source, two), Status::Proved);
        assert!(matches!(raw(&source, one), Status::Mismatch(_)));
    }
    let empty = VEC_LENGTH
        .replace("1, 2", "")
        .replace("x.len()", "x.is_empty() as usize");
    assert_eq!(raw(&empty, one), Status::Proved);
    let imported = VEC_LENGTH
        .replace("alloc::vec::Vec<u8>", "Vec<u8>")
        .replace("#[no_mangle]", "use alloc::{vec, vec::Vec}; #[no_mangle]");
    assert_eq!(raw(&imported, two), Status::Proved);
    let shadow = VEC_LENGTH.replace("x.len()", "let x = 1usize; x");
    assert_eq!(raw(&shadow, one), Status::Proved);
    let borrowed = VEC_LENGTH.replace("x.len()", "let g = || x.len(); g()");
    assert_eq!(raw(&borrowed, two), Status::Proved);

    let tick = VEC_LENGTH.replace("#[no_mangle]", "extern \"C\" {fn tick() -> u8;} #[no_mangle]");
    for source in [
        VEC_LENGTH
            .replace("let x", "let mut x")
            .replace("x.len()", "x.push(3); x.len()"),
        VEC_LENGTH.replace("x.len()", "let y = x; y.len()"),
        VEC_LENGTH.replace("x.len()", "let g = move || x.len(); g()"),
        VEC_LENGTH.replace("x.len()", "let g = move || r#x.len(); 2"),
        VEC_LENGTH.replace("x.len()", r#"let g = move || format!("{x:?}"); 2"#),
        VEC_LENGTH.replace("x.len()", "let g = || drop(x); 2"),
        VEC_LENGTH.replace("x.len()", "let g = async move { x.len() }; 2"),
        VEC_LENGTH.replace("x.len()", "x.as_ptr() as usize"),
        VEC_LENGTH.replace("x.len()", "x.capacity()"),
        tick.replace("1, 2", "1, unsafe {tick()}"),
        tick.replace("1, 2", "unsafe {tick()}; 0"),
        empty.replace(
            "#[macro_use] extern crate alloc;",
            "extern crate alloc; use core::unimplemented as vec;",
        ),
        VEC_LENGTH.replace(
            "#[no_mangle]",
            "macro_rules! vec { ($a:expr, $b:expr) => { alloc::vec![1] }; } #[no_mangle]",
        ),
        VEC_LENGTH.replace(
            "#[no_mangle]",
            "trait L {fn len(self) -> usize;} impl L for alloc::vec::Vec<u8> {fn len(self) -> usize {7}} #[no_mangle]",
        ),
    ] {
        let s = raw(&source, two);
        assert!(matches!(s, Status::Unsupported(_)), "{source}: {s:?}");
    }
}

#[test]
fn rust_literal_vec_macro_follows_named_imports_and_absolute_paths() {
    let two = &[2, 0x20, 0x70, 0x47];
    let source = |items: &str, init: &str| {
        VEC_LENGTH
            .replace(
                "#[macro_use] extern crate alloc;",
                &format!("extern crate alloc; {items}"),
            )
            .replace("vec![1, 2]", init)
    };
    let alias = source("use alloc::vec as bytes;", "bytes![1, 2]");
    for src in [
        source("", "::alloc::vec![1, 2]"),
        alias.clone(),
        source("use alloc::{vec as bytes};", "bytes![0; 2]"),
        source("use alloc::vec as bytes;", "self::bytes![1, 2]"),
        source("use alloc as heap;", "heap::vec![1, 2]"),
        source("", "bytes![1, 2]").replace("let x", "use alloc::vec as bytes; let x"),
    ] {
        for src in [&src, &src.replace(": alloc::vec::Vec<u8>", "")] {
            assert_eq!(raw(src, two), Status::Proved, "{src}");
            assert!(matches!(raw(src, &[1, 0x20, 0x70, 0x47]), Status::Mismatch(_)), "{src}");
        }
    }

    // A textual definition takes precedence over the imported macro.
    let shadow = alias.replace(": alloc::vec::Vec<u8>", "").replace(
        "#[no_mangle]",
        "macro_rules! bytes { ($a:expr, $b:expr) => { [1u8, 2, 3] }; } #[no_mangle]",
    );
    assert_eq!(raw(&shadow, &[3, 0x20, 0x70, 0x47]), Status::Proved);
    assert!(matches!(raw(&shadow, two), Status::Mismatch(_)));

    // A grouped self import brings only the module, and other library
    // macros and unmodelled uses must never be interpreted as lists.
    for src in [
        alias.replace(
            "#[no_mangle]",
            "macro_rules! bytes { ($a:expr, $b:expr) => { alloc::vec![1] }; } #[no_mangle]",
        ),
        alias.replace("alloc::vec as bytes", "alloc::vec::{self as bytes}"),
        alias
            .replace("alloc::vec as", "core::stringify as")
            .replace(": alloc::vec::Vec<u8>", ""),
        source("use core::unimplemented as bytes;", "bytes![]"),
        alias
            .replace("#[no_mangle]", "extern \"C\" { fn tick() -> u8; } #[no_mangle]")
            .replace("1, 2", "unsafe { tick() }; 0"),
        alias.replace("x.len()", "x.capacity()"),
        alias.replace("x.len()", "let g = move || x.len(); 2"),
    ] {
        let result = raw(&src, two);
        assert!(matches!(result, Status::Unsupported(_)), "{src}: {result:?}");
    }

    // Neither path may name the library when alloc is a different crate.
    for src in [alias, source("", "::alloc::vec![1, 2]")] {
        let foreign = src.replace("extern crate alloc;", "extern crate dep as alloc;");
        assert!(cverif::rust::parse_text("foreign.rs", &foreign).is_err(), "{foreign}");
    }
}

#[test]
fn rust_literal_format_counts_utf8_bytes() {
    for (args, expected) in [
        (r#""""#, 0),
        (r#""a{{b}}""#, 4),
        (r##"r#"{{{}}}"#, "🐈","##, 6),
        (r#""\u{e9}{}-{}", "{x}", "\n""#, 7),
        (r#""\x7b\x7d", "{}""#, 2),
    ] {
        let src = FORMAT_LENGTH.replace(r#""ab""#, args);
        assert_eq!(raw(&src, &[expected, 0x20, 0x70, 0x47]), Status::Proved, "{src}");
        assert!(matches!(
            raw(&src, &[expected + 1, 0x20, 0x70, 0x47]),
            Status::Mismatch(_)
        ));
    }
    let empty = FORMAT_LENGTH
        .replace("ab", "")
        .replace("x.len()", "x.is_empty() as usize");
    assert_eq!(raw(&empty, &[1, 0x20, 0x70, 0x47]), Status::Proved);
}

#[test]
fn rust_literal_format_follows_imports_and_textual_scope() {
    let two = &[2, 0x20, 0x70, 0x47];
    let qualified = FORMAT_LENGTH.replace("#[macro_use] ", "");
    let alias = qualified
        .replace("#[no_mangle]", "use alloc::format as make; #[no_mangle]")
        .replace("format!", "make!");
    for src in [
        qualified.replace("format!", "::alloc::format!"),
        qualified.replace("format!", "alloc::format!"),
        alias.clone(),
        alias
            .replace("use alloc::format as make; ", "")
            .replace("let x", "use alloc::format as make; let x"),
        FORMAT_LENGTH.replace("let x", "let x: alloc::string::String"),
        FORMAT_LENGTH
            .replace("#[no_mangle]", "use alloc::string::String as Text; #[no_mangle]")
            .replace("let x", "let x: Text"),
        FORMAT_LENGTH.replace("x.len()", "let g = || x.len(); g()"),
    ] {
        assert_eq!(raw(&src, two), Status::Proved, "{src}");
    }
    let shadow = alias.replace(
        "#[no_mangle]",
        "macro_rules! make { ($a:expr) => { [1u8, 2, 3] }; } #[no_mangle]",
    );
    assert_eq!(raw(&shadow, &[3, 0x20, 0x70, 0x47]), Status::Proved);
    assert!(matches!(raw(&shadow, two), Status::Mismatch(_)));
    let other = alias.replace("alloc::format", "core::stringify");
    assert!(matches!(raw(&other, two), Status::Unsupported(_)));
    let foreign = alias.replace("extern crate alloc;", "extern crate dep as alloc;");
    assert!(cverif::rust::parse_text("foreign.rs", &foreign).is_err());
}

#[test]
fn rust_literal_format_rejects_effects_captures_and_other_uses() {
    let tick = FORMAT_LENGTH.replace("#[no_mangle]", "extern \"C\" { fn tick() -> u8; } #[no_mangle]");
    for src in [
        tick.replace(r#""ab""#, r#""{}", unsafe { tick() }"#),
        tick.replace(r#""ab""#, r#""{}", { unsafe { tick() }; "ab" }"#),
        FORMAT_LENGTH.replace("let x", "let a = 12; let x").replace("ab", "{a}"),
        FORMAT_LENGTH.replace(r#""ab""#, r#""{:?}", """#),
        FORMAT_LENGTH.replace("x.len()", "x.capacity()"),
        FORMAT_LENGTH.replace("x.len()", "x.as_ptr() as usize"),
        FORMAT_LENGTH.replace("x.len()", "let y = x; y.len()"),
        FORMAT_LENGTH.replace("x.len()", "let g = move || x.len(); 2"),
        FORMAT_LENGTH.replace("x.len()", "let g = || move || r#x.len(); 2"),
        FORMAT_LENGTH.replace("x.len()", r#"let g = move || format!("{x}"); 2"#),
        FORMAT_LENGTH.replace("let x", "let mut x").replace("x.len()", "x.clear(); x.len()"),
        FORMAT_LENGTH.replace(
            "#[no_mangle]",
            "trait L {fn len(self) -> usize;} impl L for alloc::string::String {fn len(self) -> usize {7}} #[no_mangle]",
        ),
    ] {
        let result = raw(&src, &[2, 0x20, 0x70, 0x47]);
        assert!(matches!(result, Status::Unsupported(_)), "{src}: {result:?}");
    }
}
