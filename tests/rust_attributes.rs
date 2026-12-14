#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_inert_attributes_and_literal_link_names() {
    rust_source::check_fixture("rust_attributes", 2);
}

#[test]
fn unsupported_attributes_and_escapes_are_not_ignored() {
    for attr in [
        "other::skip",
        "rustfmt::other",
        "rustfmt::skip::other",
        "expect::other",
        "export_name = \"x\\nwrong\"",
    ] {
        let source = format!("#[{attr}] pub fn f(x:u32)->u32 {{x}}");
        assert!(cverif::rust::parse_text("attr.rs", &source).is_err(), "{attr}");
    }
}
