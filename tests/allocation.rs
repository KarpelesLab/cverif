//! A compiler can rely on allocator contracts in a hosted unit. Until
//! those contracts can be verified a comparison that needs one is open.
use cverif::image::Image;
use cverif::verify::{Options, Status, verify};

fn compare(code: &[u16], symbols: &str, source: &str, hosted: bool) -> Status {
    compare_built(code, symbols, source, Some(hosted), None, false)
}

/// Likewise, for a program that says whether it is hosted or does not (`hosted`), built
/// with the options `flags` where given.  `unaligned`: the code may access memory at any
/// address, as GCC's objects for the Cortex-M4 say of theirs.
fn compare_built(
    code: &[u16],
    symbols: &str,
    source: &str,
    hosted: Option<bool>,
    flags: Option<&str>,
    unaligned: bool,
) -> Status {
    let bytes: Vec<_> = code.iter().flat_map(|x| x.to_le_bytes()).collect();
    let mut image = Image::from_raw(&bytes, 0x8000, symbols).unwrap();
    image.profile = image.profile.declared(Some("cortex-m4"), None).unwrap();
    image.profile.unaligned = unaligned;
    let mut options = cverif::c::Options::for_image(&image);
    options.hosted = hosted;
    options.command_line = flags.map(|f| f.split_whitespace().map(String::from).collect());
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

/// GCC makes `calloc` of a `malloc` and the `memset` of the new block also where a call
/// that reports the failure stands between the two and returns: on that path the source
/// fills 8 bytes at a null pointer, which is undefined (no argument of the library's
/// `memset` is one, C11 7.1.4p1 and 7.24.1p2), and the binary stores nothing.  The fill was
/// modelled as a store at address 0 and reported as one the binary does not make.
///
/// arm-none-eabi-gcc 16.2.1 `-mcpu=cortex-m4 -mthumb -O2`, of `f` below and of the one
/// that returns after `fail()` alike:
///
/// ```text
///     push {lr}; movs r1, #1; sub sp, #12; movs r0, #8; bl calloc; cbz r0, 1f
/// 0:  add sp, #12; pop {pc}
/// 1:  str r0, [sp, #4]; bl fail; ldr r0, [sp, #4]; b 0b
/// ```
///
/// The comparison still rests on what the library promises of the new block (#217): it is
/// open, not proved.  In a freestanding program `malloc` and `memset` are functions like
/// others and the code is a difference.  The mutant is code that does store on that path
/// (`strd r0, r0, [r0]` after `fail()`, GCC's for two stores written there, built
/// `-ffreestanding -fno-delete-null-pointer-checks`): a difference from the source that
/// returns after `fail()`, whose path there is defined and stores nothing; none from the
/// one that goes on to the `memset`, which leaves the path undefined.
#[test]
fn a_fill_of_a_block_that_is_null_asks_nothing_of_the_binary() {
    let code = [
        0xb500, 0x2101, 0xb083, 0x2008, 0xf000, 0xf809, 0xb108, 0xb003, 0xbd00, 0x9001, 0xf000, 0xf804, 0x9801, 0xe7f8,
        0x4770, 0x4770, 0x4770,
    ];
    let nm = "8000 1c T f\n801c 2 T malloc\n801e 2 T calloc\n8020 2 T fail\n";
    let stores = [
        0xb500, 0x2101, 0xb083, 0x2008, 0xf000, 0xf80d, 0xb108, 0xb003, 0xbd00, 0x9001, 0xf000, 0xf808, 0x9801, 0xe9c0,
        0x0000, 0xb003, 0xbd00, 0xbf00, 0x4770, 0x4770, 0x4770,
    ];
    let stores_nm = "8000 22 T f\n8024 2 T malloc\n8026 2 T calloc\n8028 2 T fail\n";
    let goes_on = "
        void *malloc(unsigned);
        void *memset(void *, int, unsigned);
        void fail(void);
        void *f(void) {
            void *d = malloc(8);
            if (!d) {
                fail();
            }
            memset(d, 0, 8);
            return d;
        }";
    let returns = goes_on.replace("fail();", "fail(); return 0;");
    assert_ne!(returns, goes_on);
    let open = |s: &Status| matches!(s, Status::Inconclusive(m) if m.contains("calloc") && m.contains("PROVED"));
    for source in [goes_on, &returns] {
        let s = compare(&code, nm, source, true);
        assert!(open(&s), "{source}: {s:?}");
        let s = compare(&code, nm, source, false);
        assert!(matches!(s, Status::Mismatch(_)), "freestanding, {source}: {s:?}");
        // (Another size, another fill: differences on the path where the block is not null.)
        for changed in [
            source.replace("malloc(8)", "malloc(12)"),
            source.replace("memset(d, 0, 8)", "memset(d, 1, 8)"),
        ] {
            let s = compare(&code, nm, &changed, true);
            assert!(matches!(s, Status::Mismatch(_)), "{changed}: {s:?}");
        }
    }
    let s = compare(&stores, stores_nm, &returns, true);
    assert!(
        matches!(s, Status::Mismatch(_)),
        "a store on the path that returns: {s:?}"
    );
    let s = compare(&stores, stores_nm, goes_on, true);
    assert!(open(&s), "a store on the undefined path: {s:?}");
    // What comes before the fill is still asked for: `fail` may not return, and code that
    // does not call it where the block is null (two `nop` for the `bl`) differs.
    let mut silent = code;
    (silent[10], silent[11]) = (0xbf00, 0xbf00);
    for source in [goes_on, &returns] {
        let s = compare(&silent, nm, source, true);
        assert!(matches!(s, Status::Mismatch(_)), "no call of fail, {source}: {s:?}");
    }
    // Not the built-in's call (`-fno-builtin-memset`): an ordinary call of the program's
    // function, for which a null pointer is an argument like another.
    let s = compare_built(&code, nm, goes_on, Some(true), Some("-O2 -fno-builtin-memset"), false);
    assert!(matches!(s, Status::Mismatch(_)), "-fno-builtin-memset: {s:?}");
}

/// The same of the test a compiler drops: after `memset(d, 0, 4)` or `memcpy(d, s, 4)` of
/// the library, no pointer of the call is null, and GCC (16.2.1, `-O2`) returns 0 from a
/// function that tests one afterwards (`movs r3, #0; str r3, [r0]; mov r0, r3; bx lr`).
/// That was a difference for the null pointer.  It is one where the call is not the
/// built-in's: in a freestanding program, under `-fno-builtin-memset` (which is read as
/// turning off all three), and for a count of zero, which later editions of the standard
/// define.  Where nothing says which the program is, it is proved one way only.  A call
/// written `__builtin_memset` is the built-in's in every build.
#[test]
fn a_null_test_after_a_fill_or_a_copy_is_the_built_ins_to_drop() {
    let set = (
        [0x2300u16, 0x6003, 0x4618, 0x4770],
        "void *memset(void *, int, unsigned);
         int f(char *d) { memset(d, 0, 4); if (!d) return 1; return 0; }"
            .to_string(),
    );
    let copy = |tested: &str| {
        (
            [0x680bu16, 0x6003, 0x2000, 0x4770],
            format!(
                "void *memcpy(void *, const void *, unsigned);
                 int f(char *d, const char *s) {{ memcpy(d, s, 4); if (!{tested}) return 1; return 0; }}"
            ),
        )
    };
    let nm = "8000 8 T f\n";
    const BUILT: &str = "-O2";
    let compare_built = |code: &[u16], nm: &str, source: &str, hosted: Option<bool>, flags: Option<&str>| {
        compare_built(code, nm, source, hosted, flags, true)
    };
    for (code, source) in [set.clone(), copy("d"), copy("s")] {
        let s = compare_built(&code, nm, &source, Some(true), Some(BUILT));
        assert_eq!(s, Status::Proved, "{source}");
        let s = compare_built(&code, nm, &source, Some(false), Some(BUILT));
        assert!(matches!(s, Status::Mismatch(_)), "freestanding, {source}: {s:?}");
        let s = compare_built(&code, nm, &source, Some(true), Some("-O2 -fno-builtin-memset"));
        assert!(matches!(s, Status::Mismatch(_)), "-fno-builtin-memset, {source}: {s:?}");
        let s = compare_built(&code, nm, &source, None, None);
        assert!(
            matches!(&s, Status::Inconclusive(m) if m.starts_with("not_sure")),
            "nothing said, {source}: {s:?}"
        );
        // (A binary that returns 1: a difference where no pointer is null.)
        let mut wrong = code;
        wrong[2] = 0x2001;
        let s = compare_built(&wrong, nm, &source, Some(true), Some(BUILT));
        assert!(matches!(s, Status::Mismatch(_)), "returns 1, {source}: {s:?}");
    }
    let (code, source) = set;
    // movs r0, #0; bx lr
    let nothing = [0x2000, 0x4770];
    let zero = source.replace("memset(d, 0, 4)", "memset(d, 0, 0)");
    let s = compare_built(&nothing, "8000 4 T f\n", &zero, Some(true), Some(BUILT));
    assert!(matches!(s, Status::Mismatch(_)), "a count of zero: {s:?}");
    let spelled = source.replace("memset(d, 0, 4)", "__builtin_memset(d, 0, 4)");
    assert_ne!(spelled, source);
    for hosted in [true, false] {
        let s = compare_built(&code, nm, &spelled, Some(hosted), Some(BUILT));
        assert_eq!(s, Status::Proved, "__builtin_memset, hosted {hosted}");
    }
}

// GCC 16.2.1 -mcpu=cortex-m4 -mthumb -O2 (#293). The static pointer q
// lives at 0x20000000. Its value stays in r4 across the call to free,
// but the loop loads the count through r4 again after every call.
// The linked free is only a stub, so its contract remains unverified.
const CLEAR: &[u16] = &[
    0x4b08, 0xb510, 0x681c, 0xb93c, 0xe009, 0x6820, 0x6802, 0x3b01, 0xe9c4, 0x2300, 0xf000, 0xf808, 0x6863, 0x2b00,
    0xd1f5, 0x2001, 0xbd10, 0xbf00, 0x0000, 0x2000, 0x4770,
];
const CLEAR_NM: &str = "8000 28 T f\n8028 2 T free\n20000000 4 b q\n";
const QUEUE: &str = "
    void free(void *);
    struct node { struct node *next; };
    struct queue { struct node *front; int count; };
    static struct queue *q;
    void init(struct queue *x) { q = x; }
    int f(void) {
        while (q && q->count) {
            struct node *n = q->front;
            q->front = n->next;
            q->count--;
            free(n);
        }
        return 1;
    }";

#[test]
fn retaining_a_private_queue_pointer_across_free_needs_the_library_contract() {
    let check = |hosted, flags| compare_built(CLEAR, CLEAR_NM, QUEUE, hosted, flags, true);
    let promise = "unverified C library allocation contracts for free (PROVED under those contracts)";
    for flags in [None, Some("-O2 -fno-builtin-malloc")] {
        let status = check(Some(true), flags);
        assert!(
            matches!(&status, Status::Inconclusive(m) if m.contains(promise)),
            "{flags:?}: {status:?}"
        );
    }
    let status = check(None, None);
    assert!(
        matches!(&status, Status::Inconclusive(m)
            if m.starts_with("not_sure: ") && m.contains(promise) && m.contains("-ffreestanding") && m.contains("MISMATCH")),
        "{status:?}"
    );
    for (hosted, flags) in [
        (false, None),
        (true, Some("-fno-builtin")),
        (true, Some("-fno-builtin-free")),
    ] {
        let status = check(Some(hosted), flags);
        assert!(matches!(status, Status::Mismatch(_)), "{hosted} {flags:?}: {status:?}");
    }
}

#[test]
fn free_does_not_hide_queue_changes_or_calls_to_other_functions() {
    // With external linkage GCC reloads q after free. With either
    // linkage this code agrees without any library contract.
    let reload = [
        0xb510, 0x4c09, 0x6823, 0xb943, 0xe00b, 0x6818, 0x6802, 0xe9c3, 0x2100, 0xf000, 0xf80b, 0x6823, 0xb11b, 0x685a,
        0x1e51, 0x2a00, 0xd1f3, 0x2001, 0xbd10, 0xbf00, 0x0000, 0x2000, 0x4770,
    ];
    let nm = "8000 2c T f\n802c 2 T free\n20000000 4 B q\n";
    let external = QUEUE.replace("static ", "");
    assert_eq!(
        compare_built(&reload, nm, &external, Some(true), None, true),
        Status::Proved
    );
    let private = nm.replace(" B q", " b q");
    assert_eq!(
        compare_built(&reload, &private, QUEUE, Some(true), None, true),
        Status::Proved
    );

    // Only the private slot can be kept. An ordinary external function
    // can call init, and a user-defined free has its own effects.
    for (src, nm) in [
        (external, CLEAR_NM.replace(" b q", " B q")),
        (QUEUE.replace("*q;", "*volatile q;"), CLEAR_NM.into()),
        (QUEUE.replace("void free(", "int free("), CLEAR_NM.into()),
        (QUEUE.replace("free(void *)", "free()"), CLEAR_NM.into()),
        (QUEUE.replace("free(void *)", "free(char *)"), CLEAR_NM.into()),
        (
            format!("{QUEUE} struct queue **slot(void) {{ return &q; }}"),
            CLEAR_NM.into(),
        ),
        (QUEUE.replace("free", "release"), CLEAR_NM.replace("free", "release")),
        (format!("{QUEUE} void free(void *p) {{ q = 0; }}"), CLEAR_NM.into()),
        (QUEUE.replace("q->count--", "q->count -= 2"), CLEAR_NM.into()),
        (QUEUE.replace("free(n)", "free(q->front)"), CLEAR_NM.into()),
    ] {
        let status = compare_built(CLEAR, &nm, &src, Some(true), None, true);
        assert!(matches!(status, Status::Mismatch(_)), "{src}: {status:?}");
    }
}

#[test]
fn free_can_change_what_the_private_pointer_points_to() {
    // r4 saves *slot before the call. Keeping slot itself across free
    // must still leave the value read through it after the call unknown.
    let code = [
        0xb510, 0x4c03, 0x6824, 0x6824, 0xf000, 0xf804, 0x4620, 0xbd10, 0x0000, 0x2000, 0x4770,
    ];
    let symbols = "8000 14 T f\n8014 2 T free\n20000000 4 b slot\n";
    let check = |body| {
        let src = format!(
            "void free(void *);
            static unsigned *slot;
            void set(unsigned *x) {{ slot = x; }}
            unsigned f(void *n) {{ {body} }}"
        );
        compare_built(&code, symbols, &src, Some(true), None, true)
    };
    assert_eq!(check("unsigned t = *slot; free(n); return t;"), Status::Proved);
    for body in ["free(n); return *slot;", "unsigned *t = slot; free(n); return *t;"] {
        let status = check(body);
        assert!(matches!(status, Status::Mismatch(_)), "{body}: {status:?}");
    }
}

/// GCC initializes only the last 16 bytes. The first two words are
/// overwritten by the next two malloc results, or the block is freed
/// before the second word is assigned (#296).
#[test]
fn private_heap_stores_across_malloc_are_checked_when_observable() {
    let code = [
        0xb570, 0x2018, 0xf000, 0xf823, 0x4604, 0xb170, // d = malloc(24)
        0x2210, 0x2100, 0x3008, 0xf000, 0xf81f, // memset(d + 8, 0, 16)
        0x2004, 0xf000, 0xf819, 0x4605, 0x6020, 0xb928, // d->cmds = malloc(4)
        0x4620, 0xf000, 0xf815, 0x462c, 0x4620, 0xbd70, // free(d); return 0
        0x2004, 0xf000, 0xf80d, 0x4606, 0x6060, 0x2800, 0xd1f6, // d->iface = malloc(4)
        0x4628, 0xf000, 0xf808, 0x4620, 0xf000, 0xf805, 0x4634, 0xe7ee, // free both
        0xe7fe, 0x2000, 0x4770, 0x4770, // _start, malloc, free
        0x4402, 0x4603, 0x4293, 0xd100, 0x4770, 0xf803, 0x1b01, 0xe7f9, // memset
    ];
    let nm = "8000 4c T f\n804c 2 T _start\n804e 4 T malloc\n8052 2 T free\n8054 10 T memset\n";
    let src = "
        void *malloc(unsigned);
        void *memset(void *, int, unsigned);
        void free(void *);
        struct dev {int *cmds, *iface; int a, b, c, d;};
        struct dev *f(void) {
            struct dev *d = malloc(sizeof *d);
            if (!d) return 0;
            memset(d, 0, sizeof *d);
            d->cmds = malloc(4);
            if (!d->cmds) { free(d); return 0; }
            d->iface = malloc(4);
            if (!d->iface) { free(d->cmds); free(d); return 0; }
            return d;
        }";
    let check = |code: &[u16], src: &str, flags| compare_built(code, nm, src, Some(true), Some(flags), true);
    let status = check(&code, src, "-Os");
    assert!(
        matches!(&status, Status::Inconclusive(m)
        if m.contains("free") && m.contains("malloc") && m.contains("PROVED under those contracts")),
        "{status:?}"
    );

    for flags in ["-Os -fno-builtin-free", "-Os -fno-builtin-malloc"] {
        let s = check(&code, src, flags);
        assert!(matches!(s, Status::Mismatch(_)), "{flags}: {s:?}");
    }
    for changed in [
        src.replace("memset(d, 0", "memset(d, 1"),
        src.replace("d->cmds =", "d->a = 7; d->cmds ="),
        src.replace("d->iface = malloc(4)", "d->iface = malloc(8)"),
        src.replace("free(d);", ""),
    ] {
        let s = check(&code, &changed, "-Os");
        assert!(matches!(s, Status::Mismatch(_)), "{changed}: {s:?}");
    }
    // Lose the store of a successful result. The two snapshots may
    // differ at the allocator but must be compared again at return.
    let mut missing = code;
    missing[26] = 0x2600; // movs r6, #0
    missing[27] = 0x6066; // str r6, [r4, #4]
    let s = check(&missing, src, "-Os");
    assert!(
        matches!(&s, Status::Mismatch(m) if m.contains("memory at return")),
        "{s:?}"
    );
}

#[test]
fn publishing_an_allocation_before_malloc_exposes_its_contents() {
    let code = [
        0xb510, 0x2008, 0xf000, 0xf80e, 0x4604, 0xb138, // p = malloc(8)
        0x2303, 0x6043, 0x4b03, 0x6018, // p->tag = 3; published = p
        0x2004, 0xf000, 0xf805, 0x6020, // p->child = malloc(4)
        0x4620, 0xbd10, 0x903c, 0x0000, 0x2000, 0x4770,
    ];
    let nm = "8000 24 T f\n8024 4 T malloc\n903c 4 B published\n";
    let src = "
        void *malloc(unsigned);
        struct block { void *child; unsigned tag; };
        struct block *published;
        struct block *f(void) {
            struct block *p = malloc(8);
            if (p) {
                p->child = 0;
                p->tag = 3;
                published = p;
                p->child = malloc(4);
            }
            return p;
        }";
    let check = |code: &[u16], src: &str| compare_built(code, nm, src, Some(true), Some("-Os"), true);
    let status = check(&code, src);
    assert!(
        matches!(&status, Status::Mismatch(m) if m.contains("memory at call #2")),
        "{status:?}"
    );
    let mut private = code;
    private[8..10].fill(0xbf00);
    let local = src.replace("published = p;", "");
    let status = check(&private, &local);
    assert!(
        matches!(&status, Status::Inconclusive(m) if m.contains("PROVED under those contracts")),
        "{status:?}"
    );
    // Both sides must still have their own values when p is returned.
    let status = check(&private, &local.replace("tag = 3", "tag = 4"));
    assert!(
        matches!(&status, Status::Mismatch(m) if m.contains("memory at return")),
        "{status:?}"
    );
    // Only the binary publishes the pointer.
    let status = check(&code, &local);
    assert!(
        matches!(&status, Status::Mismatch(m) if m.contains("memory at call #2")),
        "{status:?}"
    );
}
