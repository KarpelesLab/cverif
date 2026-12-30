#[path = "support/rust_source.rs"]
mod rust_source;

use cverif::c::{Options, parse_text};
use cverif::verify::{Status, verify};

const SOURCE: &str = include_str!("corpus/rust_deque.rs");
// rustc -Zprint-type-sizes for the library and this fixture on thumbv7em-none-eabi.
const RAW: &str = "items.buf.cap@0 items.buf.ptr@4";

fn layouts(buf: &str) -> Options {
    let mut opts = Options::default();
    for ty in ["Queue", "Words"] {
        opts.rust
            .add_layout(&format!(
                "rust_deque::{ty} size=16 align=4 items@0 items.buf@0 {buf} items.head@8 items.len@12"
            ))
            .unwrap();
    }
    opts
}

#[test]
fn rustc_deque_access_and_removal() {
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
