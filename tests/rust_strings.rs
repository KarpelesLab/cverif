//! UTF-8 string and byte string literals and borrowed str views.
use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_string_literals_and_views() {
    rust_source::check_fixture("rust_strings", 16);
}

fn zero(src: &str) -> Status {
    let prog = cverif::rust::parse_text("string.rs", src).unwrap();
    let image = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&prog, &image, &Default::default()).funcs.remove(0).status
}

#[test]
fn invalid_literals_and_unchecked_string_access_fail_closed() {
    for body in [
        r#""\u{dfff}".len()"#,
        r#""\u{_10}".len()"#,
        r#""\x80".len()"#,
        r#""\x+1".len()"#,
        r#"b"\u{a0}".len()"#,
        r#"b"ü".len()"#,
        r#"br"猫".len()"#,
        r#""bad\z".len()"#,
        r#""foo"suffix.len()"#,
        r#"s.as_bytes()[0] as usize"#,
        r#"(&s[..2]).len()"#,
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(s:&str)->usize {{ {body} }}"#);
        let result = zero(&src);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

#[test]
fn rust_literals_have_no_terminator_and_str_checks_all_bytes() {
    for body in [
        r#""".len()"#,
        r#"b"".len()"#,
        r#""Ω".len() - 2"#,
        r#"br"abc".len() - 3"#,
        "\"a\r\nb\".len() - 3",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f()->usize {{ {body} }}"#);
        assert_eq!(zero(&src), Status::Proved, "{body}");
    }
    for body in [
        r#""a\0b".as_bytes()[2] as u32"#,
        r#"b"\xff"[0] as u32"#,
        "if s.len() == 1 && s.as_bytes()[0] == 255 { 1 } else { 0 }",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(s:&str)->u32 {{ {body} }}"#);
        let result = zero(&src);
        assert!(matches!(result, Status::Mismatch(_)), "{body}: {result:?}");
    }
}

#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

fn run(src: &str, image: &Image) -> cverif::verify::Report {
    let prog = cverif::rust::parse_text("strings.rs", src).unwrap();
    verify(&prog, image, &Default::default())
}

fn compare_fixture(name: &str, level: &str, expected: usize) -> Option<(String, Image)> {
    use std::{path::Path, process::Command};
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        return None;
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/corpus/{name}.rs"));
    let obj = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{level}.o"));
    let result = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            target,
            "-C",
            &format!("opt-level={level}"),
        ])
        .arg(&src)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let program = std::fs::read_to_string(src).unwrap();
    let mut image = Image::from_elf(&std::fs::read(&obj).unwrap()).unwrap();
    if image.externals.values().any(|name| name == "memcmp") {
        let r = run(&program, &image);
        assert!(
            r.funcs
                .iter()
                .any(|f| matches!(&f.status,Status::Unsupported(why) if why.contains("memcmp")))
        );
        assert!(!r.funcs.iter().any(|f| matches!(&f.status, Status::Mismatch(_))));
        if let Some(why) = toolchain::arm_link_missing() {
            eprintln!("skipping linked memcmp test: {why}");
            return None;
        }
        image = Image::from_elf(&minilib::read(&obj)).unwrap();
    }
    let r = run(&program, &image);
    let mut functions = 0;
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{f:?}");
        if f.name != "memcmp" {
            functions += 1;
        }
    }
    assert_eq!(functions, expected);
    Some((program, image))
}

#[test]
fn rustc_byte_comparisons() {
    let Some((program, image)) = compare_fixture("rust_comparisons", "3", 16) else {
        return;
    };
    let wrong = program
        .replace("GET", "GOT")
        .replace(".rs", ".ts")
        .replace("猫", "犬")
        .replace("aZ", "az");
    let r = run(&wrong, &image);
    for name in ["prefix", "suffix", "ne"] {
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
    let fold = r.funcs.iter().find(|f| f.name == "fold").unwrap();
    assert_eq!(fold.status, Status::Proved);
}

#[test]
fn unbounded_comparisons_must_not_assume_short_inputs() {
    for body in ["s == t", "s.starts_with(t)", "t.ends_with(s)", "s.is_ascii()"] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(s:&str,t:&str)->bool {{ {body} }}"#);
        let result = zero(&src);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

#[test]
fn rustc_str_slicing_and_boundaries() {
    rust_source::check_fixture("rust_str_slices", 9);
}

#[test]
fn slicing_through_utf8_characters_is_a_panic_obligation() {
    for body in [
        r#"let _ = &"é"[1..];"#,
        r#"let _ = &"é"[..=0];"#,
        r#"let _ = &"é"[1..1];"#,
        r#"let _ = &"x🦀!"[2..4];"#,
        "if s.len() >= 2 { let _ = &s[..2]; }",
        "if s.len() >= 2 { let _ = &s[2..]; }",
        "if s.len() >= 2 { let _ = &s[2..2]; }",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(s:&str)->usize {{ {body} 0 }}"#);
        let result = zero(&src);
        assert!(
            matches!(&result, Status::Unsupported(why) if why.contains("UTF-8")),
            "{body}: {result:?}"
        );
    }
    for body in [
        r#""é".is_char_boundary(1)"#,
        r#""é".is_char_boundary(3)"#,
        "s.is_char_boundary(s.len()) == false",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(s:&str)->bool {{ {body} }}"#);
        assert_eq!(zero(&src), Status::Proved, "{body}");
    }
}

#[test]
fn beginning_of_str_assumption_is_local_to_slicing() {
    let src = r#"#[no_mangle] pub extern "C" fn f(s:&str)->bool {
        let _ = &s[..0];
        !s.is_empty() && (s.as_bytes()[0] & 0xc0) == 0x80
    }"#;
    let image = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let run = |src: &str| {
        let prog = cverif::rust::parse_text("first.rs", src).unwrap();
        verify(&prog, &image, &Default::default()).funcs.remove(0)
    };
    let f = run(src);
    assert_eq!(f.status, Status::Proved);
    assert!(f.assumes.iter().any(|s| s.contains("continuation byte")));
    for body in [
        src.replace("let _ = &s[..0];", ""),
        src.replace("&str", "&[u8]").replace(".as_bytes()", ""),
    ] {
        let f = run(&body);
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        assert!(!f.assumes.iter().any(|s| s.contains("continuation byte")));
    }
    assert!(matches!(
        run(&src.replace("== 0x80", "== 0x40")).status,
        Status::Mismatch(_)
    ));
}

#[test]
fn borrowed_byte_and_single_element_views() {
    const SOURCE: &str = include_str!("corpus/rust_borrowed_views.rs");
    rust_source::check_fixture_with("rust_borrowed_views", 6, |image| {
        let wrong = SOURCE
            .replace("text(bytes)", "text(&bytes[..0])")
            .replace("unchecked(bytes)", "unchecked(&bytes[..3])")
            .replace("make_ascii_uppercase", "make_ascii_lowercase")
            .replace("core::slice::from_ref(word)", "&core::slice::from_ref(word)[..0]")
            .replace("^= 37", "^= 38")
            .replace("*count += 1", "*count += 2");
        let report = run(&wrong, image);
        assert_eq!(report.funcs.len(), 6);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn borrowed_views_check_argument_types_and_name_resolution() {
    for body in [
        "unsafe { core::str::from_utf8_unchecked(words) }.len()",
        "core::slice::from_ref(p).len()",
        "core::slice::from_ref::<u8>(word).len()",
        "if !bytes.is_empty() && bytes[0] == 255 { core::str::from_utf8(bytes).unwrap().len() } else { 0 }",
    ] {
        let src =
            format!("#[no_mangle] fn f(words: &[u16], p: *const u8, word: &u16, bytes: &[u8]) -> usize {{ {body} }}");
        let result = zero(&src);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
    let src = r#"
        mod local { pub fn from_utf8_unchecked(_: &[u8]) -> &str { "" } }
        use local::from_utf8_unchecked;
        #[no_mangle] fn f(s: &[u8]) -> usize { from_utf8_unchecked(s).len() }
    "#;
    assert_eq!(zero(src), Status::Proved);
}

#[test]
fn utf8_scans_in_both_directions() {
    const SOURCE: &str = include_str!("corpus/rust_utf8_scan.rs");
    rust_source::check_fixture_with("rust_utf8_scan", 2, |image| {
        let changed = SOURCE
            .replace("\r\n", "\n")
            .replace("&s[..len]", "&s[len..]")
            .replace("    i\n}", "    i + 1\n}");
        let report = run(&changed, image);
        assert_eq!(report.funcs.len(), 2);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn continuation_limit_is_for_four_adjacent_bytes_of_one_string() {
    let image = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for indices in [[1, 2, 3, 4], [4, 3, 2, 1]] {
        let tests = indices.map(|i| format!("!s.is_char_boundary({i})"));
        let all = tests.join(" && ");
        let src = format!("#[no_mangle] pub fn f(s: &str) -> bool {{ s.len() >= 6 && {all} }}");
        let f = run(&src, &image).funcs.remove(0);
        assert_eq!(f.status, Status::Proved, "{f:?}");
        assert!(f.assumes.iter().any(|s| s.contains("three consecutive")), "{f:?}");

        // Three continuation bytes are possible, as are three followed
        // by another one separated from them by a leading byte.
        for different in [
            src.replace(&all, &tests[..3].join(" && ")),
            src.replace("boundary(4)", "boundary(5)"),
            src.replace("&str", "&[u8]")
                .replace(&all, &indices.map(|i| format!("(s[{i}] & 0xc0) == 0x80")).join(" && ")),
            src.replace("s: &str", "s: &str, t: &str")
                .replace("!s.is_char_boundary(4)", "t.len() >= 5 && !t.is_char_boundary(4)"),
        ] {
            let f = run(&different, &image).funcs.remove(0);
            assert!(matches!(f.status, Status::Mismatch(_)), "{different}: {f:?}");
            assert!(!f.assumes.iter().any(|s| s.contains("three consecutive")));
        }
    }
}

#[test]
fn rustc_optional_str_views() {
    rust_source::check_fixture("rust_str_get", 15);
}

#[test]
fn optional_str_views_preserve_panics_and_none() {
    for body in [
        r#""é".get(..1).unwrap().len()"#,
        "s.get(i..).unwrap().len()",
        r#"s.get(..).unwrap_or(&"é"[1..]).len()"#,
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(s:&str,i:usize)->usize {{ {body} }}"#);
        let status = zero(&src);
        assert!(matches!(status, Status::Unsupported(_)), "{body}: {status:?}");
    }
    for body in [
        r#""é".get(..1).is_none()"#,
        r#""é".get(1..1).is_none()"#,
        r#""é".get(2..2).is_some()"#,
        "s.get(..=usize::MAX).is_none()",
        "s.get(i..).is_some()",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(s:&str,i:usize)->bool {{ {body} }}"#);
        let status = zero(&src);
        assert!(matches!(status, Status::Mismatch(_)), "{body}: {status:?}");
    }
}

#[test]
fn rustc_string_patterns_and_split_views() {
    for level in ["2", "s"] {
        compare_fixture("rust_str_patterns", level, 6);
    }
}

#[test]
fn selecting_the_left_split_also_checks_the_right_boundary() {
    for body in [
        r#""é".split_at(1).0.len()"#,
        r#""é".split_at(1).1.len()"#,
        "s.split_at(i).0.len()",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(s:&str,i:usize)->usize {{ {body} }}"#);
        let status = zero(&src);
        assert!(matches!(status, Status::Unsupported(_)), "{body}: {status:?}");
    }
    let src = r#"#[no_mangle] pub extern "C" fn f(s:&str)->u32 {
        match s { "go" => 1, "go" | "" => 2, _ => 0 }
    }"#;
    assert!(matches!(zero(src), Status::Mismatch(_)));
    let one = src.replace("=> 1,", "=> 0,").replace(" | \"\"", "");
    assert_eq!(zero(&one), Status::Proved);
}

#[test]
fn rustc_string_and_byte_stripping() {
    for level in ["2", "s", "z"] {
        let Some((program, image)) = compare_fixture("rust_str_strip", level, 6) else {
            continue;
        };
        let wrong = program
            .replace("GET ", "PUT ")
            .replace(".rs", ".ts")
            .replace('猫', "犬")
            .replace(r"\x80", r"\x81")
            .replace("body[1]", "body[0]")
            .replace(r#""]""#, r#"")""#);
        let r = run(&wrong, &image);
        for f in &r.funcs {
            if f.name != "memcmp" {
                assert!(matches!(f.status, Status::Mismatch(_)), "{level} {f:?}");
            }
        }
    }
}

#[test]
fn strip_views_preserve_evaluation_order_and_absence() {
    for body in [
        r#"s.strip_prefix("").unwrap().len().wrapping_sub(s.len())"#,
        r#"s.strip_suffix("").unwrap().len().wrapping_sub(s.len())"#,
        r#""猫".strip_prefix("猫").unwrap().len()"#,
        r#""猫".strip_suffix('猫').unwrap().len()"#,
        r#"b"".strip_prefix(b"\0").is_some() as usize"#,
        r#""a".strip_suffix("aa").is_some() as usize"#,
        r#"let mut i = 0usize;
           let v = { i += 1; "ab" }.strip_prefix({ i *= 2; "a" });
           i.wrapping_sub(2) | (v.unwrap().as_bytes()[0] as usize ^ 98)"#,
    ] {
        let src = format!(r#"#[no_mangle] fn f(s:&str)->usize {{ {body} }}"#);
        assert_eq!(zero(&src), Status::Proved, "{body}");
    }
    for body in [
        r#"s.strip_prefix("go").unwrap().len()"#,
        r#""".strip_suffix("x").unwrap().len()"#,
        r#"s.strip_suffix(t).is_some() as usize"#,
    ] {
        let src = format!(r#"#[no_mangle] fn f(s:&str, t:&str)->usize {{ {body} }}"#);
        let result = zero(&src);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

#[test]
fn rustc_ascii_trim_views() {
    for level in ["2", "s", "z"] {
        let Some((program, image)) = compare_fixture("rust_trim_ascii", level, 6) else {
            continue;
        };
        // Reversing the two passes changes only the pointer of an
        // all-whitespace result. Also reverse each one-sided scan.
        let wrong = program
            .replace("trim_ascii_start()", "TRAIL()")
            .replace("trim_ascii_end()", "trim_ascii_start()")
            .replace("TRAIL()", "trim_ascii_end()")
            .replace("s.trim_ascii()", "s.trim_ascii_end().trim_ascii_start()");
        let r = run(&wrong, &image);
        assert_eq!(r.funcs.len(), 6);
        for f in &r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{level} {f:?}");
        }
        check_ascii_helper(&program, &image, level, "5asciiSh10trim_ascii");
    }
}

#[test]
fn rustc_trim_both_unbounded() {
    for level in ["2", "s", "z"] {
        let Some((program, image)) = compare_fixture("rust_trim_both", level, 3) else {
            continue;
        };
        // Omit the back scan. In unrolled builds do so only when
        // the front scan has consumed at least one full group.
        let replacement = if level == "2" {
            "{ let t = s.trim_ascii_start();
               if s.len() - t.len() >= 4 { t } else { t.trim_ascii_end() } }"
        } else {
            "s.trim_ascii_start()"
        };
        let wrong = program.replace("s.trim_ascii()", replacement);
        let r = run(&wrong, &image);
        assert_eq!(r.funcs.len(), 3);
        for f in &r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{level} {f:?}");
        }
        check_ascii_helper(&program, &image, level, "5asciiSh10trim_ascii");
    }
}

fn check_ascii_helper(program: &str, image: &Image, level: &str, suffix: &str) {
    // If core's byte helper was outlined, replace it with bx lr.
    // Keeping its original name must not preserve the proof.
    if let Some(helper) = image.symbols.iter().find(|s| s.name.ends_with(suffix)) {
        let mut mutant = image.clone();
        let seg = mutant
            .segments
            .iter_mut()
            .find(|s| helper.addr >= s.addr && ((helper.addr - s.addr) as usize) < s.data.len())
            .unwrap();
        let off = (helper.addr - seg.addr) as usize;
        seg.data[off..off + 2].copy_from_slice(&0x4770u16.to_le_bytes());
        let r = run(program, &mutant);
        assert!(
            r.funcs.iter().any(|f| matches!(f.status, Status::Mismatch(_))),
            "{level}"
        );
    }
}

#[test]
fn trim_ascii_checks_bytes_and_receiver_evaluation() {
    for body in [
        r#""".trim_ascii().len()"#,
        r#"b" \t\n\x0c\r".trim_ascii().len()"#,
        r#"b" \x0b\xff\0 ".trim_ascii().len() ^ 3"#,
        r#"" \u{a0} ".trim_ascii().as_bytes().len() ^ 2"#,
        r#"let mut i = 0usize;
           let v = { i += 1; " a " }.trim_ascii();
           (i ^ 1) | (v.len() ^ 1)"#,
        r#"let x = [9u8, 65, 10]; x.trim_ascii()[0] as usize ^ 65"#,
    ] {
        let src = format!("#[no_mangle] fn f()->usize {{ {body} }}");
        assert_eq!(zero(&src), Status::Proved, "{body}");
    }
    for src in [
        "#[no_mangle] fn f(x:&[u16])->usize { x.trim_ascii().len() }",
        "#[no_mangle] fn f(x:&str)->usize { x.trim_ascii(0).len() }",
        "trait Other { fn trim_ascii(self) -> Self; }
         impl Other for &[u8; 2] { fn trim_ascii(self) -> Self { self } }
         #[no_mangle] fn f(x:&[u8; 2])->usize { x.trim_ascii().len() }",
    ] {
        assert!(matches!(zero(src), Status::Unsupported(_)), "{src}");
    }
}

#[test]
fn shrinking_views_check_every_length() {
    for level in ["2", "s", "z"] {
        let Some((program, image)) = compare_fixture("rust_slice_countdown", level, 3) else {
            continue;
        };
        // Leave whitespace in place and truncate the word scan only
        // after it has already removed six trailing zeroes.
        let wrong = program
            .replace("s.trim_ascii_start()", "s")
            .replace("s.trim_ascii_end()", "s")
            .replace("n -= 1;", "n -= 1; if s.len() - n == 6 { break; }");
        let r = run(&wrong, &image);
        assert_eq!(r.funcs.len(), 3);
        for f in &r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{level} {f:?}");
        }
    }
}

#[test]
fn rustc_in_place_ascii_conversion() {
    for level in ["s", "z", "2"] {
        let Some((program, image)) = compare_fixture("rust_make_ascii", level, 7) else {
            continue;
        };
        let wrong = program
            .replace("make_ascii_uppercase", "LOWER")
            .replace("make_ascii_lowercase", "make_ascii_uppercase")
            .replace("LOWER", "make_ascii_lowercase");
        let r = run(&wrong, &image);
        assert_eq!(r.funcs.len(), 7);
        for f in &r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{level} {f:?}");
        }
        check_ascii_helper(&program, &image, level, "5asciiSh20make_ascii_lowercase");
    }
}

#[test]
fn in_place_ascii_preserves_non_letters_and_evaluates_the_place_once() {
    for body in [
        r#"let mut a = [0u8, 0x80, 0xff, 0x5b];
           a.make_ascii_lowercase();
           (a[0] | (a[1] ^ 0x80) | (a[2] ^ 0xff) | (a[3] ^ 0x5b)) as usize"#,
        r#"let mut c = '猫'; c.make_ascii_uppercase(); (c as usize) ^ 0x732b"#,
        r#"let mut i = 0usize; let mut a = [97u8, 98];
           a[{ i += 1; 0 }].make_ascii_uppercase();
           (i ^ 1) | ((a[0] ^ 65) as usize) | ((a[1] ^ 98) as usize)"#,
        r#"let mut i = 0usize; let mut a = [97u8, 98];
           a[{ i += 1; 1 }..1].make_ascii_uppercase();
           (i ^ 1) | ((a[0] ^ 97) as usize) | ((a[1] ^ 98) as usize)"#,
    ] {
        let src = format!("#[no_mangle] fn f()->usize {{ {body} }}");
        assert_eq!(zero(&src), Status::Proved, "{body}");
    }
    for src in [
        "#[no_mangle] fn f(x:&mut [u16])->usize { x.make_ascii_lowercase(); 0 }",
        "#[no_mangle] fn f(x:&mut str)->usize { x.make_ascii_uppercase(1); 0 }",
        "trait Other { fn make_ascii_lowercase(self); }
         impl Other for &mut [u8; 2] { fn make_ascii_lowercase(self) {} }
         #[no_mangle] fn f(x:&mut [u8; 2])->usize { x.make_ascii_lowercase(); 0 }",
    ] {
        assert!(matches!(zero(src), Status::Unsupported(_)), "{src}");
    }
}

#[test]
fn checked_utf8_validates_scalars_and_reports_the_first_error() {
    for bytes in [
        b"".as_slice(),
        b"\x00\x7f\xc2\x80\xdf\xbf",
        b"\xe0\xa0\x80\xed\x9f\xbf\xee\x80\x80",
        b"\xf0\x90\x80\x80\xf4\x8f\xbf\xbf",
        b"\x80",
        b"\xc0\x80",
        b"\xc1\xbf",
        b"\xe0\x9f\xbf",
        b"\xed\xa0\x80",
        b"\xf0\x8f\x80\x80",
        b"\xf4\x90\x80\x80",
        b"\xf5\x80\x80\x80",
        b"ok\xff\x80",
        b"\xc2\x80\xe2\x82!",
        b"abc\xf1\x80\x80!",
        b"abc\xf1\x80!",
        b"abc\xf1!",
        b"\xc2",
        b"\xe0\xa0",
        b"\xf0\x90\x80",
    ] {
        let input: String = bytes.iter().map(|b| format!("\\x{b:02x}")).collect();
        let expected = match std::str::from_utf8(bytes) {
            Ok(s) => format!("Ok(s) => s.len() ^ {}, Err(_) => 1", s.len()),
            Err(e) => format!(
                "Ok(_) => 1, Err(e) => (e.valid_up_to() ^ {}) | (e.error_len().unwrap_or(42) ^ {})",
                e.valid_up_to(),
                e.error_len().unwrap_or(42)
            ),
        };
        let src = format!(
            r#"use core::str::from_utf8 as read;
            #[no_mangle] fn f() -> usize {{ match read(b"{input}") {{ {expected} }} }}"#
        );
        assert_eq!(zero(&src), Status::Proved, "{src}");
    }
}

#[test]
fn checked_utf8_preserves_views_and_panic_obligations() {
    for body in [
        r#"core::str::from_utf8(b"ab").unwrap().as_bytes()[1] as usize ^ 98"#,
        r#"core::str::from_utf8(b"\xff").unwrap_or("fallback").len() ^ 8"#,
        r#"core::str::from_utf8(b"a\xff").err().unwrap().valid_up_to() ^ 1"#,
        r#"core::str::from_utf8(b"\xe2").unwrap_err().error_len().is_some() as usize"#,
        r#"core::str::from_utf8(b"a").or(core::str::from_utf8(b"")).unwrap().len() ^ 1"#,
        r#"core::str::from_utf8(b"x\xff").and(core::str::from_utf8(b"")).unwrap_err().valid_up_to() ^ 1"#,
        r#"let mut i = 0; let r = core::str::from_utf8({i += 1; b"a"}); r.unwrap_or({i += 1; ""}).len() + i - 3"#,
        "if s.len() > 1 { 0 } else { (core::str::from_utf8(s).is_ok() != s.is_ascii()) as usize }",
    ] {
        let src = format!("#[no_mangle] fn f(s: &[u8]) -> usize {{ {body} }}");
        assert_eq!(zero(&src), Status::Proved, "{src}");
    }
    for body in [
        "core::str::from_utf8(words).is_ok() as usize",
        r#"core::str::from_utf8("hello").is_ok() as usize"#,
        r#"core::str::from_utf8(b"\xff").unwrap().len()"#,
        r#"core::str::from_utf8(b"a").unwrap_err().valid_up_to()"#,
        r#"core::mem::size_of_val(&core::str::from_utf8(b"\xff").unwrap_err())"#,
    ] {
        let src = format!("#[no_mangle] fn f(s: &[u8], words: &[u16]) -> usize {{ {body} }}");
        let result = zero(&src);
        assert!(matches!(result, Status::Unsupported(_)), "{src}: {result:?}");
    }
    let src = r#"
        mod local {pub fn from_utf8(_: &[u8]) -> usize {0}}
        use local::from_utf8;
        #[no_mangle] fn f(s: &[u8]) -> usize { from_utf8(s) }
    "#;
    assert_eq!(zero(src), Status::Proved);

    let mutable = r#"
        use core::str::from_utf8_mut as decode;
        #[no_mangle] fn f() -> usize {
            let mut buf = [97u8, 98];
            decode(&mut buf).unwrap().make_ascii_uppercase();
            (buf[0] ^ 65) as usize | (buf[1] ^ 66) as usize
        }
    "#;
    assert_eq!(zero(mutable), Status::Proved);
    assert_eq!(
        zero(&src.replace("from_utf8", "from_utf8_mut").replace("&[u8]", "&mut [u8]")),
        Status::Proved
    );
}

#[test]
fn checked_utf8_scans_past_the_old_slice_bound() {
    // The tail is arbitrary and can have any length. The first invalid
    // scalar still fully determines the result, including both offsets.
    for (bytes, valid, bad) in [
        (b"\xff".as_slice(), 0, 1),
        (b"\xc2\x80\xe0\x9f", 2, 1),
        (b"\xed\xa0", 0, 1),
        (b"\xf0\x8f", 0, 1),
        (b"\xf4\x90", 0, 1),
        (b"\xf4\x8f\xbf\xbf\xe2\x82!", 4, 2),
        (b"a\xf0\x90\x80!", 1, 3),
    ] {
        let mut guard = "s.len() < 1025".to_string();
        for (i, byte) in bytes.iter().enumerate() {
            guard.push_str(&format!(" || s[{i}] != {byte}"));
        }
        let src = format!(
            "#[no_mangle] fn f(s: &[u8]) -> usize {{
                if {guard} {{ return 0; }}
                match core::str::from_utf8(s) {{
                    Ok(_) => 1,
                    Err(e) => (e.valid_up_to() ^ {valid}) | (e.error_len().unwrap_or(0) ^ {bad}),
                }}
            }}"
        );
        assert_eq!(zero(&src), Status::Proved, "{src}");
        let wrong = src.replace(&format!("^ {bad})"), "^ 0)");
        assert!(matches!(zero(&wrong), Status::Mismatch(_)), "{wrong}");
    }
    // Even before a complete proof, an empty slice refutes this binary.
    let src = "#[no_mangle] fn f(s: &[u8]) -> usize { core::str::from_utf8(s).is_ok() as usize }";
    assert!(matches!(zero(src), Status::Mismatch(_)));
    // A one-byte ASCII input refutes zero even though other inputs panic.
    let src = "#[no_mangle] fn f(s: &[u8]) -> usize { core::str::from_utf8(s).unwrap().len() }";
    assert!(matches!(zero(src), Status::Mismatch(_)));
}

fn linked_fixture(fixture: &str, names: &[&str], opt: &str, check: impl Fn(bool, Image)) {
    use std::{path::Path, process::Command};
    let target = "thumbv7em-none-eabi";
    let lib = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&lib.stdout).trim()).is_dir() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{fixture}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for linked in [false, true] {
        let mut rustc = Command::new("rustc");
        let obj = dir.join(if linked { "linked.elf" } else { "input.o" });
        if linked {
            rustc
                .arg("--crate-type=bin")
                .arg(format!("-Clink-arg=--entry={}", names[0]));
            for name in &names[1..] {
                rustc.arg(format!("-Clink-arg=--undefined={name}"));
            }
        } else {
            rustc.args(["--crate-type=lib", "--emit=obj"]);
        }
        let result = rustc
            .args(["--edition=2024", "--target", target, opt, "-Cpanic=abort"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/corpus/{fixture}.rs")))
            .arg("-o")
            .arg(&obj)
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        let image = Image::from_elf(&std::fs::read(&obj).unwrap()).unwrap();
        std::fs::remove_file(obj).unwrap();
        check(linked, image);
    }
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn rustc_linked_checked_utf8() {
    const SOURCE: &str = include_str!("corpus/rust_checked_utf8.rs");
    let names = ["inspect", "text", "short", "upper", "invalid_prefix"];
    linked_fixture("rust_checked_utf8", &names, "-O", |linked, mut image| {
        let report = run(SOURCE, &image);
        assert_eq!(report.funcs.len(), 5);
        for f in report.funcs {
            let helper = if f.name == "upper" {
                "13from_utf8_mut"
            } else {
                "9from_utf8"
            };
            if !linked && image.externals.values().any(|n| n.contains(helper)) {
                assert!(
                    matches!(&f.status, Status::Unsupported(s) if s.contains(helper)),
                    "{f:?}"
                );
            } else {
                assert_eq!(f.status, Status::Proved, "{f:?}");
            }
        }
        if linked {
            for (name, wrong) in [
                (
                    "invalid_prefix",
                    SOURCE.replace("e.valid_up_to() +", "e.valid_up_to() ^"),
                ),
                ("upper", SOURCE.replace("make_ascii_uppercase", "make_ascii_lowercase")),
                ("upper", SOURCE.replace("Err(e) => e.valid_up_to(),", "Err(e) => 2,")),
            ] {
                let prog = cverif::rust::parse_text("changed.rs", &wrong).unwrap();
                let mut opts = cverif::verify::Options::default();
                opts.only.push(name.to_string());
                let report = verify(&prog, &image, &opts);
                let f = report.funcs.iter().find(|f| f.name == name).unwrap();
                assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
            }
        }
        // The linked name only selects the code to execute. Force it
        // to return success without checking the input.
        if let Some(helper) = image
            .symbols
            .iter()
            .find(|s| s.size != 0 && s.name.contains("9from_utf8"))
        {
            let addr = helper.addr;
            let seg = image
                .segments
                .iter_mut()
                .find(|s| s.addr <= addr && addr - s.addr < s.data.len() as u32)
                .unwrap();
            let i = (addr - seg.addr) as usize;
            // movs r3, #0; str r3, [r0]; bx lr
            seg.data[i..i + 6].copy_from_slice(&[0, 0x23, 3, 0x60, 0x70, 0x47]);
            let report = run(SOURCE, &image);
            let f = report.funcs.iter().find(|f| f.name == "short").unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn folded_literals_do_not_presume_an_address() {
    for op in ["==", "!="] {
        let src = format!(r#"#[no_mangle] fn f()->u32 {{ (b"abc".as_ptr() {op} b"abc".as_ptr()) as u32 }}"#);
        let status = zero(&src);
        assert!(
            matches!(&status, Status::Unsupported(s) if s.contains("share storage")),
            "{status:?}"
        );
    }
    for expr in [
        r#"b"abc".as_ptr() == b"abd".as_ptr()"#,
        r#"{let x = b"abc"; x.as_ptr() != x.as_ptr()}"#,
    ] {
        let src = format!("#[no_mangle] fn f()->u32 {{ ({expr}) as u32 }}");
        assert_eq!(zero(&src), Status::Proved);
    }
}

#[test]
fn cstr_stops_at_the_first_nul_and_validates_only_the_prefix() {
    for body in [
        r#"CStr::from_bytes_until_nul(b"").is_ok() as usize"#,
        r#"CStr::from_bytes_until_nul(b"abc").is_ok() as usize"#,
        r#"CStr::from_bytes_until_nul(b"abc").or(Err(())).is_ok() as usize"#,
        r#"CStr::from_bytes_until_nul(b"\0").or(CStr::from_bytes_until_nul(b"x")).is_err() as usize"#,
        r#"CStr::from_bytes_until_nul(b"\0a").unwrap().count_bytes()"#,
        r#"CStr::from_bytes_until_nul(b"\0").unwrap().to_bytes_with_nul().len() ^ 1"#,
        r#"CStr::from_bytes_until_nul(b"x\0abc\0").unwrap().to_bytes().len() ^ 1"#,
        r#"CStr::from_bytes_until_nul(b"x\0abc\0").unwrap().to_bytes_with_nul()[1] as usize"#,
        r#"CStr::from_bytes_until_nul(b"x\0\xff").ok().unwrap().to_str().unwrap().len() ^ 1"#,
        r#"CStr::from_bytes_until_nul(b"a\xe2\0").unwrap().to_str().unwrap_err().valid_up_to() ^ 1"#,
        r#"CStr::from_bytes_until_nul(b"\xff\0").unwrap().is_empty() as usize"#,
        r#"let mut n = 0; let c = CStr::from_bytes_until_nul({ n += 1; b"a\0" }); c.unwrap().count_bytes() ^ n"#,
    ] {
        let src = format!("use core::ffi::CStr; #[no_mangle] fn f() -> usize {{ {body} }}");
        assert_eq!(zero(&src), Status::Proved, "{body}");
    }
    for body in [
        r#"CStr::from_bytes_until_nul(b"bad").unwrap().count_bytes()"#,
        r#"CStr::from_bytes_until_nul(b"\0").unwrap().to_bytes()[0] as usize"#,
        r#"CStr::from_bytes_until_nul(b"\xff\0").unwrap().to_str().unwrap().len()"#,
        r#"CStr::from_bytes_until_nul("abc").is_ok() as usize"#,
        r#"CStr::from_bytes_until_nul(words).is_ok() as usize"#,
        r#"CStr::from_bytes_until_nul(b"x\0").unwrap().len()"#,
    ] {
        let src = format!("use std::ffi::CStr; #[no_mangle] fn f(words: &[u32]) -> usize {{ {body} }}");
        let status = zero(&src);
        assert!(matches!(status, Status::Unsupported(_)), "{body}: {status:?}");
    }
    let shadow = r#"
        mod local {pub fn from_bytes_until_nul(_: &[u8]) -> usize { 1 }}
        use local as CStr;
        #[no_mangle] fn f(bytes: &[u8]) -> usize { CStr::from_bytes_until_nul(bytes) }
    "#;
    assert!(matches!(zero(shadow), Status::Mismatch(_)));
}

#[test]
fn cstr_exact_nul_distinguishes_the_errors_and_the_shared_view() {
    let check = |body: &str| {
        zero(&format!(
            "use std::ffi::{{CStr, FromBytesWithNulError as Error}};
             #[no_mangle] fn f() -> usize {{ {body} }}"
        ))
    };
    for body in [
        r#"CStr::from_bytes_with_nul(b"").is_ok() as usize"#,
        r#"CStr::from_bytes_with_nul(b"a").is_ok() as usize"#,
        r#"CStr::from_bytes_with_nul(b"\0").unwrap().count_bytes()"#,
        r#"CStr::from_bytes_with_nul(b"\0\0").is_ok() as usize"#,
        r#"CStr::from_bytes_with_nul(b"x\0z").is_ok() as usize"#,
        r#"CStr::from_bytes_with_nul(b"x\0z\0").is_ok() as usize"#,
        r#"CStr::from_bytes_with_nul(b"\xff\0").ok().unwrap().to_str().is_ok() as usize"#,
        r#"CStr::from_bytes_with_nul(b"abc\0").unwrap().to_bytes_with_nul()[3] as usize"#,
        r#"let mut n = 0; let c = CStr::from_bytes_with_nul({ n += 1; b"x\0" }); c.unwrap().count_bytes() ^ n"#,
        r#"CStr::from_bytes_with_nul(b"\0").or(CStr::from_bytes_until_nul(b"")).is_err() as usize"#,
        r#"CStr::from_bytes_until_nul(b"x\0z").or(CStr::from_bytes_with_nul(b"")).unwrap().count_bytes() ^ 1"#,
        r#"CStr::from_bytes_with_nul(b"x\0").or(Err(())).is_err() as usize"#,
        r#"match CStr::from_bytes_with_nul(b"xx\0\0").unwrap_err() {
            Error::InteriorNul { position } => position ^ 2, Error::NotNulTerminated => 1 }"#,
        r#"if let Err(Error::InteriorNul { position: at, }) = CStr::from_bytes_with_nul(b"x\0z") {
            at ^ 1 } else { 1 }"#,
        r#"match CStr::from_bytes_with_nul(b"").err() {
            Some(Error::NotNulTerminated) => 0, _ => 1 }"#,
        r#"match CStr::from_bytes_with_nul(b"x\0z").and(CStr::from_bytes_with_nul(b"\0")) {
            Err(Error::InteriorNul { position: 1 }) => 0, _ => 1 }"#,
        r#"match Some(CStr::from_bytes_with_nul(b"\0z")) {
            Some(Err(Error::InteriorNul { .. })) => 0, _ => 1 }"#,
    ] {
        assert_eq!(check(body), Status::Proved, "{body}");
    }
    for body in [
        r#"CStr::from_bytes_with_nul(b"\0").is_ok() as usize"#,
        r#"CStr::from_bytes_with_nul(b"abc").is_err() as usize"#,
        r#"CStr::from_bytes_with_nul(b"x\0\0").is_err() as usize"#,
        r#"CStr::from_bytes_with_nul(b"a\0").unwrap().to_bytes()[0] as usize"#,
    ] {
        assert!(matches!(check(body), Status::Mismatch(_)), "{body}");
    }
    for body in [
        r#"CStr::from_bytes_with_nul(b"no").unwrap().count_bytes()"#,
        r#"CStr::from_bytes_with_nul(b"a\0b").unwrap().count_bytes()"#,
        r#"CStr::from_bytes_with_nul("str").is_ok() as usize"#,
        r#"CStr::from_bytes_with_nul(b"x").and(CStr::from_bytes_until_nul(b"")).is_ok() as usize"#,
        r#"CStr::from_bytes_until_nul(b"x").and(CStr::from_bytes_with_nul(b"")).is_ok() as usize"#,
        r#"match CStr::from_bytes_until_nul(b"") { Err(Error::NotNulTerminated) => 0, _ => 1 }"#,
        r#"match CStr::from_bytes_with_nul(b"") { Err(Error::InteriorNul { index }) => index, _ => 0 }"#,
        r#"match CStr::from_bytes_with_nul(b"") { Err(Error::InteriorNul { .. }) => 0, Ok(_) => 1 }"#,
    ] {
        assert!(matches!(check(body), Status::Unsupported(_)), "{body}");
    }
    let shadow = r#"
        mod local { pub fn from_bytes_with_nul(_: &[u8]) -> usize { 1 } }
        use local as CStr;
        #[no_mangle] fn f(bytes: &[u8]) -> usize { CStr::from_bytes_with_nul(bytes) }
    "#;
    assert!(matches!(zero(shadow), Status::Mismatch(_)));
}

#[test]
fn cstr_map_keeps_the_error_and_runs_only_on_success() {
    let check = |body: &str| {
        zero(&format!(
            "use core::ffi::{{CStr, FromBytesWithNulError as E}};
             #[no_mangle] fn f() -> usize {{ {body} }}"
        ))
    };
    for body in [
        r#"let mut n=0usize;
            let r=CStr::from_bytes_with_nul({ n += 1; b"ab\0" })
                .map(|s| { n += 2; s.count_bytes() as u64 }).map(|v| v as u8);
            (n ^ 3) | (r.unwrap() as usize ^ 2)"#,
        r#"let r=CStr::from_bytes_with_nul(b"\0x").map(|s| s.to_bytes()[0]);
            match r.unwrap_err() { E::InteriorNul { position } => position, _ => 1 }"#,
        r#"let r=CStr::from_bytes_with_nul(b"xx\0\0").map(|s| s.is_empty()).map(|b| b as u16);
            match r.err() { Some(E::InteriorNul { position }) => position ^ 2, _ => 1 }"#,
        r#"let r=CStr::from_bytes_with_nul(b"").map(|s| s.to_bytes());
            match r { Err(E::NotNulTerminated) => 0, _ => 1 }"#,
        r#"let r=CStr::from_bytes_with_nul(b"ab\0").map(|s| s.to_bytes());
            r.unwrap()[1] as usize ^ 98"#,
        r#"let mut n=0usize;
            let r=CStr::from_bytes_with_nul(b"x\0").map(|s| n += s.count_bytes());
            (n ^ 1) | r.is_err() as usize"#,
        r#"let mut n=0usize;
            let r=CStr::from_bytes_with_nul(b"x\0y").map(|_| n += 1);
            match r {Err(E::InteriorNul { position }) => n | (position ^ 1), _ => 1}"#,
        r#"let r=CStr::from_bytes_with_nul(b"z\0").map(|s| s.to_bytes()[0] as char);
            r.unwrap() as usize ^ 122"#,
        r#"let r=CStr::from_bytes_with_nul(b"x\0").map(|_| 1.5f32);
            r.unwrap().to_bits() as usize ^ 0x3fc00000"#,
    ] {
        assert_eq!(check(body), Status::Proved, "{body}");
    }
    for (body, reason) in [
        (
            r#"CStr::from_bytes_with_nul(b"\0").map(|s| s.to_bytes()[0]).unwrap() as usize"#,
            "out of bounds",
        ),
        (
            r#"CStr::from_bytes_with_nul(b"x").map(|s| s.count_bytes()).unwrap()"#,
            "unwrap or expect may panic",
        ),
    ] {
        let status = check(body);
        assert!(
            matches!(status, Status::Unsupported(ref why) if why.contains(reason)),
            "{body}: {status:?}"
        );
    }
}

#[test]
fn mapped_cstr_requires_an_explicit_library_reexport() {
    let src = r#"
        mod other {}
        #[no_mangle] fn f() -> usize {
            other::core::ffi::CStr::from_bytes_with_nul(b"ab\0")
                .map(|s| s.count_bytes()).unwrap_or(9) ^ 2
        }
    "#;
    assert!(matches!(zero(src), Status::Unsupported(_)));
    assert_eq!(
        zero(&src.replace("other {}", "other { pub use core; }")),
        Status::Proved
    );
}

#[test]
fn rustc_linked_cstr_map_preserves_the_first_nul_position() {
    const SOURCE: &str = include_str!("corpus/rust_cstr_map.rs");
    let names = ["map_len", "map_first"];
    linked_fixture("rust_cstr_map", &names, "-O", |linked, image| {
        if !linked {
            return;
        }
        let report = run(SOURCE, &image);
        assert_eq!(report.funcs.len(), names.len());
        for f in report.funcs {
            assert_eq!(f.status, Status::Proved, "{f:?}");
        }
        let wrong = SOURCE
            .replace("s.count_bytes()", "s.to_bytes_with_nul().len()")
            .replace("position + 10", "position + 11");
        let report = run(&wrong, &image);
        assert_eq!(report.funcs.len(), names.len());
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn cstr_inspect_borrows_only_the_success_and_returns_the_original_result() {
    for method in ["from_bytes_with_nul", "from_bytes_until_nul"] {
        let check = |body: &str| {
            zero(
                &format!("use core::ffi::CStr; #[no_mangle] fn f() -> usize {{ let mut n = 0usize; {body} }}")
                    .replace("CStr::parse", &format!("CStr::{method}")),
            )
        };
        for body in [
            r#"let c = CStr::parse({ n += 1; b"ab\0" })
                .inspect(|s| n += (*s).to_bytes()[1] as usize)
                .inspect(|&s| n += s.to_bytes_with_nul().len());
                (n ^ 102) | (c.unwrap().count_bytes() ^ 2)"#,
            r#"let c = CStr::parse(b"abc\0").ok().inspect(|s| {
                    let len = ({ n += 1; s }).count_bytes();
                    n += len;
                });
                (n ^ 4) | c.is_none() as usize"#,
            r#"let c = CStr::parse(b"").inspect(|s| n = s.to_bytes()[0] as usize);
                n | c.is_ok() as usize"#,
            r#"let c = CStr::parse(b"\0").inspect(|s| n += s.is_empty() as usize);
                (n ^ 1) | c.is_err() as usize"#,
        ] {
            assert_eq!(check(body), Status::Proved, "{method} {body}");
        }
        let effect = r#"let _ = CStr::parse(b"x\0").inspect(|s| n += s.count_bytes()); n"#;
        assert!(matches!(check(effect), Status::Mismatch(_)), "{method}");
        for body in [
            r#"let _ = CStr::parse(b"\0").inspect(|s| n = s.to_bytes()[0] as usize); n"#,
            r#"let _ = CStr::parse(b"\0").inspect(|s| s.count_bytes()); n"#,
            r#"let _ = CStr::parse(b"\0").inspect(|s| n = core::mem::size_of_val(s)); n"#,
            r#"let _ = CStr::parse(b"\0").inspect(|s| { let _ = &raw const *s; }); n"#,
        ] {
            let status = check(body);
            assert!(matches!(status, Status::Unsupported(_)), "{method} {body}: {status:?}");
        }
    }
}

#[test]
fn rustc_linked_cstr_inspect_observes_the_callback() {
    const SOURCE: &str = include_str!("corpus/rust_cstr_inspect.rs");
    let names = ["inspect_exact", "inspect_prefix"];
    linked_fixture("rust_cstr_inspect", &names, "-O", |linked, image| {
        if !linked {
            return;
        }
        let report = run(SOURCE, &image);
        assert_eq!(report.funcs.len(), names.len());
        for f in report.funcs {
            assert_eq!(f.status, Status::Proved, "{f:?}");
        }
        let wrong = SOURCE.replace("s.count_bytes() + 1", "s.count_bytes() + 2");
        let report = run(&wrong, &image);
        assert_eq!(report.funcs.len(), names.len());
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn cstr_unwrap_or_eagerly_selects_a_whole_view() {
    for method in ["from_bytes_with_nul", "from_bytes_until_nul"] {
        for (input, first, len) in [(r#"a\0"#, 97, 1), ("not terminated", 98, 2)] {
            let source = format!(
                r#"use core::ffi::CStr;
                #[no_mangle] fn f() -> usize {{
                    let mut n = 0;
                    let c = CStr::{method}(b"{input}").unwrap_or({{
                        n += 1;
                        CStr::{method}(b"bc\0").unwrap()
                    }});
                    (n ^ 1) | (c.count_bytes() ^ {len}) | (c.to_bytes()[0] as usize ^ {first})
                }}"#
            );
            assert_eq!(zero(&source), Status::Proved, "{source}");
            let wrong = source.replace("n += 1", "n += 2");
            assert!(matches!(zero(&wrong), Status::Mismatch(_)), "{wrong}");
        }
    }
}

#[test]
fn rustc_linked_cstr_exact_nul_preserves_the_first_position() {
    const SOURCE: &str = include_str!("corpus/rust_cstr_exact.rs");
    let names = ["exact", "classify", "inspect_error", "fallback"];
    let helper = "19from_bytes_with_nul";
    linked_fixture("rust_cstr_exact", &names, "-O", |linked, mut image| {
        let report = run(SOURCE, &image);
        assert_eq!(report.funcs.len(), names.len());
        for f in report.funcs {
            if !linked && image.externals.values().any(|n| n.contains(helper)) {
                assert!(
                    matches!(&f.status, Status::Unsupported(s) if s.contains(helper)),
                    "{f:?}"
                );
            } else {
                assert_eq!(f.status, Status::Proved, "{f:?}");
            }
        }
        if !linked {
            return;
        }
        let wrong = SOURCE
            .replacen("from_bytes_with_nul", "from_bytes_until_nul", 1)
            .replace(r#"b"n\0""#, r#"b"nn\0""#)
            .replace("=> position,", "=> position + 1,")
            .replace("=> 17,", "=> 18,");
        let report = run(&wrong, &image);
        assert_eq!(report.funcs.len(), names.len());
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }

        // The helper's name alone cannot justify a successful scan.
        if let Some(symbol) = image.symbols.iter().find(|s| s.size >= 6 && s.name.contains(helper)) {
            let addr = symbol.addr;
            let seg = image
                .segments
                .iter_mut()
                .find(|s| s.addr <= addr && addr - s.addr < s.data.len() as u32)
                .unwrap();
            let i = (addr - seg.addr) as usize;
            // movs r3, #0; str r3, [r0]; bx lr
            seg.data[i..i + 6].copy_from_slice(&[0, 0x23, 3, 0x60, 0x70, 0x47]);
            let program = cverif::rust::parse_text("cstr.rs", SOURCE).unwrap();
            let mut opts = cverif::verify::Options::default();
            opts.only.push("exact".into());
            let status = verify(&program, &image, &opts).funcs.remove(0).status;
            assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
        }
    });
}

#[test]
fn rustc_linked_cstr_checks_the_validator() {
    const SOURCE: &str = include_str!("corpus/rust_cstr.rs");
    let helper = "20from_bytes_until_nul";
    linked_fixture("rust_cstr", &["first", "prefix", "title"], "-O", |linked, mut image| {
        let report = run(SOURCE, &image);
        assert_eq!(report.funcs.len(), 3);
        for f in report.funcs {
            if !linked && image.externals.values().any(|n| n.contains(helper)) {
                assert!(
                    matches!(&f.status, Status::Unsupported(s) if s.contains(helper)),
                    "{f:?}"
                );
            } else {
                assert_eq!(f.status, Status::Proved, "{f:?}");
            }
        }
        if !linked {
            return;
        }
        let wrong = SOURCE.replace("c.to_bytes()", "c.to_bytes_with_nul()");
        let prog = cverif::rust::parse_text("changed.rs", &wrong).unwrap();
        let mut opts = cverif::verify::Options::default();
        opts.only.push("first".into());
        let status = verify(&prog, &image, &opts).funcs.remove(0).status;
        assert!(matches!(status, Status::Mismatch(_)), "{status:?}");

        // Replace the linked scan with an unconditional error.
        if let Some(symbol) = image.symbols.iter().find(|s| s.size >= 4 && s.name.contains(helper)) {
            let addr = symbol.addr;
            let seg = image
                .segments
                .iter_mut()
                .find(|s| s.addr <= addr && addr - s.addr < s.data.len() as u32)
                .unwrap();
            let i = (addr - seg.addr) as usize;
            seg.data[i..i + 4].copy_from_slice(&[0, 0x20, 0x70, 0x47]);
            let prog = cverif::rust::parse_text("cstr.rs", SOURCE).unwrap();
            let status = verify(&prog, &image, &opts).funcs.remove(0).status;
            assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
        }
    });
}

#[test]
fn chars_predicates_preserve_scalar_boundaries_and_effects() {
    for body in [
        r#"( !"".chars().all(|_| false) || "".chars().any(|_| true) ) as usize"#,
        r#"let mut s = "0å9"; let seen = s.chars().any(|c| { s = ""; c == 'å' }); (!seen || !s.is_empty()) as usize"#,
        r#"let mut n = 0; ({n += 10; "猫x🐍"}).chars().all(|c| { n += 1; c != 'x' }); n ^ 12"#,
        r#"let target = '🐍'; let check = move |c| c == target; (!"x🐍".chars().any(check)) as usize"#,
        r#"(" \u{85}\u{3000}".chars().any(|c| !c.is_whitespace())) as usize"#,
        r#"let mut n = 0; "aå猫🐍".chars().all(|c| { n += c.len_utf8(); true }); n ^ 10"#,
    ] {
        let src = format!("#[no_mangle] fn f()->usize {{ {body} }}");
        assert_eq!(zero(&src), Status::Proved, "{body}");
    }
    for body in [
        r#""猫".chars().any(|x| x == '猫')"#,
        r#""\u{10ffff}".chars().all(|x| x as u32 == 0x10ffff)"#,
        r#"core::str::from_utf8(b"\xff").is_err()"#,
    ] {
        let src = format!("#[no_mangle] fn f()->bool {{ {body} }}");
        assert!(matches!(zero(&src), Status::Mismatch(_)), "{body}");
    }
    let shadow = r#"
        trait Other {fn chars(self) -> core::str::Chars<'static>;}
        impl Other for &str {fn chars(self) -> core::str::Chars<'static> { loop {} }}
        #[no_mangle] fn f(s:&str)->bool { s.chars().any(|x| x == 'a') }
    "#;
    assert!(matches!(zero(shadow), Status::Unsupported(_)));
}

#[test]
fn rustc_chars_predicates_check_inline_and_outlined_steps() {
    const SOURCE: &str = include_str!("corpus/rust_char_predicates.rs");
    let names = ["contains", "clean", "visits"];
    for opt in ["-O", "-Copt-level=z"] {
        linked_fixture("rust_char_predicates", &names, opt, |linked, image| {
            if !linked {
                return;
            }
            let report = run(SOURCE, &image);
            assert_eq!(report.funcs.len(), names.len());
            for f in report.funcs {
                assert_eq!(f.status, Status::Proved, "{f:?}");
                assert!(f.assumes.iter().any(|a| a.contains("valid UTF-8 scalars")), "{f:?}");
                if f.name != "visits" {
                    assert!(!f.assumes.iter().any(|a| a.contains("overflow-checks")), "{f:?}");
                }
            }
            let changed = SOURCE
                .replace("x == c", "x != c")
                .replace("!c.is_control()", "c.is_control()")
                .replace("n += 1", "n += 2");
            let report = run(&changed, &image);
            assert_eq!(report.funcs.len(), names.len());
            for f in report.funcs {
                assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
            }
        });
    }
}

#[test]
fn rustc_c_string_literals_and_pointer() {
    let mut opts = cverif::c::Options::default();
    for flag in ["target_arch=\"arm\"", "target_os=\"none\"", "target_abi=\"eabi\""] {
        opts.rust.add_cfg(flag).unwrap();
    }
    rust_source::check_fixture_configured("rust_cstr_literals", 5, &opts, |image| {
        let src = include_str!("corpus/rust_cstr_literals.rs")
            .replace(r"\xff", r"\xf0")
            .replace("c\"A\"", "c\"AB\"")
            .replace("to_bytes()[2]", "to_bytes()[3]")
            .replace("c\"\".", "c\"x\".")
            .replace(r"\xfe", r"\xfd");
        let prog = cverif::c::parse_text("literals.rs", &src, &opts).unwrap();
        let report = verify(&prog, image, &Default::default());
        assert_eq!(report.funcs.len(), 5);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn c_strings_reject_interior_nuls_and_unknown_char_sign() {
    for body in [
        r#"c"\0".count_bytes()"#,
        r#"c"a\x00".count_bytes()"#,
        r#"c"\u{0}x".count_bytes()"#,
        "cr\"a\0b\".count_bytes()",
        r#"unsafe { *c"\xff".as_ptr() as usize }"#,
    ] {
        let src = format!("#[no_mangle] fn f() -> usize {{ {body} }}");
        assert!(matches!(zero(&src), Status::Unsupported(_)), "{body}");
    }
    assert_eq!(
        zero(r#"#[no_mangle] fn f()->usize {c"".to_bytes_with_nul()[0] as usize}"#),
        Status::Proved
    );
}

#[test]
fn cstr_pointer_requires_the_target_char_type() {
    let src = r#"#[no_mangle] unsafe fn f(p: *const u8) -> usize {
        unsafe { core::ffi::CStr::from_ptr(p) }.count_bytes()
    }"#;
    assert!(matches!(zero(src), Status::Unsupported(s) if s.contains("c_char")));
    let mut opts = cverif::c::Options::default();
    for flag in ["target_arch=\"arm\"", "target_os=\"none\"", "target_abi=\"eabihf\""] {
        opts.rust.add_cfg(flag).unwrap();
    }
    let image = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for ty in ["*const i8", "*const u16", "usize"] {
        let src = src.replace("*const u8", ty);
        let p = cverif::c::parse_text("ptr.rs", &src, &opts).unwrap();
        let report = verify(&p, &image, &Default::default());
        assert!(
            matches!(&report.funcs[0].status, Status::Unsupported(s) if s.contains("c_char")),
            "{ty}"
        );
    }
}

#[test]
fn rustc_cstr_pointer_checks_the_linked_scan() {
    const SOURCE: &str = include_str!("corpus/rust_cstr_pointer.rs");
    let names = ["chars", "size", "twice", "literal", "optional"];
    let mut opts = cverif::c::Options::default();
    for flag in ["target_arch=\"arm\"", "target_os=\"none\"", "target_abi=\"eabi\""] {
        opts.rust.add_cfg(flag).unwrap();
    }
    let compare = |src: &str, image: &Image| {
        let p = cverif::c::parse_text("ptr.rs", src, &opts).unwrap();
        verify(&p, image, &Default::default())
    };
    linked_fixture("rust_cstr_pointer", &names, "-Copt-level=s", |linked, mut image| {
        let report = compare(SOURCE, &image);
        for name in names {
            let f = report.funcs.iter().find(|f| f.name == name).unwrap();
            if !linked && name != "literal" && image.externals.values().any(|n| n == "strlen") {
                assert!(
                    matches!(&f.status, Status::Unsupported(s) if s.contains("strlen")),
                    "{f:?}"
                );
            } else {
                assert_eq!(f.status, Status::Proved, "{f:?}");
                if name != "literal" {
                    assert!(f.assumes.iter().any(|a| a.contains("CStr::from_ptr")), "{f:?}");
                }
            }
        }
        if !linked {
            return;
        }
        let changed = SOURCE
            .replace("}.count_bytes()", "}.count_bytes() + 1")
            .replace("name.to_bytes_with_nul()", "name.to_bytes()")
            .replace("n * 2", "n * 3")
            // Null is a valid argument to optional. Only the other
            // branch borrows the pointer as a CStr.
            .replace("return 19;", "return 20;")
            .replace("c\"hi\"", "c\"hey\"");
        let wrong = compare(&changed, &image);
        for name in names {
            let f = wrong.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
        if let Some(helper) = image.func("strlen") {
            let at = helper.addr & !1;
            let seg = image
                .segments
                .iter_mut()
                .find(|s| s.addr <= at && at - s.addr < s.data.len() as u32)
                .unwrap();
            let offset = (at - seg.addr) as usize;
            // movs r0, #0; bx lr
            seg.data[offset..offset + 4].copy_from_slice(&[0, 0x20, 0x70, 0x47]);
            let bad = compare(SOURCE, &image);
            let f = bad.funcs.iter().find(|f| f.name == "strlen").unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
            for name in ["chars", "size", "twice", "optional"] {
                let caller = bad.funcs.iter().find(|f| f.name == name).unwrap();
                assert_ne!(caller.status, Status::Proved, "{caller:?}");
            }
        }
    });
}

#[test]
fn rustc_cstr_results_check_the_pointer_and_terminated_length() {
    const SOURCE: &str = include_str!("corpus/rust_cstr_return.rs");
    let names = ["direct", "optional", "literal", "found"];
    let mut opts = cverif::c::Options::default();
    for flag in ["target_arch=\"arm\"", "target_os=\"none\"", "target_abi=\"eabi\""] {
        opts.rust.add_cfg(flag).unwrap();
    }
    linked_fixture("rust_cstr_return", &names, "-Copt-level=s", |linked, image| {
        if !linked {
            return;
        }
        let compare = |src: &str| {
            let p = cverif::c::parse_text("return.rs", src, &opts).unwrap();
            verify(&p, &image, &Default::default())
        };
        let report = compare(SOURCE);
        for name in names {
            let f = report.funcs.iter().find(|f| f.name == name).unwrap();
            assert_eq!(f.status, Status::Proved, "{f:?}");
            assert!(f.assumes.iter().any(|a| a.contains("length including NUL")), "{f:?}");
        }

        let changed = SOURCE
            .replace("Some(unsafe { CStr::from_ptr(p) })", "None")
            .replace("unsafe { CStr::from_ptr(p) }", r#"c"other""#)
            .replace(r#"c"cat""#, r#"c"cab""#)
            .replace("from_bytes_until_nul", "from_bytes_with_nul");
        let wrong = compare(&changed);
        for name in names {
            let f = wrong.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
        let longer = compare(&SOURCE.replace(r#"c"cat""#, r#"c"cats""#));
        let literal = longer.funcs.iter().find(|f| f.name == "literal").unwrap();
        assert!(
            matches!(&literal.status, Status::Mismatch(s) if s.contains("return length")),
            "{literal:?}"
        );
    });
}

#[test]
fn cstr_signatures_require_the_native_abi_and_standard_type() {
    let none = "#[no_mangle] fn f()->core::option::Option<&'static core::ffi::CStr> { None }";
    // movs r0, #0; bx lr leaves r1 unconstrained.
    assert_eq!(zero(none), Status::Proved);
    let image = Image::from_raw(&[1, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    assert!(matches!(run(none, &image).funcs[0].status, Status::Mismatch(_)));
    for src in [
        r#"#[no_mangle] extern "C" fn f()->&'static core::ffi::CStr { c"x" }"#,
        r#"#[no_mangle] extern "C" fn f()->Option<&'static core::ffi::CStr> { None }"#,
        r#"#[no_mangle] extern "C" fn f(_s:&core::ffi::CStr)->u32 { 0 }"#,
        r#"#[no_mangle] extern "C" fn f(_s:Option<&core::ffi::CStr>)->u32 { 0 }"#,
        "#[no_mangle] fn f(_s:&mut core::ffi::CStr)->u32 { 0 }",
        "struct CStr; #[no_mangle] fn f()->Option<&'static CStr> { None }",
    ] {
        let status = zero(src);
        assert!(matches!(status, Status::Unsupported(_)), "{src}: {status:?}");
    }
}

#[test]
fn rustc_cstr_arguments_preserve_pointer_length_and_absence() {
    let mut opts = cverif::c::Options::default();
    for flag in ["target_arch=\"arm\"", "target_os=\"none\"", "target_abi=\"eabi\""] {
        opts.rust.add_cfg(flag).unwrap();
    }
    rust_source::check_fixture_configured("rust_cstr_input", 9, &opts, |image| {
        let source = include_str!("corpus/rust_cstr_input.rs");
        let changed = source
            .replace("\r\n", "\n")
            .replace("s.count_bytes()\n", "s.count_bytes() + 1\n")
            .replace("    s.to_bytes_with_nul()\n", "    s.to_bytes()\n")
            .replace("nul()[0]", "nul()[0] ^ 1")
            .replace("] == 0", "] != 0")
            .replace("s.is_empty()", "!s.is_empty()")
            .replace("None => 99", "None => 98")
            .replace("    s\n}", "    None\n}")
            .replace(" ^ d\n", " ^ d ^ 1\n");
        let changed = changed.replace("text.map_or(core::ptr::null(), CStr::as_ptr)", "core::ptr::null()");
        let p = cverif::c::parse_text("changed.rs", &changed, &opts).unwrap();
        let wrong = verify(&p, image, &Default::default());
        assert_eq!(wrong.funcs.len(), 9);
        for f in wrong.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
            assert!(f.assumes.iter().any(|s| s.contains("native &CStr arguments")), "{f:?}");
        }
    });
}

#[test]
fn cstr_arguments_have_one_nul_at_the_end() {
    for body in [
        "s.to_bytes_with_nul()[s.count_bytes()] as usize",
        "(i < s.count_bytes() && s.to_bytes()[i] == 0) as usize",
        "let t: &CStr = s; let v: Option<&CStr> = Some(t); (v.unwrap().count_bytes() != s.count_bytes()) as usize",
    ] {
        let src = format!("use core::ffi::CStr; #[no_mangle] fn f(s:&CStr,i:usize)->usize {{ {body} }}");
        assert_eq!(zero(&src), Status::Proved, "{body}");
    }
    for body in ["s.to_bytes_with_nul()[0] as usize", "s.is_empty() as usize"] {
        let src = format!("use core::ffi::CStr; #[no_mangle] fn f(s:&CStr)->usize {{ {body} }}");
        assert!(matches!(zero(&src), Status::Mismatch(_)), "{body}");
    }
}

#[test]
fn cstr_arguments_can_share_a_terminator() {
    let compare = |body: &str| {
        zero(&format!(
            "use core::ffi::CStr; #[no_mangle] fn f(a:&CStr, b:&CStr)->usize {{
                let pa = a.to_bytes_with_nul().as_ptr() as usize;
                let pb = b.to_bytes_with_nul().as_ptr() as usize;
                ({body}) as usize
            }}"
        ))
    };
    assert_eq!(
        compare("pa == pb && a.count_bytes() != b.count_bytes()"),
        Status::Proved
    );
    // The second string can be the empty suffix of a one-byte string.
    assert!(matches!(
        compare("pa + 1 == pb && a.count_bytes() == 1 && b.count_bytes() == 0"),
        Status::Mismatch(_)
    ));
    assert_eq!(
        compare("pa + 1 == pb && a.count_bytes() == 1 && b.count_bytes() == 1"),
        Status::Proved
    );
}
