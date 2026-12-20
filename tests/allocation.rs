//! A compiler can rely on allocator contracts in a hosted unit. Until
//! those contracts can be verified a comparison that needs one is open.
use cverif::image::Image;
use cverif::verify::{Options, Status, verify};

fn compare(code: &[u16], symbols: &str, source: &str, hosted: bool) -> Status {
    let bytes: Vec<_> = code.iter().flat_map(|x| x.to_le_bytes()).collect();
    let mut image = Image::from_raw(&bytes, 0x8000, symbols).unwrap();
    image.profile = image.profile.declared(Some("cortex-m4"), None).unwrap();
    let mut options = cverif::c::Options::for_image(&image);
    options.hosted = Some(hosted);
    let p = cverif::c::parse_text("alloc.c", source, &options).unwrap();
    let mut opts = Options::default();
    opts.only.push("f".into());
    verify(&p, &image, &opts)
        .funcs
        .into_iter()
        .find(|f| f.name == "f")
        .unwrap()
        .status
}

#[test]
fn a_fresh_allocation_cannot_overwrite_an_input_pointer() {
    // GCC 10, -O3 (#217). r5 keeps n->hash across memcpy. The linked
    // callees are stubs, so even a successful trial is no proof.
    let code = [
        0xb538, 0x4604, 0x2040, 0xf000, 0xf80d, 0x6865, 0x4629, 0x4604, 0xf831, 0x2b02, 0xf000, 0xf808, 0x8828, 0x4420,
        0xe8bd, 0x4038, 0xf000, 0xb801, 0x4770, 0x4770, 0x4770,
    ];
    let nm = "8000 24 T f\n8024 2 T malloc\n8026 2 T consume\n8028 2 T memcpy\n";
    let source = "
        void *malloc(unsigned);
        void *memcpy(void *, const void *, unsigned);
        struct bytes { unsigned short size; unsigned char data[32]; };
        struct node { int type; struct bytes *hash; };
        void consume(unsigned char *);
        void f(const struct node *n) {
            unsigned char *d = malloc(64);
            memcpy(d, n->hash->data, n->hash->size);
            consume(d + n->hash->size);
        }";
    let status = compare(&code, nm, source, true);
    assert!(
        matches!(&status, Status::Inconclusive(m) if m.contains("malloc") && m.contains("PROVED")),
        "{status:?}"
    );
    for changed in [
        source.replace("d + n", "d + 1 + n"),
        source.replace("malloc(64)", "malloc(65)"),
    ] {
        let s = compare(&code, nm, &changed, true);
        assert!(matches!(s, Status::Mismatch(_)), "{s:?}");
    }
    let s = compare(&code, nm, source, false);
    assert!(matches!(s, Status::Mismatch(_) | Status::Inconclusive(_)), "{s:?}");
}

#[test]
fn matching_malloc_calls_need_no_allocation_contract() {
    let code = [0x2040, 0xe7ff, 0x4770];
    let nm = "8000 4 T f\n8004 2 T malloc\n";
    let source = "void *malloc(unsigned); void *f(void) { return malloc(64); }";
    assert_eq!(compare(&code, nm, source, true), Status::Proved);
}

#[test]
fn fresh_storage_preserves_a_load_but_allocation_can_fail() {
    // keep *p in r1 across a store of zero through the result; return
    // seven instead if allocation failed.
    let code = [
        0xb510, 0x4604, 0x2004, 0x2104, 0xf000, 0xf808, 0xb120, 0x6821, 0x2200, 0x6002, 0x4608, 0xbd10, 0x2007, 0xbd10,
        0x4770,
    ];
    for (name, arg) in [("malloc", "4"), ("calloc", "4,4"), ("aligned_alloc", "4,4")] {
        let nm = format!("8000 1c T f\n801c 2 T {name}\n");
        let ty = if name == "malloc" {
            "unsigned"
        } else {
            "unsigned,unsigned"
        };
        let source = format!(
            "void *{name}({ty}); unsigned f(unsigned *p) {{
            unsigned *q = {name}({arg});
            if (!q) return 7;
            *q = 0;
            return *p;
        }}"
        );
        let good = compare(&code, &nm, &source, true);
        assert!(
            matches!(&good, Status::Inconclusive(m) if m.contains(name) && m.contains("PROVED")),
            "{good:?}"
        );
        let changed = compare(&code, &nm, &source.replace("return 7", "return 8"), true);
        assert!(matches!(changed, Status::Mismatch(_)), "{changed:?}");
        let free = compare(&code, &nm, &source, false);
        assert!(matches!(free, Status::Mismatch(_)), "{free:?}");
        let custom = compare(&code, &nm, &source.replace("void *", "unsigned *"), true);
        assert!(matches!(custom, Status::Mismatch(_)), "{custom:?}");
    }
}

#[test]
fn a_full_zero_fill_of_malloc_can_be_folded_into_calloc() {
    // movs r1, #1; b calloc (#218). The linked bx lr has no proof
    // that it allocates and zeroes memory.
    let code = [0x2101, 0xe7ff, 0x4770];
    let nm = "8000 4 T f\n8004 2 T calloc\n";
    let source = "
        void *malloc(unsigned);
        void *memset(void *, int, unsigned);
        void *f(unsigned n) {
            unsigned char *p = malloc(n);
            memset(p, 0, n);
            return p;
        }";
    for good in [
        source.to_owned(),
        source.replace("memset(p", "if (p) memset(p"),
        source.replace("memset(p", "if (!p) return 0; memset(p"),
        source.replace("memset(p", "return memset(p"),
        source.replace("memset(p, 0", "memset(p, 256"),
    ] {
        let s = compare(&code, nm, &good, true);
        assert!(
            matches!(&s, Status::Inconclusive(m) if m.contains("calloc") && m.contains("PROVED")),
            "{good}: {s:?}"
        );
    }
    for bad in [
        "memset(p, 1, n);",
        "memset(p, 0, n-1);",
        "memset(p+1, 0, n);",
        "",
        "p[0] = 1; memset(p, 0, n);",
    ] {
        let s = compare(&code, nm, &source.replace("memset(p, 0, n);", bad), true);
        assert!(matches!(s, Status::Mismatch(_)), "{bad}: {s:?}");
    }
    let different_count = compare(&[0x2102, 0xe7ff, 0x4770], nm, source, true);
    assert!(matches!(different_count, Status::Mismatch(_)), "{different_count:?}");
    // mov r1, r0; movs r0, #1; b calloc
    let reversed = compare(
        &[0x4601, 0x2001, 0xe7ff, 0x4770],
        "8000 6 T f\n8006 2 T calloc\n",
        source,
        true,
    );
    assert!(
        matches!(&reversed, Status::Inconclusive(m) if m.contains("PROVED")),
        "{reversed:?}"
    );
    let other = compare(&code, nm, &source.replace("return p;", "return p + 1;"), true);
    assert!(matches!(other, Status::Mismatch(_)), "{other:?}");
    let free = compare(&code, nm, source, false);
    assert!(matches!(free, Status::Mismatch(_)), "{free:?}");
}
