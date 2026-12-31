//! Which method a call with a receiver names, where a trait in scope has a
//! method of the name of one of the type's own. rustc finds the first
//! method that the receiver fits as it is written, then borrowed, then
//! mutably borrowed, and at each of those one of the type before one of a
//! trait. A call is read as the type's own method only where no trait can
//! come before it, and each rule here is held against what rustc compiles.

use cverif::image::Image;
use cverif::verify::{Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGET: &str = "thumbv7em-none-eabi";

/// The tests that compile need the cross target, as the neighbouring Rust
/// suites do. They skip themselves where it is not installed.
fn target_ready() -> bool {
    Command::new("rustc")
        .args(["--target", TARGET, "--print", "target-libdir"])
        .output()
        .is_ok_and(|out| Path::new(String::from_utf8_lossy(&out.stdout).trim()).is_dir())
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/rust_lookup")
        .join(name)
}

/// The text of a file of the corpus, its lines ended as in the repository. A
/// checkout on Windows ends them with CR LF.
fn text_of(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

fn scratch(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rust_lookup-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn compile(src: &Path, obj: &Path) -> Image {
    let result = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            TARGET,
            "-C",
            "opt-level=2",
        ])
        .arg(src)
        .arg("-o")
        .arg(obj)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    Image::from_elf(&std::fs::read(obj).unwrap()).unwrap()
}

fn status<'a>(report: &'a Report, name: &str) -> &'a Status {
    let found: Vec<_> = report.funcs.iter().filter(|f| f.name == name).collect();
    assert_eq!(found.len(), 1, "{name}: {:?} {:?}", report.absent, report.unmatched);
    &found[0].status
}

/// Which of the two methods rustc calls, and what the reading must be.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Callee {
    /// The trait's: the call is not read as the type's own.
    Trait,
    /// The type's own, and nothing can come before it: the call is read.
    Own,
    /// The type's own, where the front end cannot tell: the receiver is a
    /// reference, which it does not know to be `&` or `&mut`, or the
    /// method stands beside a trait's in a way it does not follow.
    Undecided,
}
use Callee::{Own, Trait, Undecided};

/// The calls of the corpus: the function, which method rustc calls there,
/// the text of the function, and the same function with the other method
/// called by its path (or, where no other method can be called, with
/// another result).
const CALLS: &[(&str, Callee, &str, &str)] = &[
    (
        "count_value",
        Trait,
        "pub fn count_value(x: It) -> usize { x.count() }",
        "pub fn count_value(x: It) -> usize { It::count(&x) }",
    ),
    (
        "count_exclusive",
        Trait,
        "pub fn count_exclusive(x: &mut It) -> usize { x.count() }",
        "pub fn count_exclusive(x: &mut It) -> usize { It::count(x) }",
    ),
    (
        "count_shared",
        Undecided,
        "pub fn count_shared(x: &It) -> usize { x.count() }",
        "pub fn count_shared(x: &It) -> usize { It::count(x).wrapping_add(1) }",
    ),
    (
        "last_value",
        Trait,
        "pub fn last_value(x: It) -> u32 { x.last().unwrap_or(5) }",
        "pub fn last_value(x: It) -> u32 { It::last(&x).unwrap_or(5) }",
    ),
    (
        "nth_value",
        Own,
        "pub fn nth_value(x: It) -> u32 { x.nth(1).unwrap_or(5) }",
        "pub fn nth_value(mut x: It) -> u32 { Iterator::nth(&mut x, 1).unwrap_or(5) }",
    ),
    (
        "nth_exclusive",
        Trait,
        "pub fn nth_exclusive(x: &mut It) -> u32 { x.nth(1).unwrap_or(5) }",
        "pub fn nth_exclusive(x: &mut It) -> u32 { It::nth(x, 1).unwrap_or(5) }",
    ),
    (
        "peek_value",
        Own,
        "pub fn peek_value(x: It) -> u32 { x.peek() }",
        "pub fn peek_value(x: It) -> u32 { It::peek(&x).wrapping_add(1) }",
    ),
    (
        "iter_value",
        Trait,
        "pub fn iter_value(x: It) -> u32 { x.into_iter().n }",
        "pub fn iter_value(x: It) -> u32 { It::into_iter(&x).n }",
    ),
    (
        "counted_value",
        Trait,
        "pub fn counted_value(x: Counted) -> usize { x.count() }",
        "pub fn counted_value(x: Counted) -> usize { Counted::count(&x) }",
    ),
    (
        "get_value",
        Trait,
        "pub fn get_value(x: Own) -> u32 { x.get() }",
        "pub fn get_value(x: Own) -> u32 { Own::get(&x) }",
    ),
    (
        "pick_value",
        Trait,
        "pub fn pick_value(x: Any) -> u32 { x.pick() }",
        "pub fn pick_value(x: Any) -> u32 { Any::pick(&x) }",
    ),
    (
        "pick_shared",
        Undecided,
        "pub fn pick_shared(x: &Any) -> u32 { x.pick() }",
        "pub fn pick_shared(x: &Any) -> u32 { Pick::pick(x) }",
    ),
    (
        "pick_exclusive",
        Trait,
        "pub fn pick_exclusive(x: &mut Any) -> u32 { x.pick() }",
        "pub fn pick_exclusive(x: &mut Any) -> u32 { Any::pick(x) }",
    ),
    (
        "max_value",
        Trait,
        "pub fn max_value(x: Rank, y: Rank) -> u32 { x.max(y).0 }",
        "pub fn max_value(x: Rank, y: Rank) -> u32 { Rank::max(&x, y).0 }",
    ),
    (
        "read_value",
        Trait,
        "pub fn read_value(mut x: Cell) -> u32 { x.read() }",
        "pub fn read_value(mut x: Cell) -> u32 { Cell::read(&mut x) }",
    ),
    (
        "take_value",
        Trait,
        "pub fn take_value(mut x: Token) -> u32 { x.take() }",
        "pub fn take_value(mut x: Token) -> u32 { Token::take(&mut x) }",
    ),
    (
        "val_shared",
        Trait,
        "pub fn val_shared(x: &Word) -> u32 { x.val() }",
        "pub fn val_shared(x: &Word) -> u32 { Word::val(*x) }",
    ),
    (
        "val_value",
        Undecided,
        "pub fn val_value(x: Word) -> u32 { x.val() }",
        "pub fn val_value(x: Word) -> u32 { Val::val(&x) }",
    ),
    (
        "plain_count",
        Own,
        "pub fn plain_count(x: Plain) -> u32 { x.count() }",
        "pub fn plain_count(x: Plain) -> u32 { Plain::count(&x).wrapping_add(1) }",
    ),
    (
        "plain_iter",
        Own,
        "pub fn plain_iter(x: Plain) -> u32 { x.into_iter() }",
        "pub fn plain_iter(x: Plain) -> u32 { Plain::into_iter(&x).wrapping_add(1) }",
    ),
    (
        "plain_last",
        Own,
        "pub fn plain_last(mut x: Plain) -> u32 { x.last() }",
        "pub fn plain_last(mut x: Plain) -> u32 { Plain::last(&mut x).wrapping_add(1) }",
    ),
    (
        "into_value",
        Trait,
        "pub fn into_value(x: Raw) -> u32 { x.into() }",
        "pub fn into_value(x: Raw) -> u32 { Raw::into(&x) }",
    ),
    (
        "eq_value",
        Own,
        "pub fn eq_value(x: Same, y: Same) -> bool { x.eq(&y) }",
        "pub fn eq_value(x: Same, y: Same) -> bool { PartialEq::eq(&x, &y) }",
    ),
    (
        "eq_exclusive",
        Trait,
        "pub fn eq_exclusive(x: &mut Same, y: &mut Same) -> bool { x.eq(&y) }",
        "pub fn eq_exclusive(x: &mut Same, y: &mut Same) -> bool { Same::eq(x, y) }",
    ),
    (
        "borrow_imported",
        Trait,
        "pub fn borrow_imported(mut x: Lent) -> u32 { let r: &Lent = x.borrow(); r.0 }",
        "pub fn borrow_imported(mut x: Lent) -> u32 { *Lent::borrow(&mut x) }",
    ),
    (
        "borrow_plain",
        Own,
        "pub fn borrow_plain(mut x: Lent) -> u32 { *x.borrow() }",
        "pub fn borrow_plain(mut x: Lent) -> u32 { (*x.borrow()).wrapping_add(1) }",
    ),
    (
        "zap_globbed",
        Trait,
        "pub fn zap_globbed(x: Zapped) -> u32 { x.zap() }",
        "pub fn zap_globbed(x: Zapped) -> u32 { Zapped::zap(&x) }",
    ),
    (
        "zap_apart",
        Own,
        "pub fn zap_apart(x: Zapped) -> u32 { x.zap() }",
        "pub fn zap_apart(x: Zapped) -> u32 { super::zap::Zap::zap(x) }",
    ),
];

/// The corpus with every call changed for the other method.
fn other_text(text: &str) -> String {
    let mut other = text.to_owned();
    for (name, _, written, changed) in CALLS {
        assert_eq!(other.matches(written).count(), 1, "{name}");
        other = other.replace(written, changed);
    }
    other
}

/// What the front end makes of each call, with no compiler: a call that
/// rustc gives to the trait is not read, and one that can only be the
/// type's own is.
#[test]
fn a_call_is_read_only_where_no_trait_comes_first() {
    let text = text_of(corpus("lookup.rs"));
    let program = cverif::rust::parse_text("lookup.rs", &text).unwrap();
    for (name, callee, ..) in CALLS {
        let f = program.funcs.iter().find(|f| &*f.name == *name).unwrap();
        match callee {
            Trait => assert!(f.unsupported.is_some(), "{name} is read"),
            Own => assert_eq!(f.unsupported, None, "{name}"),
            Undecided => {}
        }
    }
    // The refusal names both methods.
    for (name, what) in [
        (
            "count_value",
            "the method 'count' of the crate borrows its receiver, and `Iterator::count` of the prelude is found \
             before it where the receiver's type implements `Iterator`",
        ),
        ("count_exclusive", "`Iterator::count` of the prelude is found before it"),
        ("last_value", "`Iterator::last` of the prelude is found before it"),
        ("nth_exclusive", "`Iterator::nth` of the prelude is found before it"),
        (
            "iter_value",
            "`IntoIterator::into_iter` of the prelude is found before it",
        ),
        ("counted_value", "`Iterator::count` of the prelude is found before it"),
        (
            "pick_value",
            "the method 'pick' of the crate borrows its receiver, and the method 'pick' of the trait 'Pick' of the \
             crate is found before it",
        ),
        (
            "pick_exclusive",
            "the method 'pick' of the trait 'Pick' of the crate is found before it",
        ),
        ("max_value", "`Ord::max` of the prelude is found before it"),
        ("into_value", "`Into::into` of the prelude is found before it"),
        ("eq_exclusive", "`PartialEq::eq` of the prelude is found before it"),
        (
            "borrow_imported",
            "`Borrow::borrow` of the standard library, which an import brings into scope, is found before it",
        ),
    ] {
        let f = program.funcs.iter().find(|f| &*f.name == name).unwrap();
        let why = f.unsupported.as_deref().unwrap();
        assert!(why.contains(what), "{name}: {why}");
    }
}

/// The same against rustc. The object of the corpus is what rustc makes of
/// each call, and the object of the other text is the other method. A
/// reading is never PROVED against the other object, never a MISMATCH
/// against the corpus's own, and PROVED there where the call is decided.
#[test]
fn the_method_read_is_the_one_rustc_calls() {
    if !target_ready() {
        eprintln!("skipping the method lookup against rustc: install the {TARGET} target");
        return;
    }
    let dir = scratch("calls");
    let text = text_of(corpus("lookup.rs"));
    let written = dir.join("lookup.rs");
    std::fs::write(&written, &text).unwrap();
    let other = dir.join("other.rs");
    std::fs::write(&other, other_text(&text)).unwrap();
    let own = compile(&written, &dir.join("lookup.o"));
    let changed = compile(&other, &dir.join("other.o"));
    let program = cverif::rust::parse_text("lookup.rs", &text).unwrap();
    let (same, differs) = (
        verify(&program, &own, &Default::default()),
        verify(&program, &changed, &Default::default()),
    );
    // The other text names its method by a path, which no lookup stands
    // behind: read against the object of the corpus, it says which of the
    // two methods rustc did not call.
    let spelled = cverif::rust::parse_text("lookup.rs", &other_text(&text)).unwrap();
    let (crossed, direct) = (
        verify(&spelled, &own, &Default::default()),
        verify(&spelled, &changed, &Default::default()),
    );
    for (name, callee, ..) in CALLS {
        let (same, differs) = (status(&same, name), status(&differs, name));
        assert!(
            !matches!(same, Status::Mismatch(_)),
            "{name} against its own object: {same:?}"
        );
        assert_ne!(differs, &Status::Proved, "{name} against the other method");
        assert_ne!(
            status(&crossed, name),
            &Status::Proved,
            "{name}: the two texts are one function"
        );
        match callee {
            Own => {
                assert_eq!(same, &Status::Proved, "{name}");
                assert!(matches!(differs, Status::Mismatch(_)), "{name}: {differs:?}");
            }
            Trait => {
                assert!(matches!(same, Status::Unsupported(_)), "{name}: {same:?}");
                // rustc did not call the type's own method, which the
                // other text names.
                assert!(
                    matches!(status(&crossed, name), Status::Mismatch(_)),
                    "{name}: {:?}",
                    status(&crossed, name)
                );
                assert_eq!(status(&direct, name), &Status::Proved, "{name}");
            }
            Undecided => {}
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// What keeps the function `f` of `lib.rs`, or the method `f` of its type
/// `P`, from being read.
fn refusal(text: &str) -> Option<String> {
    let program = match cverif::rust::parse_text("lib.rs", text) {
        Ok(program) => program,
        // A crate that is not read at all.
        Err(why) => return Some(why),
    };
    let f = (program.funcs.iter())
        .find(|f| matches!(&*f.name, "lib::f" | "lib::P::f"))
        .unwrap_or_else(|| panic!("{:?}", program.funcs.iter().map(|f| &*f.name).collect::<Vec<_>>()));
    f.unsupported.clone()
}

/// Refused, with one of the reasons that ` | ` separates in `what`.
#[track_caller]
fn refused(text: &str, what: &str) {
    let why = refusal(text).unwrap_or_else(|| panic!("read: {text}"));
    assert!(what.split(" | ").any(|what| why.contains(what)), "{why}\n{text}");
}

#[track_caller]
fn read(text: &str) {
    assert_eq!(refusal(text), None, "{text}");
}

const ITERATOR: &str = "#[repr(C)] pub struct It(u32); \
     impl Iterator for It { type Item = u32; fn next(&mut self) -> Option<u32> { None } } ";

/// What a type implements decides, and the number of arguments: a method
/// of the name that takes another number is not the one the call names.
#[test]
fn what_the_type_implements_decides() {
    // Another number of arguments than `Iterator::count` takes.
    read(&format!(
        "{ITERATOR} impl It {{ fn count(&self, k: u32) -> u32 {{ k }} }} pub fn f(x: It) -> u32 {{ x.count(3) }}"
    ));
    // The impl may name the trait by any path.
    for interface in ["core::iter::Iterator", "::core::iter::Iterator", "I"] {
        let text = format!(
            "use core::iter::Iterator as I; #[repr(C)] pub struct It(u32); \
             impl {interface} for It {{ type Item = u32; fn next(&mut self) -> Option<u32> {{ None }} }} \
             impl It {{ fn count(&self) -> u32 {{ 7 }} }} pub fn f(x: It) -> u32 {{ x.count() }}"
        );
        assert!(refusal(&text).is_some(), "{interface}");
    }
    // Prelude re-exports and raw components name the same trait. Do
    // not rely on an unresolved import to reject the conflicting call.
    for path in [
        "core::prelude::v1::Iterator",
        "std::prelude::rust_2015::Iterator",
        "core::prelude::rust_2018::Iterator",
        "core::prelude::rust_2021::Iterator",
        "core::prelude::rust_2024::Iterator",
        "core::iter::r#Iterator",
        "core::r#iter::Iterator",
        "core::prelude::r#v1::r#Iterator",
    ] {
        let declaration = ITERATOR.replace("impl Iterator", &format!("impl {path}"));
        for (name, result, body) in [("count", "usize", "7"), ("last", "Option<u32>", "Some(7)")] {
            refused(
                &format!(
                    "{declaration} impl It {{ fn {name}(&self) -> {result} {{ {body} }} }} \
                     pub fn f(x: It) -> {result} {{ x.{name}() }}"
                ),
                &format!("`Iterator::{name}` of the prelude is found before it"),
            );
        }
        read(&format!(
            "{declaration} impl It {{ fn peek(&self) -> u32 {{ 7 }} }} pub fn f(x: It) -> u32 {{ x.peek() }}"
        ));
    }
    // An impl for another type says nothing of this one.
    read(&format!(
        "{ITERATOR} #[repr(C)] pub struct P(u32); impl P {{ fn count(&self) -> u32 {{ 7 }} }} \
         pub fn f(x: P) -> u32 {{ x.count() }}"
    ));
    // An impl for an alias of the type, or for a type that is not followed,
    // may be one for this type.
    refused(
        "#[repr(C)] pub struct P(u32); type Q = P; trait T { fn get(self) -> u32; } \
         impl T for Q { fn get(self) -> u32 { 1 } } impl P { fn get(&self) -> u32 { 2 } } \
         pub fn f(x: P) -> u32 { x.get() }",
        "potentially competing Rust trait method 'get'",
    );
    // A derive is an impl: `Ord::max` and `Ord::clamp` take the value.
    let ranked = "#[repr(transparent)] #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)] pub struct K(pub u32);";
    refused(
        &format!("{ranked} impl K {{ fn max(&self, o: K) -> K {{ o }} }} pub fn f(a: K, b: K) -> u32 {{ a.max(b).0 }}"),
        "`Ord::max` of the prelude is found before it",
    );
    // Without `Ord`, nothing has a `max` that takes the value.
    read(
        "#[repr(transparent)] #[derive(Clone, Copy, PartialEq)] pub struct K(pub u32); \
         impl K { fn max(&self, o: K) -> K { o } } pub fn f(a: K, b: K) -> u32 { a.max(b).0 }",
    );
    // A method that takes the value is found first, whatever the traits.
    read(&format!(
        "{ranked} impl K {{ fn max(self, o: K) -> K {{ o }} }} pub fn f(a: K, b: K) -> u32 {{ a.max(b).0 }}"
    ));
    // `IntoIterator` is implemented for every iterator, and for nothing else
    // that does not say so.
    refused(
        &format!(
            "{ITERATOR} impl It {{ fn into_iter(&self) -> u32 {{ 7 }} }} pub fn f(x: It) -> u32 {{ x.into_iter() }}"
        ),
        "`IntoIterator::into_iter` of the prelude is found before it",
    );
    read(
        "#[repr(C)] pub struct P(u32); impl P { fn into_iter(&self) -> u32 { 7 } } \
         pub fn f(x: P) -> u32 { x.into_iter() }",
    );
    // A method that borrows mutably stands behind one that borrows.
    let cloned = "#[repr(C)] #[derive(Clone)] pub struct P(u32);";
    refused(
        &format!("{cloned} impl P {{ fn clone(&mut self) -> u32 {{ 7 }} }} pub fn f(mut x: P) -> u32 {{ x.clone() }}"),
        "`Clone::clone` of the prelude is found before it | potentially competing Rust trait method 'clone'",
    );
    read(
        "#[repr(C)] pub struct P(u32); impl P { fn clone(&mut self) -> u32 { 7 } } pub fn f(mut x: P) -> u32 { x.clone() }",
    );
    // `Eq` is of the prelude, with the method its derive calls.
    refused(
        "#[repr(C)] #[derive(PartialEq, Eq)] pub struct P(u32); \
         impl P { fn assert_receiver_is_total_eq(&mut self) -> u32 { 7 } } \
         pub fn f(mut x: P) -> u32 { x.assert_receiver_is_total_eq() }",
        "`Eq::assert_receiver_is_total_eq` of the prelude is found before it",
    );
    // What a number implements is not followed: the name decides.
    refused(
        "trait Tr { fn into(&self) -> u32; } impl Tr for u32 { fn into(&self) -> u32 { 7 } } \
         pub fn f(x: u32) -> u32 { x.into() }",
        "possible trait method 'into'",
    );
    // A name of a number that the crate gives to a type of its own.
    refused(
        "#[repr(C)] pub struct u8(u32); trait T { fn get(self) -> u32; } \
         impl T for u8 { fn get(self) -> u32 { 1 } } impl u8 { fn get(&self) -> u32 { 2 } } \
         pub fn f(x: u8) -> u32 { x.get() }",
        "may shadow a primitive type",
    );
}

/// A trait has to be in scope: by the prelude, by its declaration in the
/// module, or by an import of the module or of the block.
#[test]
fn a_trait_has_to_be_in_scope() {
    let borrowed = "#[repr(C)] pub struct P(u32); impl P { fn borrow(&mut self) -> u32 { 7 } }";
    let call = "pub fn f(mut x: P) -> u32 { x.borrow() }";
    read(&format!("{borrowed} {call}"));
    for import in [
        "use core::borrow::Borrow;",
        "use core::borrow::Borrow as B;",
        "use core::borrow::{Borrow, BorrowMut};",
    ] {
        refused(
            &format!("{import} {borrowed} {call}"),
            "`Borrow::borrow` of the standard library, which an import brings into scope, is found before it",
        );
    }
    // An import without a name, and an item of the library that is not
    // known to be none: either may be a trait with the method.
    refused(
        &format!("use core::borrow::Borrow as _; {borrowed} {call}"),
        "an import without a name (`as _`) may bring a trait into scope that has a method 'borrow'",
    );
    refused(
        &format!("use core::ops::Coroutine; {borrowed} {call}"),
        "the import of 'core::ops::Coroutine' may bring a trait into scope that has a method 'borrow'",
    );
    // The trait through a re-export of the crate, and by a glob.
    refused(
        &format!("mod m {{ pub use core::borrow::Borrow; }} use m::Borrow; {borrowed} {call}"),
        "`Borrow::borrow` of the standard library, which an import brings into scope, is found before it",
    );
    refused(
        &format!("use core::borrow::*; {borrowed} {call}"),
        "unresolved or private Rust glob import 'core::borrow::*'",
    );
    refused(
        &format!("mod m {{ pub use core::borrow::Borrow; }} use m::*; {borrowed} {call}"),
        "`Borrow::borrow` of the standard library, which an import brings into scope, is found before it",
    );
    // A module, a type and a function of the library are no traits.
    read(&format!(
        "use core::{{borrow, cell::Cell, mem::swap}}; {borrowed} {call}"
    ));
    // An item of a crate that is not given may be a trait with an impl
    // for every type, whatever its name looks like. rustc 1.101 calls the
    // method of such a trait of another crate that takes the receiver as
    // it is, and not the type's own that borrows it (measured with a
    // `count`: the object returns what the trait's gives).
    for import in [
        "use other::Take;",
        "use other::k;",
        "use other::deep::Thing as Mine;",
        "extern crate other; use other::Take;",
        "use crate::other::Take;",
    ] {
        refused(
            &format!("{import} {borrowed} {call}"),
            "may bring a trait into scope that has a method 'borrow'",
        );
    }
    // What the crate declares is known: an item of a module of the crate
    // is no trait where every trait of the crate was read.
    read(&format!(
        "mod other {{ pub fn k() {{}} pub struct Take; pub const N: u32 = 1; pub mod deep {{ pub type Thing = u32; }} }} \
         use other::{{k, Take, N, deep, deep::Thing as Mine}}; {borrowed} {call}"
    ));
    // The import of another module is not one of this module.
    read(&format!("mod other {{ use core::borrow::Borrow; }} {borrowed} {call}"));
    // A trait of the crate: in its own module, imported by name, by a glob
    // and in a block, and not in scope at all.
    let zapped = "#[repr(C)] pub struct P(u32); impl P { pub fn zap(&self) -> u32 { 2 } } \
                  pub mod t { pub trait Zap { fn zap(self) -> u32; } impl Zap for super::P { fn zap(self) -> u32 { 1 } } }";
    let found = "the method 'zap' of the trait 't::Zap' of the crate is found before it | \
                 potentially competing Rust trait method 'zap'";
    read(&format!("{zapped} pub fn f(x: P) -> u32 {{ x.zap() }}"));
    // A trait outside this module does not compete just because
    // an unrelated type or trait is imported here.
    for import in ["use core::ffi::CStr;", "use core::ops::Add;"] {
        read(&format!("{import} {zapped} pub fn f(x: P) -> u32 {{ x.zap() }}"));
        refused(
            &format!("{import} use t::Zap; {zapped} pub fn f(x: P) -> u32 {{ x.zap() }}"),
            found,
        );
    }
    refused(
        &format!("use unknown::Candidate; {zapped} pub fn f(x: P) -> u32 {{ x.zap() }}"),
        "potentially competing Rust trait method 'zap'",
    );
    refused(
        &format!("use t::Zap; {zapped} pub fn f(x: P) -> u32 {{ x.zap() }}"),
        found,
    );
    refused(
        &format!("use t::*; {zapped} pub fn f(x: P) -> u32 {{ x.zap() }}"),
        found,
    );
    refused(
        &format!("use t::Zap as Other; {zapped} pub fn f(x: P) -> u32 {{ x.zap() }}"),
        found,
    );
    assert!(refusal(&format!("{zapped} pub fn f(x: P) -> u32 {{ use t::Zap; x.zap() }}")).is_some());
    // A method of the trait that borrows as the type's own does is found
    // at the same step, where the type's comes first.
    read(
        "#[repr(C)] pub struct P(u32); impl P { pub fn zap(&self) -> u32 { 2 } } \
         pub trait Zap { fn zap(&self) -> u32; } impl Zap for P { fn zap(&self) -> u32 { 1 } } \
         pub fn f(x: P) -> u32 { x.zap() }",
    );
}

/// A method of a trait of the crate that comes first is refused by one of
/// two checks: the one of the impls that the front end follows, and the one
/// of the impls as they are written.
const TAKEN: &str = "the method 'take' of the trait 'Take' of the crate is found before it | \
                     potentially competing Rust trait method 'take'";

/// An impl for a reference, and one for every type, are found at the step
/// of that reference.
#[test]
fn an_impl_for_a_reference_is_found_at_its_step() {
    let token = "#[repr(C)] pub struct P(u32); trait Take { fn take(self) -> u32; }";
    // An impl for every type is one for `P`, whatever its bounds: its
    // method takes the `P`, before the one of the type that borrows it.
    refused(
        &format!(
            "{token} impl<X: Copy> Take for X {{ fn take(self) -> u32 {{ 1 }} }} \
             impl P {{ fn take(&self) -> u32 {{ 2 }} }} pub fn f(x: P) -> u32 {{ x.take() }}"
        ),
        "the method 'take' of the trait 'Take' of the crate is found before it",
    );
    // An impl for every `&X`, or for `&P`, is found where a `take(&self)`
    // of the type is, which then comes first; so is one for `&mut X`.
    for target in ["<X> Take for &X", "<X> Take for &mut X", " Take for &P"] {
        read(&format!(
            "{token} impl{target} {{ fn take(self) -> u32 {{ 1 }} }} \
             impl P {{ fn take(&self) -> u32 {{ 2 }} }} pub fn f(x: P) -> u32 {{ x.take() }}"
        ));
    }
    // Before a `take(&mut self)` of the type, the one of `&P` comes first.
    // The one of `&mut P` does not, and is refused with it by the check of
    // the impls that the front end follows.
    for target in [
        "<X> Take for &X",
        " Take for &P",
        "<X> Take for &mut X",
        " Take for &mut P",
    ] {
        refused(
            &format!(
                "{token} impl{target} {{ fn take(self) -> u32 {{ 1 }} }} \
                 impl P {{ fn take(&mut self) -> u32 {{ 2 }} }} pub fn f(mut x: P) -> u32 {{ x.take() }}"
            ),
            TAKEN,
        );
    }
    // A parameter says which reference it is. `Clone` is implemented for
    // `&P`, whose `clone_from` is found before the one of `P` on a `&P`,
    // and not on a `&mut P`. Another reference is not known to be either.
    let cloned = "#[repr(C)] #[derive(Clone)] pub struct P(u32);";
    read(&format!("{cloned} pub fn f(x: &mut P, y: &P) {{ x.clone_from(y) }}"));
    read(&format!(
        "{cloned} pub fn f<'a>(x: &'a mut P, y: &'a P) {{ x.clone_from(y) }}"
    ));
    refused(
        &format!("{cloned} pub fn f(x: &mut P, y: &P) {{ let z = x; z.clone_from(y) }}"),
        "`Clone::clone_from` of the prelude is found before it",
    );
    refused(
        &format!("{cloned} type R = &'static mut P; pub fn f(x: R, y: &P) {{ x.clone_from(y) }}"),
        "`Clone::clone_from` of the prelude is found before it",
    );
    // `PartialEq` is implemented for `&mut P`, whose `eq` is found before
    // the one of `P` on a `&mut P`, and not on a `&P`.
    let equal = "#[repr(C)] #[derive(PartialEq)] pub struct P(u32);";
    read(&format!("{equal} pub fn f(x: &P, y: &P) -> bool {{ x.eq(y) }}"));
    read(&format!(
        "{equal} impl P {{ pub fn f(&self, y: &P) -> bool {{ self.eq(y) }} }}"
    ));
    refused(
        &format!("{equal} impl P {{ pub fn f(&mut self, y: &P) -> bool {{ self.eq(y) }} }}"),
        "`PartialEq::eq` of the prelude is found before it",
    );
    refused(
        &format!("{equal} pub fn f(x: &P, y: &P) -> bool {{ let z = x; z.eq(y) }}"),
        "`PartialEq::eq` of the prelude is found before it",
    );
}
