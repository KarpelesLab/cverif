#[path = "support/rust_source.rs"]
mod rust_source;

use cverif::c::{Options, parse_text};
use cverif::image::Image;
use cverif::verify::{Status, verify};

const SOURCE: &str = include_str!("corpus/rust_deque.rs");
// rustc -Zprint-type-sizes for the library and this fixture on thumbv7em-none-eabi.
const RAW: &str = "items.buf.cap@0 items.buf.ptr@4";

fn deque_layouts(krate: &str, buf: &str, types: &[&str]) -> Options {
    let mut opts = Options::default();
    for ty in types {
        opts.rust
            .add_layout(&format!(
                "{krate}::{ty} size=16 align=4 items@0 items.buf@0 {buf} items.head@8 items.len@12"
            ))
            .unwrap();
    }
    opts
}

#[test]
fn rustc_deque_access_and_removal() {
    let layouts = |buf| deque_layouts("rust_deque", buf, &["Queue", "Words"]);
    let opts = layouts(RAW);
    rust_source::check_fixture_configured("rust_deque", 10, &opts, |image| {
        let changed = SOURCE
            .replace("capacity()", "capacity().wrapping_add(1)")
            .replace("unwrap_or(7)", "unwrap_or(0)")
            .replace(".back()", ".front()")
            .replace("get(i)", "get(0)")
            .replace("wrapping_add(1);", "wrapping_add(2);")
            .replace("*x = 11", "*x = 0")
            .replace("*x = 12", "*x = 0")
            .replace("*x = 13", "*x = 0")
            .replace("pop_front()", "pop_back()")
            .replace("pop_back().unwrap_or(15)", "pop_front().unwrap_or(15)");
        for (src, facts) in [
            (changed.as_str(), opts.clone()),
            (SOURCE, layouts("items.buf.cap@4 items.buf.ptr@0")),
        ] {
            let program = parse_text("rust_deque.rs", src, &facts).unwrap();
            let report = verify(&program, image, &Default::default());
            assert_eq!(report.funcs.len(), 10);
            for f in report.funcs {
                assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
            }
        }
        let opaque = parse_text("rust_deque.rs", SOURCE, &layouts("")).unwrap();
        for f in verify(&opaque, image, &Default::default()).funcs {
            assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
        }
    });
}

#[test]
fn rustc_deque_tuple_structs() {
    const SRC: &str = include_str!("corpus/rust_deque_tuple.rs");
    let mut opts = Options::default();
    // rustc places the deque before the scalar limit in Reports.
    for layout in [
        "rust_deque_tuple::Bytes size=16 align=4 0@0 0.buf@0 0.buf.cap@0 0.buf.ptr@4 0.head@8 0.len@12",
        "rust_deque_tuple::Reports size=20 align=4 0@16 1@0 1.buf@0 1.buf.cap@0 1.buf.ptr@4 1.head@8 1.len@12",
    ] {
        opts.rust.add_layout(layout).unwrap();
    }
    rust_source::check_fixture_configured("rust_deque_tuple", 4, &opts, |image| {
        let changed = SRC
            .replace("unwrap_or(7)", "unwrap_or(6)")
            .replace("len() < q", "len() <= q")
            .replace("clear()", "truncate(0)")
            .replace("report[0]", "report[1]");
        let program = parse_text("rust_deque_tuple.rs", &changed, &opts).unwrap();
        let r = verify(&program, image, &Default::default());
        assert_eq!(r.funcs.len(), 4);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn rustc_deque_truncate_preserves_the_head() {
    const SRC: &str = include_str!("corpus/rust_deque_truncate.rs");
    let opts = deque_layouts("rust_deque_truncate", "", &["Bytes", "Frames"]);
    rust_source::check_fixture_configured("rust_deque_truncate", 4, &opts, |image| {
        let changed = SRC
            .replace("truncate(n)", "truncate(n.wrapping_add(1))")
            .replace("saturating_sub(1)", "saturating_sub(2)")
            .replace("truncate(0)", "RESET")
            .replace("clear()", "truncate(0)")
            .replace("RESET", "clear()");
        let program = parse_text("rust_deque_truncate.rs", &changed, &opts).unwrap();
        let report = verify(&program, image, &Default::default());
        assert_eq!(report.funcs.len(), 4);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn linked_deque_truncate_checks_the_length_guard() {
    let src = r#"extern crate alloc;
        use alloc::collections::VecDeque;
        pub struct Frames { items: VecDeque<[u8; 64]> }
        #[no_mangle] fn f(q: &mut Frames, n: usize) { q.items.truncate(n); }"#;
    let opts = deque_layouts("rust_deque_truncate", "", &["Frames"]);
    let program = parse_text("rust_deque_truncate.rs", src, &opts).unwrap();
    let check = |image: &Image| {
        verify(&program, image, &Default::default())
            .funcs
            .into_iter()
            .find(|f| f.name == "f")
            .unwrap()
            .status
    };
    let name = "_ZN5alloc11collections9vec_deque21VecDeque$LT$T$C$A$GT$8truncate17hbf10924dd7e2285dE";
    // push {r7,lr}; bl truncate; pop {r7,pc}
    let mut code = vec![0xb580, 0xf000, 0xf801, 0xbd80];
    let mut missing = thumb(&code);
    missing.externals.insert(0x1008, name.into());
    assert!(matches!(check(&missing), Status::Unsupported(_)));

    // rustc 1.95 -Os: ldr r2,[r0,#12]; cmp r1,r2; it cc; strcc r1,[r0,#12].
    code.extend([0x68c2, 0x4291, 0xbf38, 0x60c1, 0x4770]);
    let linked = |code: &[u16]| thumb_image(code, &format!("00001000 T f\n00001008 t {name}\n"));
    assert_eq!(check(&linked(&code)), Status::Proved);
    code[6] = 0xbf00; // An unconditional store can grow the deque.
    assert!(matches!(check(&linked(&code)), Status::Mismatch(_)));
    code[4] = 0x4770; // Returning immediately skips the shrink.
    assert!(matches!(check(&linked(&code)), Status::Mismatch(_)));
}

#[test]
fn rustc_deque_array_helpers() {
    const SRC: &str = include_str!("corpus/rust_deque_frames.rs");
    let mut opts = Options::default();
    opts.rust
        .add_layout(&format!(
            "rust_deque_frames::Frames size=16 align=4 entries@0 entries.buf@0 {} entries.head@8 entries.len@12",
            RAW.replace("items.", "entries.")
        ))
        .unwrap();
    opts.rust
        .add_layout("Option<[u8;3]> size=4 align=1 tag@0 some@1")
        .unwrap();
    rust_source::check_fixture_configured("rust_deque_frames", 2, &opts, |image| {
        let changed = SRC
            .replace(".front()", ".back()")
            .replace(".pop_front()", ".pop_back()");
        let program = parse_text("rust_deque_frames.rs", &changed, &opts).unwrap();
        let report = verify(&program, image, &Default::default());
        assert_eq!(report.funcs.len(), 2);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }

        // At -Os the compiler can leave pop_front out of line. Its
        // name alone is insufficient, and returning immediately must
        // lose the proof even though the wrapper is unchanged.
        let Some(helper) = image.symbols.iter().find(|s| s.name.contains("9pop_front")) else {
            return;
        };
        let mut wrong = image.clone();
        let entry = helper.addr;
        let seg = wrong
            .segments
            .iter_mut()
            .find(|s| s.addr <= entry && entry - s.addr < s.data.len() as u32)
            .unwrap();
        let at = (entry - seg.addr) as usize;
        seg.data[at..at + 2].copy_from_slice(&0x4770u16.to_le_bytes()); // bx lr
        let program = parse_text("rust_deque_frames.rs", SRC, &opts).unwrap();
        let report = verify(&program, &wrong, &Default::default());
        let take = report.funcs.iter().find(|f| f.name == "take_frame").unwrap();
        assert_ne!(take.status, Status::Proved);
    });
}

fn push_layouts(buf: &str, types: &[&str]) -> Options {
    deque_layouts("rust_deque_push", buf, types)
}

#[test]
fn rustc_deque_push_with_spare_capacity() {
    const SRC: &str = include_str!("corpus/rust_deque_push.rs");
    let types = &["Bytes", "Words", "Frames"];
    let opts = push_layouts(RAW, types);
    rust_source::check_fixture_configured("rust_deque_push", 7, &opts, |image| {
        let check = |src: &str, layouts: &Options| {
            let program = parse_text("rust_deque_push.rs", src, layouts).unwrap();
            let mut settings = cverif::verify::Options::default();
            settings.rust_panic_abort = true;
            let report = verify(&program, image, &settings);
            assert_eq!(report.funcs.len(), 7);
            report.funcs
        };
        // Let an exactly full queue reach the push. Even with
        // panic=abort growth is not an unreachable or divergent path.
        let full = SRC.replace(" >= ", " > ").replace(" < ", " <= ");
        for f in check(&full, &opts) {
            assert!(
                matches!(&f.status, Status::Bounded(why) if why.contains("VecDeque growth")),
                "{f:?}"
            );
            assert!(f.paths > 0 && f.undefined_paths == 0, "{f:?}");
        }
        // Growth must not mask a difference on a spare-capacity path.
        // For the raw handle case change only the null return.
        let changed = full
            .replacen("return false;", "return true;", 1)
            .replace("push_front(v)", "push_back(v)")
            .replace("(*v)", "([0u8; 3])")
            .replace("|= 0x10", "|= 0x20")
            .replace("slot[2]", "slot[1]")
            .replace(
                "q.items.push_back_mut(v) as *mut u8",
                "(q.items.push_back_mut(v) as *mut u8).wrapping_add(1)",
            );
        for f in check(&changed, &opts) {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
        for f in check(SRC, &push_layouts("", types)) {
            assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
        }
    });
}

fn thumb_image(code: &[u16], symbols: &str) -> Image {
    let code: Vec<_> = code.iter().copied().flat_map(u16::to_le_bytes).collect();
    let mut image = Image::from_raw(&code, 0x1000, symbols).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    image.profile.unaligned = true;
    image
}

fn thumb(code: &[u16]) -> Image {
    thumb_image(code, "00001000 T f\n")
}

#[test]
fn deque_capacity_and_push_length_bounds() {
    // rustc can fold this entire push to returning false. Even on a
    // build which leaves the test in place the high bit is invalid.
    let src = r#"extern crate alloc;
        use alloc::collections::VecDeque;
        pub struct Bytes { items: VecDeque<u8> }
        #[no_mangle] fn f(q: &mut Bytes) -> bool {
            if q.items.capacity() > 0x7fff_ffff && q.items.len() < q.items.capacity() {
                q.items.push_front(1);
                true
            } else { false }
        }"#;
    let opts = push_layouts(RAW, &["Bytes"]);
    let check = |src: &str| {
        let program = parse_text("rust_deque_push.rs", src, &opts).unwrap();
        let image = thumb(&[0x2000, 0x4770]); // movs r0, #0; bx lr
        verify(&program, &image, &Default::default()).funcs.remove(0)
    };
    let f = check(src);
    assert_eq!(f.status, Status::Proved, "{f:?}");
    assert!(f.assumes.iter().any(|a| a.contains("RawVec capacity")));
    // The largest representable capacity can still have a spare slot,
    // and at zero capacity a push still needs to grow.
    let max = check(&src.replace("> 0x7fff_ffff", "== 0x7fff_ffff"));
    assert!(matches!(max.status, Status::Mismatch(_)), "{max:?}");
    let zero = check(&src.replace(" > 0x7fff_ffff && q.items.len() < q.items.capacity()", " == 0"));
    assert!(
        matches!(&zero.status, Status::Bounded(why) if why.contains("VecDeque growth")),
        "{zero:?}"
    );
    assert!(zero.assumes.iter().any(|a| a.contains("length does not exceed")));
    // Neither a previous update to the descriptor nor a write through
    // a raw pointer may disappear when the subsequent guard folds.
    let clear = src.replace("if q.", "q.items.clear(); if q.");
    let raw = src
        .replace("fn f(q: &mut Bytes)", "unsafe fn f(q: *mut u32, out: *mut u32)")
        .replace("if q.", "*out = 1; let q = &mut *q.cast::<Bytes>(); if q.");
    for changed in [clear, raw] {
        let f = check(&changed);
        assert!(
            matches!(&f.status, Status::Mismatch(why) if why.contains("memory")),
            "{f:?}"
        );
    }
    for (zst, value) in [("()", "()"), ("[u8; 0]", "[]")] {
        let src = src
            .replace("VecDeque<u8>", &format!("VecDeque<{zst}>"))
            .replace("push_front(1)", &format!("push_front({value})"));
        assert!(parse_text("rust_deque_push.rs", &src, &opts).is_err());
    }
}

#[test]
fn deque_push_respects_the_lifetime_of_a_shared_argument() {
    // Thumb code for try_frame at -O2. The final byte is loaded after
    // the first two stores and the head/length update. An overlapping
    // raw source can observe those writes.
    let code = [
        0xb5d0, 0xaf02, 0x6803, 0xf8d0, 0xe00c, 0x459e, 0xbf28, 0xbdd0, 0xe9d0, 0xc201, 0x3a01, 0x189b, 0xbf38, 0x4613,
        0xeb03, 0x0243, 0x880c, 0xf82c, 0x4002, 0xf10e, 0x0401, 0xe9c0, 0x3402, 0xeb0c, 0x0002, 0x7889, 0x7081, 0xbdd0,
    ];
    let image = thumb(&code);
    let check = |src: &str| {
        let program = parse_text("rust_deque_push.rs", src, &push_layouts(RAW, &["Frames"])).unwrap();
        verify(&program, &image, &Default::default()).funcs.remove(0)
    };
    let src = r#"extern crate alloc;
        use alloc::collections::VecDeque;
        pub struct Frames { items: VecDeque<[u8; 3]> }
        #[no_mangle] unsafe fn f(q:&mut Frames,v:&[u8;3]) {
            if q.items.len() < q.items.capacity() {
                q.items.push_front(*v);
            }
        }"#;
    let valid = check(src);
    assert_eq!(valid.status, Status::Proved, "{valid:?}");
    assert!(valid.assumes.iter().any(|a| a.contains("shared byte-array")));
    let raw = src.replace("v:&[", "v:*const [");
    // A helper can borrow the array temporarily. Returning ends its
    // protection before the raw pointer supplies the value for push.
    let expired = raw
        .replace("#[no_mangle]", "fn look(q:&mut Frames,v:&[u8;3]) {} #[no_mangle]")
        .replace("q.items.push_front", "look(q,&*v); q.items.push_front");
    for alias in [raw, expired] {
        let f = check(&alias);
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        assert!(!f.assumes.iter().any(|a| a.contains("shared byte-array")));
    }
}

#[test]
fn deque_push_copies_the_entire_report() {
    let src = r#"extern crate alloc;
        use alloc::collections::VecDeque;
        pub struct Reports { items: VecDeque<[u8; 64]> }
        #[no_mangle] fn f(q:&mut Reports,v:&[u8;64]) {
            if q.items.len() < q.items.capacity() {
                q.items.push_back(*v);
            }
        }"#;
    let program = parse_text("rust_deque_push.rs", src, &push_layouts(RAW, &["Reports"])).unwrap();
    let check = |image: &Image| verify(&program, image, &Default::default()).funcs.remove(0);
    // Thumb output for the capacity check, length update and wrapped
    // slot address. A missing tail call cannot discharge the copy.
    let mut code = vec![
        0xb580, 0x466f, 0xf8d0, 0xc000, 0x68c3, 0x4563, 0xbf28, 0xbd80, 0x1c5a, 0x60c2, 0xe9d0, 0x0201, 0x441a, 0xebb2,
        0x030c, 0xbf38, 0x4613, 0xeb00, 0x1083, 0x2240, 0xe8bd, 0x4080,
    ];
    let mut missing = thumb(&[&code[..], &[0xe000, 0xbf00]].concat());
    missing.externals.insert(0x1030, "__aeabi_memcpy".into());
    let f = check(&missing);
    assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");

    // Inline the copy with ldr/str pairs. Skip just the final word
    // on the second run.
    for word in 0..16 {
        code.extend([0x680b | (word << 6), 0x6003 | (word << 6)]);
    }
    code.push(0x4770);
    let f = check(&thumb(&code));
    assert_eq!(f.status, Status::Proved, "{f:?}");
    code.truncate(code.len() - 3);
    code.push(0x4770);
    let f = check(&thumb(&code));
    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
}

#[test]
fn rustc_deque_extend_wraps_a_short_slice() {
    const SRC: &str = include_str!("corpus/rust_deque_extend.rs");
    let opts = deque_layouts("rust_deque_extend", RAW, &["Queue"]);
    rust_source::check_fixture_configured("rust_deque_extend", 1, &opts, |image| {
        let check = |src: &str, image: &Image| {
            let program = parse_text("rust_deque_extend.rs", src, &opts).unwrap();
            let report = verify(&program, image, &Default::default());
            assert_eq!(report.funcs.len(), 1);
            report.funcs.into_iter().next().unwrap()
        };
        let good = check(SRC, image);
        assert!(good.assumes.iter().any(|a| a.contains("VecDeque extension")));
        // A different maximum, a missing append or dropping all the
        // data after appending must all lose the proof.
        for changed in [
            SRC.replace("> 3", "> 2"),
            SRC.replace("q.items.extend(data.iter().copied());", ""),
            SRC.replace("    true", "    q.items.clear(); true"),
        ] {
            let bad = check(&changed, image);
            assert!(matches!(bad.status, Status::Mismatch(_)), "{bad:?}");
        }

        // On a full deque one byte needs growth. Keep that path open.
        let grow = SRC.replace(" || data.len() > q.items.capacity() - q.items.len()", "");
        let open = check(&grow, image);
        assert!(
            matches!(&open.status, Status::Bounded(m) if m.contains("VecDeque growth")),
            "{open:?}"
        );

        // An outlined helper must be checked through its instructions.
        let Some(helper) = image
            .symbols
            .iter()
            .find(|s| s.name.contains("11spec_extend") && s.name.contains("10SpecExtend"))
        else {
            return;
        };
        let mut wrong = image.clone();
        let segment = wrong
            .segments
            .iter_mut()
            .find(|s| helper.addr >= s.addr && ((helper.addr - s.addr) as usize + 2) <= s.data.len())
            .unwrap();
        let at = (helper.addr - segment.addr) as usize;
        segment.data[at..at + 2].copy_from_slice(&0x4770u16.to_le_bytes()); // bx lr
        let bad = check(SRC, &wrong);
        assert!(matches!(bad.status, Status::Mismatch(_)), "{bad:?}");
    });
}
