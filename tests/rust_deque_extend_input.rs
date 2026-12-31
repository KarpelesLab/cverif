use cverif::c::{Options, parse_text};
use cverif::image::Image;
use cverif::verify::{FuncReport, Status, verify};

fn check(params: &str, setup: &str) -> FuncReport {
    guarded(params, setup, "data.len() == 1")
}

fn guarded(params: &str, setup: &str, condition: &str) -> FuncReport {
    let src = format!(
        r#"extern crate alloc;
        use alloc::collections::VecDeque;
        pub struct Bytes {{ items: VecDeque<u8> }}
        #[no_mangle] unsafe fn f(q: &mut Bytes, {params}) {{
            {setup}
            if ({condition}) && q.items.len() == 0 && q.items.capacity() != 0 {{
                q.items.extend(data.iter().copied());
            }}
        }}"#
    );
    let mut opts = Options::default();
    opts.rust
        .add_layout("input::Bytes size=16 align=4 items@0 items.buf@0 items.buf.cap@0 items.buf.ptr@4 items.head@8 items.len@12")
        .unwrap();
    let program = parse_text("input.rs", &src, &opts).unwrap();
    // After the guards, write the new length before loading the input
    // byte and storing it at buf[head]. An overlapping input could see
    // the length update.
    let code = [
        0x2a01, 0xd10a, 0x68c3, 0x2b00, 0xd107, 0x6803, 0x2b00, 0xd004, 0x6843, 0x60c2, 0x6882, 0x7809, 0x5499, 0x4770,
    ];
    let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    let image = Image::from_raw(&bytes, 0x1000, "00001000 T f\n").unwrap();
    verify(&program, &image, &Default::default()).funcs.remove(0)
}

#[test]
fn shared_input_survives_the_length_update() {
    for params in ["data: &[u8]", "mut data: &[u8]"] {
        let f = check(params, "");
        assert_eq!(f.status, Status::Proved, "{f:?}");
        assert!(f.assumes.iter().any(|a| a.contains("source slice")), "{f:?}");
    }
}

fn refused(params: &str, setup: &str) {
    let f = check(params, setup);
    assert!(
        matches!(&f.status, Status::Unsupported(why) if why.contains("shared byte slice parameter")),
        "{f:?}"
    );
    assert!(!f.assumes.iter().any(|a| a.contains("source slice")), "{f:?}");
}

#[test]
fn reassignment_does_not_transfer_the_input_borrow() {
    // Keep one component of the original slice at a time.
    refused(
        "mut data: &[u8], p: *const u8",
        "data = unsafe { core::slice::from_raw_parts(p, data.len()) };",
    );
    refused(
        "mut data: &[u8]",
        "if data.len() == 0 { return; } data = unsafe { core::slice::from_raw_parts(data.as_ptr(), 1) };",
    );
}

#[test]
fn raw_local_has_no_input_borrow() {
    refused(
        "p: *const u8, n: usize",
        "let data = unsafe { core::slice::from_raw_parts(p, n) };",
    );
}

#[test]
fn mutable_input_is_not_a_shared_borrow() {
    refused("data: &mut [u8]", "");
}

#[test]
fn unchecked_lengths_do_not_hide_short_differences() {
    // The machine code appends exactly one byte for a one-byte input.
    // Leave the large inputs open, but still catch a missing second byte.
    for (short, mismatch) in [(1, false), (2, true)] {
        let condition = format!(
            "((data.len() > 0 && data.len() <= {short}) || data.len() > 1024) && data.len() <= q.items.capacity()"
        );
        let f = guarded("data: &[u8]", "", &condition);
        if mismatch {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        } else {
            assert!(
                matches!(&f.status, Status::Bounded(m) if m.contains("VecDeque extension")),
                "{f:?}"
            );
        }
    }
}
