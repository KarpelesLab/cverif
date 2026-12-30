use cverif::verify::{Status, verify};

#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_unseparated_macro_entries() {
    rust_source::check_fixture_with("rust_macro_adjacent", 2, |image| {
        let changed = include_str!("corpus/rust_macro_adjacent.rs")
            .replace("core::num::NonZeroU16, \"second\"", "")
            .replace("u16, 8", "u16, 7");
        let p = cverif::rust::parse_text("changed.rs", &changed).unwrap();
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 2);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{}: {:?}", f.name, f.status);
        }
    });
}
