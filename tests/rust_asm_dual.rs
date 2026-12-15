//! Check both the inline memory effects and naked Thumb instruction identity.
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn paired_transfers_and_naked_jump_table() {
    let source = include_str!("corpus/rust_asm_dual.rs");
    rust_source::check_fixture_with("rust_asm_dual", 4, |image| {
        for (name, from, to, unsupported) in [
            ("read_pair", "#8", "#4", false),
            ("read_pair", "ldrd {0}, {1}", "ldrd {1}, {0}", false),
            ("read_pair", "ldrd {0}, {1}", "ldrd {0}, {0}", true),
            ("read_pair", "readonly", "nomem", true),
            ("store_pair", "strd r1, r2", "strd r2, r1", false),
            (
                "store_pair",
                "in(\"r2\") b, options(nostack)",
                "in(\"r2\") b, options(readonly, nostack)",
                true,
            ),
            ("copy_pair", "strd r2, r3", "strd r3, r2", false),
            ("table", "tbb [pc, r0]", "tbb [pc, r1]", false),
            ("table", "(3f - 2b)", "(4f - 2b)", false),
            ("table", "(4f - 2b)", "(3f - 2b)", false),
        ] {
            let altered = source.replace(from, to);
            let p = cverif::rust::parse_text("dual.rs", &altered).unwrap();
            let report = verify(&p, image, &Default::default());
            let status = &report.funcs.iter().find(|f| f.name == name).unwrap().status;
            let expected = if unsupported {
                matches!(status, Status::Unsupported(_))
            } else {
                matches!(status, Status::Mismatch(_))
            };
            assert!(expected, "{name}: {from} -> {to}: {status:?}");
        }
    });
}
