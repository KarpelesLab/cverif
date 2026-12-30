use cverif::verify::{Status, verify};

#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_doc_comments_in_macro_arguments() {
    rust_source::check_fixture_with("rust_macro_docs", 3, |image| {
        let changed = include_str!("corpus/rust_macro_docs.rs")
            .replace("COUNT 2", "COUNT 3")
            .replace("/// selected", "/// other")
            .replace("/// raw", "/// more raw");
        let p = cverif::rust::parse_text("changed.rs", &changed).unwrap();
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 3);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{}: {:?}", f.name, f.status);
        }
    });
}
