//! A loop over an array that is a local on one way into it (MicroPython's
//! `mp_obj_is_subclass` at gcc -O2 and clang -Os).
//!
//! `items` points into a tuple on one way into the loop and to the parameter `classinfo` on
//! the other (`items = &classinfo; len = 1;`).  The binary walks the array with a pointer
//! `items + 4 * i - 4` that it increments before each load, `classinfo` kept in a frame
//! cell.  No fact relates `items` itself to the binary, so at the arrival where it holds the
//! local's address the local has to be carried across the loop head as visible to external
//! code, at the place of the frame the binary keeps it: that place is now also found through
//! the pointer that walks the array (`Cand::Lin2` on `items`), not only through a register
//! that holds `items` itself.  Proved; mutants are not: the pointer set to another cell of
//! the frame, the parameter not stored there, two items on the local's way, the walk
//! starting one element late or stepping by two, the comparison with the object
//! dropped, and the search given up after six items.
//!
//! The tests skip themselves when a cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{Options, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

/// `mp_obj_is_subclass` with `mp_obj_is_subclass_fast` inline (original code, cut down).
const SUBCLASS_C: &str = r#"typedef struct ty { const struct ty *type; unsigned short flags; unsigned char pad; unsigned char parent_slot; const void *slots[4]; } ty_t;
typedef struct { const ty_t *type; unsigned len; void *items[]; } tuple_t;
extern const ty_t type_type, type_tuple, type_object;
extern void raise_type_error(void) __attribute__((noreturn));

static int is_subclass_fast(const void *object, const void *classinfo)
{
    for (;;) {
        if (object == classinfo) {
            return 1;
        }
        if (((unsigned)object & 3) != 0 || ((const ty_t *)object)->type != &type_type) {
            return 0;
        }
        const ty_t *self = object;
        if (!self->parent_slot) {
            return 0;
        }
        object = self->slots[self->parent_slot - 1];
    }
}

int f(const void *object, const void *classinfo)
{
    unsigned len;
    void *const *items;
    if (((unsigned)classinfo & 3) == 0 && ((const ty_t *)classinfo)->type == &type_type) {
        len = 1;
        items = (void *const *)&classinfo;
    } else if (((unsigned)classinfo & 3) == 0 && ((const ty_t *)classinfo)->type == &type_tuple) {
        len = ((const tuple_t *)classinfo)->len;
        items = ((const tuple_t *)classinfo)->items;
    } else {
        raise_type_error();
    }
    for (unsigned i = 0; i < len; i++) {
        if (items[i] == &type_object || is_subclass_fast(object, items[i])) {
            return 1;
        }
    }
    return 0;
}
"#;

/// `SUBCLASS_C` as gcc 16 -O2 makes it for a Cortex-M4: `classinfo` stored at `sp + 4`,
/// `r1` pointing there (`.L11`) or at the tuple's items, `r0` walking them from one element
/// before (`ldr r1, [r0, #4]!`).
const SUBCLASS_S: &str = "\t.cpu cortex-m4
\t.text
\t.align\t1
\t.global\tf
\t.syntax unified
\t.thumb
\t.thumb_func
\t.type\tf, %function
f:
\tpush\t{r4, r5, r6, lr}
\tsub\tsp, sp, #8
\tands\tlr, r1, #3
\tstr\tr1, [sp, #4]
\tbeq\t.L18
.L2:
\tbl\traise_type_error
.L18:
\tldr\tr3, [r1]
\tldr\tip, .L20
\tcmp\tr3, ip
\tmov\tr4, r0
\tbeq\t.L11
\tldr\tr2, .L20+4
\tcmp\tr3, r2
\tbne\t.L2
\tldr\tr5, [r1, #4]
\tadds\tr1, r1, #8
\tcbz\tr5, .L10
.L3:
\tldr\tr6, .L20+8
\tsubs\tr0, r1, #4
.L9:
\tldr\tr1, [r0, #4]!
\tcmp\tr1, r6
\tbeq\t.L6
\tcmp\tr1, r4
\tbeq\t.L6
\tmov\tr3, r4
\tb\t.L8
.L19:
\tldr\tr2, [r3]
\tcmp\tr2, ip
\tbne\t.L7
\tldrb\tr2, [r3, #7]
\tcbz\tr2, .L7
\tadds\tr2, r2, #1
\tldr\tr3, [r3, r2, lsl #2]
\tcmp\tr1, r3
\tbeq\t.L6
.L8:
\tlsls\tr2, r3, #30
\tbeq\t.L19
.L7:
\tadd\tlr, lr, #1
\tcmp\tlr, r5
\tbne\t.L9
.L10:
\tmovs\tr0, #0
\tadd\tsp, sp, #8
\tpop\t{r4, r5, r6, pc}
.L6:
\tmovs\tr0, #1
\tadd\tsp, sp, #8
\tpop\t{r4, r5, r6, pc}
.L11:
\tadd\tr1, sp, #4
\tmovs\tr5, #1
\tb\t.L3
\t.align\t2
.L20:
\t.word\ttype_type
\t.word\ttype_tuple
\t.word\ttype_object
\t.size\tf, .-f
";

/// Changes to `SUBCLASS_S` that make it differ from the source.
const SUBCLASS_MUTANTS: &[(&str, &str, &str)] = &[
    (
        "the pointer set to another cell of the frame",
        "\tadd\tr1, sp, #4\n",
        "\tadd\tr1, sp, #0\n",
    ),
    (
        "the object stored where the class is wanted",
        "\tstr\tr1, [sp, #4]\n",
        "\tstr\tr0, [sp, #4]\n",
    ),
    ("two items on the local's way", "\tmovs\tr5, #1\n", "\tmovs\tr5, #2\n"),
    (
        "the walk starting one element late",
        "\tsubs\tr0, r1, #4\n",
        "\tsubs\tr0, r1, #0\n",
    ),
    (
        "the walk stepping by two elements",
        "\tldr\tr1, [r0, #4]!\n",
        "\tldr\tr1, [r0, #8]!\n",
    ),
    (
        "the comparison with the object dropped",
        "\tcmp\tr1, r4\n\tbeq\t.L6\n",
        "\tcmp\tr1, r4\n\tnop\n",
    ),
    (
        "the search given up after six items",
        "\tldr\tr1, [r0, #4]!\n",
        "\tcmp\tlr, #6\n\tbeq\t.L10\n\tldr\tr1, [r0, #4]!\n",
    ),
];

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("loops27");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Assemble `asm` with its source `c`; `None` when the toolchain is missing.
fn build(tag: &str, c: &str, asm: &str) -> Option<(PathBuf, PathBuf)> {
    let tag = format!("{tag}-{}", std::process::id());
    let src = dir().join(format!("{tag}.c"));
    let s = dir().join(format!("{tag}.s"));
    let obj = s.with_extension("o");
    std::fs::write(&src, c).unwrap();
    std::fs::write(&s, asm).unwrap();
    toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m4", "-mthumb", "-c", "-o"])
            .arg(&obj)
            .arg(&s),
        "arm-none-eabi-gcc",
    )?;
    Some((src, obj))
}

/// The verdict on `f` of `obj` against `src`.
fn check(obj: &Path, src: &Path) -> Status {
    let image = cverif::inputs::load(&minilib::read(obj), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &copts).expect("parse C");
    let mut opts = Options::default();
    // A work budget, not a time limit: the outcome must not depend on the machine.
    opts.work_limit = 30_000;
    opts.jobs = 1;
    opts.only = vec!["f".to_string()];
    let mut r = verify(&prog, &image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    let f = r.funcs.iter().find(|f| f.name == "f").expect("f verified");
    f.status.clone()
}

#[test]
fn a_loop_over_a_local_or_a_tuple_is_proved() {
    let Some((src, obj)) = build("subclass", SUBCLASS_C, SUBCLASS_S) else {
        return;
    };
    let s = check(&obj, &src);
    assert!(matches!(s, Status::Proved), "{} {}", s.label(), s.detail());
}

#[test]
fn subclass_mutants_are_not_proved() {
    let mut bad = Vec::new();
    for (k, &(what, from, to)) in SUBCLASS_MUTANTS.iter().enumerate() {
        assert_eq!(SUBCLASS_S.matches(from).count(), 1, "{what}: not once in the code");
        let Some((src, obj)) = build(&format!("subclass-m{k}"), SUBCLASS_C, &SUBCLASS_S.replacen(from, to, 1)) else {
            return;
        };
        let s = check(&obj, &src);
        if matches!(s, Status::Proved) {
            bad.push(format!("{what}: {} {}", s.label(), s.detail()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
