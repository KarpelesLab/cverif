//! Which method a call with a receiver names, where a trait in scope has
//! one of the same name.
//!
//! rustc looks a method up by its name alone. It takes the type of the
//! receiver as it is written, then that type borrowed, then mutably
//! borrowed, and after those the same three for what the receiver points
//! to. At each of them it takes a method of the type itself before one of
//! a trait in scope, and the first method it finds is the one the call
//! names: with other arguments than that method takes, the call does not
//! compile. So a method of the crate that borrows its receiver stands
//! behind a method of a trait that takes the receiver as it is, and for
//! an iterator `it` with a `count(&self)` of its own, `it.count()` is
//! `Iterator::count`.
//!
//! A call is read as the method of the crate only where no trait in scope
//! can have a method of that name at an earlier step. What is known of
//! each trait, and how:
//!
//! - a trait of the crate, by its declaration (the methods, and how each
//!   takes its receiver) and by every `impl` of the crate, which are all
//!   read or the crate is not. An impl for a type parameter (`impl<X> Tr
//!   for X`) holds for every type, whatever its bounds, and one whose
//!   trait or type does not resolve to a declaration is taken to be any;
//! - a trait of the standard library, by the table below, which is the
//!   documentation of Rust 1.101: the traits of the prelude of each
//!   edition and those an import names. A type of the crate implements
//!   one by an impl of the crate, by a derive, or by an impl of the
//!   library for every type or for a reference to one that implements
//!   something (`holds`);
//! - a trait of a dependency that an import brings into scope, by the
//!   methods the dependency declares: one of the name is taken to apply;
//! - anything else an import may bring (one without a name, one that does
//!   not resolve, an item of the library that is neither in the table
//!   nor known not to be a trait) is taken to have the method.
//!
//! The front end has one type for `&T` and `&mut T`. A parameter of the
//! function is the reference its type is written to be; any other
//! receiver that is a reference is looked up as both.

use super::*;

use std::collections::HashSet;

/// How a method takes its receiver.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Value,
    Shared,
    Mutable,
}

use Kind::{Mutable as M, Shared as S, Value as V};

/// A trait of the standard library: its path in `core` (or `alloc`), the
/// first edition whose prelude has it (`NEVER`: an import only), and the
/// methods that take a receiver, each with the number of its parameters.
/// A method whose receiver is a `Pin` is left out: no step of a receiver
/// that is a type of the crate, or a reference to one, has that type.
struct Standard {
    item: &'static str,
    prelude: u16,
    methods: &'static [(&'static str, Kind, u8)],
}

const NEVER: u16 = u16::MAX;

#[rustfmt::skip]
static STANDARD: &[Standard] = &[
    Standard { item: "ops::Drop", prelude: 0, methods: &[("drop", M, 1)] },
    Standard { item: "ops::Fn", prelude: 0, methods: &[("call", S, 2)] },
    Standard { item: "ops::FnMut", prelude: 0, methods: &[("call_mut", M, 2)] },
    Standard { item: "ops::FnOnce", prelude: 0, methods: &[("call_once", V, 2)] },
    Standard { item: "ops::AsyncFn", prelude: 0, methods: &[("async_call", S, 2)] },
    Standard { item: "ops::AsyncFnMut", prelude: 0, methods: &[("async_call_mut", M, 2)] },
    Standard { item: "ops::AsyncFnOnce", prelude: 0, methods: &[("async_call_once", V, 2)] },
    Standard { item: "clone::Clone", prelude: 0, methods: &[("clone", S, 1), ("clone_from", M, 2)] },
    Standard { item: "cmp::Ord", prelude: 0, methods: &[("cmp", S, 2), ("max", V, 2), ("min", V, 2), ("clamp", V, 3), ("clamp_to", V, 2)] },
    Standard { item: "cmp::PartialEq", prelude: 0, methods: &[("eq", S, 2), ("ne", S, 2)] },
    Standard { item: "cmp::PartialOrd", prelude: 0, methods: &[("partial_cmp", S, 2), ("lt", S, 2), ("le", S, 2), ("gt", S, 2), ("ge", S, 2), ("__chaining_lt", S, 2), ("__chaining_le", S, 2), ("__chaining_gt", S, 2), ("__chaining_ge", S, 2)] },
    Standard { item: "convert::AsMut", prelude: 0, methods: &[("as_mut", M, 1)] },
    Standard { item: "convert::AsRef", prelude: 0, methods: &[("as_ref", S, 1)] },
    Standard { item: "convert::Into", prelude: 0, methods: &[("into", V, 1)] },
    Standard { item: "convert::TryInto", prelude: 2021, methods: &[("try_into", V, 1)] },
    Standard { item: "iter::DoubleEndedIterator", prelude: 0, methods: &[("next_back", M, 1), ("next_chunk_back", M, 1), ("advance_back_by", M, 2), ("nth_back", M, 2), ("try_rfold", M, 3), ("rfold", V, 3), ("rfind", M, 2)] },
    Standard { item: "iter::ExactSizeIterator", prelude: 0, methods: &[("len", S, 1), ("is_empty", S, 1)] },
    Standard { item: "iter::Extend", prelude: 0, methods: &[("extend", M, 2), ("extend_one", M, 2), ("extend_reserve", M, 2), ("extend_one_unchecked", M, 2)] },
    Standard { item: "iter::IntoIterator", prelude: 0, methods: &[("into_iter", V, 1)] },
    Standard { item: "iter::Iterator", prelude: 0, methods: &[("next", M, 1), ("next_chunk", M, 1), ("size_hint", S, 1), ("count", V, 1), ("last", V, 1), ("advance_by", M, 2), ("nth", M, 2), ("step_by", V, 2), ("chain", V, 2), ("zip", V, 2), ("intersperse", V, 2), ("intersperse_with", V, 2), ("map", V, 2), ("for_each", V, 2), ("filter", V, 2), ("filter_map", V, 2), ("enumerate", V, 1), ("peekable", V, 1), ("skip_while", V, 2), ("take_while", V, 2), ("map_while", V, 2), ("skip", V, 2), ("take", V, 2), ("scan", V, 3), ("flat_map", V, 2), ("flatten", V, 1), ("map_windows", V, 2), ("fuse", V, 1), ("inspect", V, 2), ("by_ref", M, 1), ("collect", V, 1), ("try_collect", M, 1), ("collect_into", V, 2), ("partition", V, 2), ("partition_in_place", V, 2), ("is_partitioned", V, 2), ("try_fold", M, 3), ("try_for_each", M, 2), ("fold", V, 3), ("reduce", V, 2), ("try_reduce", M, 2), ("all", M, 2), ("any", M, 2), ("find", M, 2), ("find_map", M, 2), ("try_find", M, 2), ("position", M, 2), ("rposition", M, 2), ("max", V, 1), ("min", V, 1), ("max_by_key", V, 2), ("max_by", V, 2), ("min_by_key", V, 2), ("min_by", V, 2), ("rev", V, 1), ("unzip", V, 1), ("copied", V, 1), ("cloned", V, 1), ("cycle", V, 1), ("array_chunks", V, 1), ("sum", V, 1), ("product", V, 1), ("cmp", V, 2), ("cmp_by", V, 3), ("partial_cmp", V, 2), ("partial_cmp_by", V, 3), ("eq", V, 2), ("eq_by", V, 3), ("ne", V, 2), ("lt", V, 2), ("le", V, 2), ("gt", V, 2), ("ge", V, 2), ("is_sorted", V, 1), ("is_sorted_by", V, 2), ("is_sorted_by_key", V, 2), ("__iterator_get_unchecked", M, 2)] },
    Standard { item: "future::Future", prelude: 2024, methods: &[] },
    Standard { item: "future::IntoFuture", prelude: 2024, methods: &[("into_future", V, 1)] },
    Standard { item: "borrow::ToOwned", prelude: 0, methods: &[("to_owned", S, 1), ("clone_into", S, 2)] },
    Standard { item: "string::ToString", prelude: 0, methods: &[("to_string", S, 1)] },
    Standard { item: "any::Any", prelude: NEVER, methods: &[("type_id", S, 1)] },
    Standard { item: "borrow::Borrow", prelude: NEVER, methods: &[("borrow", S, 1)] },
    Standard { item: "borrow::BorrowMut", prelude: NEVER, methods: &[("borrow_mut", M, 1)] },
    Standard { item: "clone::CloneToUninit", prelude: NEVER, methods: &[("clone_to_uninit", S, 2)] },
    Standard { item: "alloc::GlobalAlloc", prelude: NEVER, methods: &[("alloc", S, 2), ("dealloc", S, 3), ("alloc_zeroed", S, 2), ("realloc", S, 4)] },
    Standard { item: "fmt::Debug", prelude: NEVER, methods: &[("fmt", S, 2)] },
    Standard { item: "fmt::Display", prelude: NEVER, methods: &[("fmt", S, 2)] },
    Standard { item: "fmt::Binary", prelude: NEVER, methods: &[("fmt", S, 2)] },
    Standard { item: "fmt::Octal", prelude: NEVER, methods: &[("fmt", S, 2)] },
    Standard { item: "fmt::LowerHex", prelude: NEVER, methods: &[("fmt", S, 2)] },
    Standard { item: "fmt::UpperHex", prelude: NEVER, methods: &[("fmt", S, 2)] },
    Standard { item: "fmt::LowerExp", prelude: NEVER, methods: &[("fmt", S, 2)] },
    Standard { item: "fmt::UpperExp", prelude: NEVER, methods: &[("fmt", S, 2)] },
    Standard { item: "fmt::Pointer", prelude: NEVER, methods: &[("fmt", S, 2)] },
    Standard { item: "fmt::Write", prelude: NEVER, methods: &[("write_str", M, 2), ("write_char", M, 2), ("write_fmt", M, 2)] },
    Standard { item: "hash::Hash", prelude: NEVER, methods: &[("hash", S, 2)] },
    Standard { item: "hash::Hasher", prelude: NEVER, methods: &[("finish", S, 1), ("write", M, 2), ("write_u8", M, 2), ("write_u16", M, 2), ("write_u32", M, 2), ("write_u64", M, 2), ("write_u128", M, 2), ("write_usize", M, 2), ("write_i8", M, 2), ("write_i16", M, 2), ("write_i32", M, 2), ("write_i64", M, 2), ("write_i128", M, 2), ("write_isize", M, 2), ("write_length_prefix", M, 2), ("write_str", M, 2)] },
    Standard { item: "hash::BuildHasher", prelude: NEVER, methods: &[("build_hasher", S, 1), ("hash_one", S, 2)] },
    Standard { item: "ops::Deref", prelude: NEVER, methods: &[("deref", S, 1)] },
    Standard { item: "ops::DerefMut", prelude: NEVER, methods: &[("deref_mut", M, 1)] },
    Standard { item: "ops::Index", prelude: NEVER, methods: &[("index", S, 2)] },
    Standard { item: "ops::IndexMut", prelude: NEVER, methods: &[("index_mut", M, 2)] },
    Standard { item: "ops::Add", prelude: NEVER, methods: &[("add", V, 2)] },
    Standard { item: "ops::Sub", prelude: NEVER, methods: &[("sub", V, 2)] },
    Standard { item: "ops::Mul", prelude: NEVER, methods: &[("mul", V, 2)] },
    Standard { item: "ops::Div", prelude: NEVER, methods: &[("div", V, 2)] },
    Standard { item: "ops::Rem", prelude: NEVER, methods: &[("rem", V, 2)] },
    Standard { item: "ops::BitAnd", prelude: NEVER, methods: &[("bitand", V, 2)] },
    Standard { item: "ops::BitOr", prelude: NEVER, methods: &[("bitor", V, 2)] },
    Standard { item: "ops::BitXor", prelude: NEVER, methods: &[("bitxor", V, 2)] },
    Standard { item: "ops::Shl", prelude: NEVER, methods: &[("shl", V, 2)] },
    Standard { item: "ops::Shr", prelude: NEVER, methods: &[("shr", V, 2)] },
    Standard { item: "ops::Neg", prelude: NEVER, methods: &[("neg", V, 1)] },
    Standard { item: "ops::Not", prelude: NEVER, methods: &[("not", V, 1)] },
    Standard { item: "ops::AddAssign", prelude: NEVER, methods: &[("add_assign", M, 2)] },
    Standard { item: "ops::SubAssign", prelude: NEVER, methods: &[("sub_assign", M, 2)] },
    Standard { item: "ops::MulAssign", prelude: NEVER, methods: &[("mul_assign", M, 2)] },
    Standard { item: "ops::DivAssign", prelude: NEVER, methods: &[("div_assign", M, 2)] },
    Standard { item: "ops::RemAssign", prelude: NEVER, methods: &[("rem_assign", M, 2)] },
    Standard { item: "ops::BitAndAssign", prelude: NEVER, methods: &[("bitand_assign", M, 2)] },
    Standard { item: "ops::BitOrAssign", prelude: NEVER, methods: &[("bitor_assign", M, 2)] },
    Standard { item: "ops::BitXorAssign", prelude: NEVER, methods: &[("bitxor_assign", M, 2)] },
    Standard { item: "ops::ShlAssign", prelude: NEVER, methods: &[("shl_assign", M, 2)] },
    Standard { item: "ops::ShrAssign", prelude: NEVER, methods: &[("shr_assign", M, 2)] },
    Standard { item: "ops::RangeBounds", prelude: NEVER, methods: &[("start_bound", S, 1), ("end_bound", S, 1), ("contains", S, 2), ("is_empty", S, 1)] },
    Standard { item: "error::Error", prelude: NEVER, methods: &[("source", S, 1), ("description", S, 1), ("cause", S, 1), ("provide", S, 2), ("type_id", S, 2)] },
    Standard { item: "str::FromStr", prelude: NEVER, methods: &[] },
    Standard { item: "default::Default", prelude: NEVER, methods: &[] },
    Standard { item: "convert::From", prelude: NEVER, methods: &[] },
    Standard { item: "convert::TryFrom", prelude: NEVER, methods: &[] },
    Standard { item: "iter::FromIterator", prelude: NEVER, methods: &[] },
    Standard { item: "iter::FusedIterator", prelude: NEVER, methods: &[] },
    Standard { item: "iter::Sum", prelude: NEVER, methods: &[] },
    Standard { item: "iter::Product", prelude: NEVER, methods: &[] },
    Standard { item: "marker::Copy", prelude: NEVER, methods: &[] },
    Standard { item: "marker::Send", prelude: NEVER, methods: &[] },
    Standard { item: "marker::Sync", prelude: NEVER, methods: &[] },
    Standard { item: "marker::Sized", prelude: NEVER, methods: &[] },
    Standard { item: "marker::Unpin", prelude: NEVER, methods: &[] },
    Standard { item: "cmp::Eq", prelude: 0, methods: &[("assert_receiver_is_total_eq", S, 1), ("assert_fields_are_eq", S, 1)] },
];

/// Modules of the standard library. An import of one brings no trait.
const MODULES: &[&str] = &[
    "fmt",
    "mem",
    "ptr",
    "slice",
    "str",
    "cmp",
    "ops",
    "iter",
    "convert",
    "marker",
    "cell",
    "num",
    "option",
    "result",
    "hint",
    "sync",
    "sync::atomic",
    "array",
    "char",
    "ascii",
    "borrow",
    "clone",
    "default",
    "hash",
    "future",
    "pin",
    "task",
    "time",
    "any",
    "error",
    "panic",
    "arch",
    "alloc",
    "ffi",
    "net",
    "intrinsics",
    "primitive",
    "f32",
    "f64",
    "u8",
    "u16",
    "u32",
    "u64",
    "u128",
    "usize",
    "i8",
    "i16",
    "i32",
    "i64",
    "i128",
    "isize",
    "boxed",
    "collections",
    "rc",
    "string",
    "vec",
];

/// Items of the standard library that are no traits, besides those of
/// `Names::known_import`.
#[rustfmt::skip]
const ITEMS: &[&str] = &[
    "mem::MaybeUninit", "mem::ManuallyDrop", "mem::Discriminant", "mem::discriminant", "mem::take", "mem::zeroed",
    "mem::needs_drop", "cell::Cell", "cell::UnsafeCell", "cell::RefCell", "cell::OnceCell", "cell::Ref",
    "cell::RefMut", "marker::PhantomData", "marker::PhantomPinned", "sync::atomic::AtomicBool",
    "sync::atomic::AtomicU8", "sync::atomic::AtomicU16", "sync::atomic::AtomicU32", "sync::atomic::AtomicUsize",
    "sync::atomic::AtomicI8", "sync::atomic::AtomicI16", "sync::atomic::AtomicI32", "sync::atomic::AtomicIsize",
    "sync::atomic::AtomicPtr", "sync::atomic::Ordering", "sync::atomic::fence", "sync::atomic::compiler_fence",
    "panic::PanicInfo", "panic::Location", "fmt::Formatter", "fmt::Result", "fmt::Error", "fmt::Arguments",
    "result::Result", "result::Result::Ok", "result::Result::Err", "option::Option::Some", "option::Option::None",
    "num::Wrapping", "num::Saturating", "num::ParseIntError", "num::TryFromIntError", "ops::Range",
    "ops::RangeInclusive", "ops::RangeFrom", "ops::RangeTo", "ops::RangeFull", "ops::RangeToInclusive",
    "ops::ControlFlow", "ops::Bound", "convert::Infallible", "convert::identity", "time::Duration", "ffi::c_void",
    "ffi::CStr", "ffi::FromBytesWithNulError", "ffi::FromBytesWithNulError::InteriorNul",
    "ffi::FromBytesWithNulError::NotNulTerminated", "ffi::c_char", "ffi::c_int", "ffi::c_uint", "ffi::c_long",
    "ffi::c_ulong", "ffi::c_short",
    "ffi::c_ushort", "ffi::c_uchar", "ffi::c_schar", "ffi::c_longlong", "ffi::c_ulonglong", "ffi::c_float",
    "ffi::c_double", "iter::Peekable", "iter::once", "iter::repeat", "iter::empty", "iter::from_fn", "iter::zip",
    "iter::successors", "iter::Rev", "iter::Map", "iter::Enumerate", "array::from_fn", "char::from_u32",
    "char::from_digit", "str::from_utf8", "str::from_utf8_mut", "str::from_utf8_unchecked", "str::from_utf8_unchecked_mut", "str::Chars", "str::Bytes", "slice::Iter",
    "slice::IterMut", "slice::from_ref", "slice::from_mut", "ptr::slice_from_raw_parts",
    "ptr::slice_from_raw_parts_mut", "ptr::drop_in_place", "ptr::dangling", "ptr::dangling_mut", "cmp::Reverse",
    "task::RawWaker", "task::RawWakerVTable", "any::TypeId", "any::type_name", "alloc::Layout", "write", "writeln",
    "assert", "assert_eq", "assert_ne", "debug_assert", "debug_assert_eq", "debug_assert_ne", "matches", "panic",
    "unreachable", "unimplemented", "todo", "vec::Vec", "boxed::Box", "string::String", "rc::Rc", "sync::Arc",
    "borrow::Cow", "collections::VecDeque", "format", "vec",
];

fn prelude(name: &str) -> Option<usize> {
    STANDARD
        .iter()
        .position(|s| short(s.item) == name && (s.prelude != NEVER || PRELUDE_MARKERS.contains(&s.item)))
}

fn standard(item: &str) -> Option<usize> {
    // Only normalize a path already known to belong to the library. A
    // local trait called Iterator has its own declaration and methods.
    let plain = item.contains("r#").then(|| item.replace("r#", ""));
    let item = plain.as_deref().unwrap_or(item);
    // The prelude modules re-export the traits, so an impl spelled this
    // way applies even when the call site uses a different edition.
    if let Some(("v1" | "rust_2015" | "rust_2018" | "rust_2021" | "rust_2024" | "rust_future", name)) =
        item.strip_prefix("prelude::").and_then(|path| path.split_once("::"))
    {
        return prelude(name);
    }
    STANDARD.iter().position(|s| s.item == item)
}

/// The last name of a path of the table.
fn short(item: &str) -> &str {
    item.rsplit("::").next().unwrap()
}

/// A method as a trait or an impl declares it. No `kind`: the receiver
/// is written with a type (`self: Box<Self>`), which may be that of any
/// step. No `params`: their number was not read.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Method {
    kind: Option<Kind>,
    params: Option<usize>,
}

impl Method {
    const ANY: Method = Method {
        kind: None,
        params: None,
    };
}

#[derive(Debug)]
enum Interface {
    /// A trait the crate declares, by its path.
    Local(String),
    /// One of the table.
    Standard(usize),
    /// Another trait of the library, or one of a dependency.
    Foreign,
    Unknown,
}

#[derive(Debug)]
enum Base {
    /// A struct, enum or union: of the crate, or of a dependency (`@...`).
    Named(String),
    /// A parameter of the impl.
    Param,
    Unknown,
}

/// `impl Interface for &..&Base`: the references from the outside in,
/// each with whether it is `&mut`.
#[derive(Debug)]
struct Impl {
    interface: Interface,
    layers: Vec<bool>,
    base: Base,
}

/// What a crate declares that decides the lookup of a method.
#[derive(Default, Debug)]
pub(in crate::rust) struct Facts {
    /// Every `trait` of the text is one of `traits`.
    complete: bool,
    /// The traits, each with its methods that take a receiver.
    traits: HashMap<String, HashMap<String, Method>>,
    impls: Vec<Impl>,
    /// The traits of the table each type derives.
    derives: HashMap<String, Vec<usize>>,
    /// The types with a derive that was not resolved.
    opaque: HashSet<String>,
    /// The structs, enums and unions.
    nominal: HashSet<String>,
    /// The type aliases.
    aliases: HashSet<String>,
    /// How each method of a type's own takes its receiver, by the path of
    /// the type (empty: a type that did not resolve) and the name. `None`
    /// where two say different things.
    inherent: HashMap<(String, String), Option<Kind>>,
}

fn identifier(text: &str) -> bool {
    text.starts_with(|c: char| c == '_' || c.is_alphabetic())
}

/// The change of the depth in angle brackets that a token makes.
fn angle(text: &str) -> isize {
    match text {
        "<" => 1,
        "<<" => 2,
        ">" => -1,
        ">>" => -2,
        _ => 0,
    }
}

/// The index after the generic parameters or arguments that start at
/// `t[at]`, which is `<`.
fn after_angles(t: &[Token<'_>], at: usize) -> Option<usize> {
    let mut depth = 0isize;
    for (i, token) in t.iter().enumerate().skip(at) {
        depth += angle(token.text);
        if depth <= 0 {
            return (depth == 0).then_some(i + 1);
        }
    }
    None
}

/// The method that the tokens after `fn name` declare, or `None` where
/// they declare a function without a receiver.
fn signature(t: &[Token<'_>]) -> Option<Method> {
    let mut at = 0;
    if t.first().is_some_and(|x| x.text == "<") {
        let Some(next) = after_angles(t, 0) else {
            return Some(Method::ANY);
        };
        at = next;
    }
    if t.get(at).is_none_or(|x| x.text != "(") {
        return Some(Method::ANY);
    }
    let text = |i: usize| t.get(i).map_or("", |x| x.text);
    let mut i = at + 1;
    let mut kind = V;
    if text(i) == "&" {
        i += 1;
        if text(i).starts_with('\'') {
            i += 1;
        }
        kind = S;
        if text(i) == "mut" {
            kind = M;
            i += 1;
        }
    } else if text(i) == "mut" {
        i += 1;
    }
    if text(i) != "self" {
        return None;
    }
    let kind = match text(i + 1) {
        "," | ")" => Some(kind),
        _ => None,
    };
    // The parameters: the commas of the list itself, less one that ends it.
    let (mut depth, mut angles, mut commas) = (0usize, 0isize, 0usize);
    let mut params = None;
    for (j, token) in t.iter().enumerate().skip(at + 1) {
        match token.text {
            ")" if depth == 0 => {
                params = Some(commas + usize::from(t[j - 1].text != ","));
                break;
            }
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            "," if depth == 0 && angles == 0 => commas += 1,
            other if depth == 0 => angles = (angles + angle(other)).max(0),
            _ => {}
        }
    }
    Some(Method { kind, params })
}

/// The methods a body of a trait or of an impl declares itself, and not
/// what a function inside one of them declares.
fn signatures(body: Option<Cursor<'_>>) -> HashMap<String, Method> {
    let mut found: HashMap<String, Method> = HashMap::new();
    let Some(body) = body else { return found };
    let t = body.t;
    let mut depth = 0usize;
    for (i, token) in t.iter().enumerate() {
        match token.text {
            "{" | "(" | "[" => depth += 1,
            "}" | ")" | "]" => depth = depth.saturating_sub(1),
            "fn" if depth == 0 && t.get(i + 1).is_some_and(|x| identifier(x.text)) => {
                let name = macros::spelling(t[i + 1].text);
                let name = name.strip_prefix("r#").unwrap_or(name);
                if let Some(method) = signature(&t[i + 2..]) {
                    found
                        .entry(name.to_owned())
                        .and_modify(|m| {
                            if *m != method {
                                *m = Method::ANY;
                            }
                        })
                        .or_insert(method);
                }
            }
            _ => {}
        }
    }
    found
}

/// A path at the head of `t`: its text, and the index after it and after
/// the generic arguments of its last name.
fn path(t: &[Token<'_>]) -> Option<(String, usize)> {
    let mut text = String::new();
    let mut at = 0;
    loop {
        let name = t.get(at)?.text;
        if !identifier(name) {
            return None;
        }
        text = modules::join(&text, name);
        at += 1;
        match t.get(at).map(|x| x.text) {
            Some("::") => at += 1,
            Some("<") => return Some((text, after_angles(t, at)?)),
            _ => return Some((text, at)),
        }
    }
}

impl Facts {
    /// An unread target argument can still win inference, e.g. a second
    /// AsRef impl for str alongside one for [u8]. Unless the source names
    /// the exact trait application, count even impls with unread bodies.
    pub(super) fn check_conversion(&self, owner: &str, interface: &str) -> Result<()> {
        let interface = methods::base(interface);
        if !methods::slice_conversion(interface) {
            return Ok(());
        }
        let index = interface.strip_prefix("core::").and_then(standard).unwrap();
        let mut possible = self.impls.iter().filter(|i| {
            (matches!(i.interface, Interface::Unknown) || matches!(i.interface, Interface::Standard(n) if n == index))
                && self.fits(i, &[], methods::base(owner))
        });
        if possible
            .next()
            .is_some_and(|i| matches!(i.interface, Interface::Standard(_)))
            && possible.next().is_none()
        {
            Ok(())
        } else {
            Err(format!("ambiguous Rust conversion '{interface}' for '{owner}'"))
        }
    }

    /// An inherent method wins over a trait at the same borrow step.
    /// Count aliases and unknown owners too, even for unread bodies.
    pub(super) fn check_byte_view(&self, owner: &str) -> Result<()> {
        if !self.nominal.contains(owner)
            || self.inherent.contains_key(&(owner.into(), "as_ref".into()))
            || self.inherent.contains_key(&(String::new(), "as_ref".into()))
        {
            return Err(format!("unresolved Rust method '{owner}::as_ref'"));
        }
        self.check_conversion(owner, methods::AS_REF)
    }

    /// An impl of AsRef<Local> is legal for a record from another
    /// crate. Different dependency paths may designate the same record.
    pub(super) fn foreign_as_ref(&self, record: &str) -> bool {
        let index = standard("convert::AsRef").unwrap();
        self.implements(&[], record, |i| matches!(i, Interface::Standard(n) if *n == index))
    }

    fn interface(&self, names: &Names, module: &str, t: &[Token<'_>]) -> Interface {
        let Some((spelled, end)) = path(t) else {
            return Interface::Unknown;
        };
        if end != t.len() {
            return Interface::Unknown;
        }
        let Ok(resolved) = names.resolve(module, &spelled) else {
            return Interface::Unknown;
        };
        if self.traits.contains_key(&resolved) {
            return Interface::Local(resolved);
        }
        if resolved.starts_with('@') {
            // A dependency can re-export a prelude trait under any name.
            // Only its own declarations are known to be distinct traits.
            let Ok(Some((lib, path))) = names.dependency_item(&resolved) else {
                return Interface::Unknown;
            };
            if lib.names.lookup.traits.contains_key(&path) {
                return Interface::Foreign;
            }
            return lib
                .names
                .library_item(&path)
                .and_then(standard)
                .map_or(Interface::Unknown, Interface::Standard);
        }
        if let Some(item) = names.library_item(&resolved) {
            return standard(item).map_or(Interface::Foreign, Interface::Standard);
        }
        // A name of the prelude, which nothing of the module stands before.
        if !spelled.contains("::")
            && resolved == modules::join(module, &spelled)
            && !names.core_shadowed
            && !names.prelude_shadows.contains(&resolved)
            && !names.is_imported(&resolved)
            && let Some(i) = prelude(&spelled)
        {
            return Interface::Standard(i);
        }
        Interface::Unknown
    }

    /// The type an impl is for, or `None` for one that is no struct, enum
    /// or union and no reference to one: a slice, a tuple, a number.
    fn target(
        &self,
        names: &Names,
        module: &str,
        params: &HashSet<&str>,
        t: &[Token<'_>],
    ) -> Option<(Vec<bool>, Base)> {
        let mut layers = Vec::new();
        let mut at = 0;
        loop {
            match t.get(at).map(|x| x.text) {
                Some("&") => {}
                Some("&&") => layers.push(false),
                _ => break,
            }
            at += 1;
            if t.get(at).is_some_and(|x| x.text.starts_with('\'')) {
                at += 1;
            }
            let mutable = t.get(at).is_some_and(|x| x.text == "mut");
            at += usize::from(mutable);
            layers.push(mutable);
        }
        let rest = &t[at..];
        let base = match rest.first().map(|x| x.text) {
            Some("dyn" | "[" | "*" | "fn" | "unsafe" | "extern" | "!") => return None,
            Some(name) if identifier(name) => match path(rest) {
                Some((spelled, end)) if end == rest.len() => {
                    if rest.len() == 1 && params.contains(name) {
                        Base::Param
                    } else {
                        match names.resolve(module, &spelled) {
                            Ok(resolved) if self.nominal.contains(&resolved) || resolved.starts_with('@') => {
                                Base::Named(resolved)
                            }
                            // A number, `bool`, `char` or `str`, where the
                            // module gives the name to nothing else.
                            Ok(resolved)
                                if rest.len() == 1
                                    && (primitive(name).is_some() || name == "str")
                                    && resolved == modules::join(module, name)
                                    && !self.aliases.contains(&resolved) =>
                            {
                                return None;
                            }
                            _ => Base::Unknown,
                        }
                    }
                }
                _ => Base::Unknown,
            },
            _ => Base::Unknown,
        };
        Some((layers, base))
    }

    fn implementation(&mut self, names: &Names, d: &Decl<'_>) {
        let mut head = d.head;
        head.eat("unsafe");
        if !head.eat("impl") {
            return;
        }
        let t = head.t;
        let mut at = 0;
        let mut params = HashSet::new();
        if t.first().is_some_and(|x| x.text == "<") {
            let Some(end) = after_angles(t, 0) else {
                self.unread(d);
                return;
            };
            let mut depth = 0isize;
            for (i, token) in t[..end].iter().enumerate() {
                depth += angle(token.text);
                if depth == 1 && matches!(token.text, "<" | ",") && t.get(i + 1).is_some_and(|x| identifier(x.text)) {
                    let name = if t[i + 1].text == "const" {
                        t.get(i + 2).map_or("", |x| x.text)
                    } else {
                        t[i + 1].text
                    };
                    params.insert(name);
                }
            }
            at = end;
        }
        // `for` between the trait and the type, and the `where` that ends
        // the type. A `for<'a>` is a bound.
        let (mut depth, mut angles) = (0usize, 0isize);
        let (mut split, mut end) = (None, t.len());
        for (i, token) in t.iter().enumerate().skip(at) {
            match token.text {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.saturating_sub(1),
                "where" if depth == 0 && angles == 0 => {
                    end = i;
                    break;
                }
                "for" if depth == 0 && angles == 0 && split.is_none() && t.get(i + 1).is_none_or(|x| x.text != "<") => {
                    split = Some(i);
                }
                other if depth == 0 => angles = (angles + angle(other)).max(0),
                _ => {}
            }
        }
        let Some(split) = split else {
            // The type's own methods.
            let key = match self.target(names, &d.module, &params, &t[at..end]) {
                Some((layers, Base::Named(path))) if layers.is_empty() => path,
                None => return,
                _ => String::new(),
            };
            for (name, method) in signatures(d.body) {
                self.inherent
                    .entry((key.clone(), name))
                    .and_modify(|kind| {
                        if *kind != method.kind {
                            *kind = None;
                        }
                    })
                    .or_insert(method.kind);
            }
            return;
        };
        if t.get(at).is_some_and(|x| x.text == "!") {
            return;
        }
        let interface = self.interface(names, &d.module, &t[at..split]);
        if let Some((layers, base)) = self.target(names, &d.module, &params, &t[split + 1..end]) {
            self.impls.push(Impl {
                interface,
                layers,
                base,
            });
        }
    }

    /// An impl whose head was not read: of any trait, for any type.
    fn unread(&mut self, d: &Decl<'_>) {
        self.impls.push(Impl {
            interface: Interface::Unknown,
            layers: Vec::new(),
            base: Base::Unknown,
        });
        for (name, _) in signatures(d.body) {
            self.inherent.insert((String::new(), name), None);
        }
    }

    fn fits(&self, item: &Impl, layers: &[bool], ty: &str) -> bool {
        match &item.base {
            Base::Unknown => true,
            Base::Param => layers.starts_with(&item.layers),
            // Two types that the crate does not declare may be one, under
            // two paths of a dependency.
            Base::Named(path) => {
                item.layers == layers && (path == ty || !self.nominal.contains(path) && !self.nominal.contains(ty))
            }
        }
    }

    /// Whether an impl of the crate may give the type, behind these
    /// references, a trait that `wanted` accepts or one that is not known.
    fn implements(&self, layers: &[bool], ty: &str, wanted: impl Fn(&Interface) -> bool) -> bool {
        self.impls.iter().any(|item| {
            (matches!(item.interface, Interface::Unknown) || wanted(&item.interface)) && self.fits(item, layers, ty)
        })
    }
}

/// The traits without a method that the prelude of every edition has, and
/// those of Rust 2021 on: an impl may name one without an import.
const PRELUDE_MARKERS: &[&str] = &[
    "marker::Copy",
    "marker::Send",
    "marker::Sized",
    "marker::Sync",
    "marker::Unpin",
    "cmp::Eq",
    "default::Default",
    "convert::From",
    "convert::TryFrom",
    "iter::FromIterator",
];

/// What the declarations of a crate say of its traits, its impls and the
/// methods of its types. `complete`: no `trait` of the text was left out
/// of the declarations.
pub(super) fn collect(krate: &Crate<'_>, complete: bool) -> Facts {
    let names = &krate.names;
    let mut facts = Facts {
        complete,
        ..Default::default()
    };
    for d in &krate.decls {
        let mut head = d.head;
        head.eat("unsafe");
        let keyword = head.peek();
        if !matches!(keyword, "struct" | "enum" | "union" | "trait" | "type") || head.next().is_err() {
            continue;
        }
        let Ok(name) = head.ident() else { continue };
        let path = modules::join(&d.module, name);
        if keyword == "type" {
            facts.aliases.insert(path);
            continue;
        }
        if keyword == "trait" {
            let methods = signatures(d.body);
            facts
                .traits
                .entry(path)
                .and_modify(|known| {
                    // Two declarations of one path: whatever either says.
                    for (name, method) in &methods {
                        known
                            .entry(name.clone())
                            .and_modify(|m| *m = Method::ANY)
                            .or_insert(*method);
                    }
                })
                .or_insert(methods);
            continue;
        }
        facts.nominal.insert(path.clone());
        if d.export.derives.is_empty() {
            continue;
        }
        match derive::traits(names, d) {
            Ok(traits) => {
                let derived = facts.derives.entry(path.clone()).or_default();
                for name in traits {
                    match STANDARD
                        .iter()
                        .position(|s| short(s.item) == name && DERIVES.contains(&s.item))
                    {
                        Some(i) => derived.push(i),
                        None => {
                            facts.opaque.insert(path.clone());
                        }
                    }
                }
            }
            Err(_) => {
                facts.opaque.insert(path);
            }
        }
    }
    for d in &krate.decls {
        facts.implementation(names, d);
    }
    facts
}

/// The traits a derive of the library implements.
const DERIVES: &[&str] = &[
    "marker::Copy",
    "clone::Clone",
    "fmt::Debug",
    "cmp::PartialEq",
    "cmp::Eq",
    "default::Default",
    "hash::Hash",
    "cmp::PartialOrd",
    "cmp::Ord",
];

/// The steps of the lookup that come before the one where a method of the
/// type is found, each as the references around the type that a trait is
/// implemented for and the way its method takes the receiver.
type Step = (&'static [bool], Kind);

/// A receiver of the type itself, before a method that borrows it.
const OWNED_SHARED: &[Step] = &[(&[], V)];
/// The same before a method that borrows it mutably.
const OWNED_MUTABLE: &[Step] = &[(&[], V), (&[false], V), (&[], S)];
/// A `&T`, before a method that takes a `T`.
const SHARED_VALUE: &[Step] = &[
    (&[false], V),
    (&[], S),
    (&[false, false], V),
    (&[false], S),
    (&[true, false], V),
    (&[false], M),
];
/// A `&T`, before a method that takes a `&mut T`: those, and the `T`.
const SHARED_MUTABLE: &[Step] = &[
    (&[false], V),
    (&[], S),
    (&[false, false], V),
    (&[false], S),
    (&[true, false], V),
    (&[false], M),
    (&[], V),
];
/// A `&mut T`, before a method that takes a `T`.
const MUTABLE_VALUE: &[Step] = &[
    (&[true], V),
    (&[], M),
    (&[false, true], V),
    (&[true], S),
    (&[true, true], V),
    (&[true], M),
];
/// A `&mut T`, before a method that takes a `&T`: those, and the `T`.
const MUTABLE_SHARED: &[Step] = &[
    (&[true], V),
    (&[], M),
    (&[false, true], V),
    (&[true], S),
    (&[true, true], V),
    (&[true], M),
    (&[], V),
];

/// The steps before the one of a method of the type. `reference`: the
/// receiver is a `&T` or a `&mut T`, which are one type here, and not a
/// `T`; inside, which of the two it is written to be, where a parameter
/// of the function says so. `taken`: how the method takes its receiver,
/// where that is known of a method that borrows.
fn earlier_steps(reference: Option<Option<bool>>, value: bool, taken: Option<Kind>) -> Vec<Step> {
    let sets: &[&[Step]] = match (reference, value, taken) {
        (None, true, _) => &[],
        (None, false, Some(S)) => &[OWNED_SHARED],
        (None, false, _) => &[OWNED_MUTABLE],
        (Some(Some(false)), true, _) => &[SHARED_VALUE],
        (Some(Some(true)), true, _) => &[MUTABLE_VALUE],
        (Some(None), true, _) => &[SHARED_VALUE, MUTABLE_VALUE],
        // A `&T` is the type a method that borrows takes, and a `&mut T`
        // the one that borrows mutably.
        (Some(Some(false)), false, Some(S)) | (Some(Some(true)), false, Some(M)) => &[],
        (Some(Some(false)), false, _) => &[SHARED_MUTABLE],
        (Some(Some(true)), false, _) => &[MUTABLE_SHARED],
        (Some(None), false, Some(S)) => &[MUTABLE_SHARED],
        (Some(None), false, Some(M)) => &[SHARED_MUTABLE],
        (Some(None), false, _) => &[MUTABLE_SHARED, SHARED_MUTABLE],
    };
    let mut steps = Vec::new();
    for step in sets.iter().copied().flatten() {
        if !steps.contains(step) {
            steps.push(*step);
        }
    }
    steps
}

/// What the imports of a module bring into scope.
#[derive(Default)]
struct Scope {
    /// Something that may be any trait, as a refusal names it.
    unknown: Option<String>,
    /// Traits of the crate, by path.
    local: Vec<String>,
    /// Traits of the table.
    standard: Vec<usize>,
    /// Traits of dependencies, each with the method it has of the name
    /// asked for, and the path of the import.
    foreign: Vec<(Method, String)>,
}

impl Names {
    /// The path below `core`, `std` or `alloc` of an item of the library.
    pub(super) fn library_item<'a>(&self, path: &'a str) -> Option<&'a str> {
        self.standard_item(path).or_else(|| self.alloc_path(path))
    }

    /// The facts of the crates that may say something of a type, each with
    /// the path the type has there: this crate, and the dependency that
    /// declares it.
    fn lookup_facts(&self, ty: &str) -> Vec<(&Facts, String)> {
        let mut found = vec![(&*self.lookup, ty.to_owned())];
        if let Ok(Some((lib, item))) = self.dependency_item(ty) {
            found.push((&*lib.names.lookup, item));
        }
        found
    }

    /// Whether the type, behind these references, may implement a trait of
    /// the table: by an impl of a crate, by a derive, or by an impl of the
    /// library. Those of the library are the ones its documentation lists
    /// for every type, for a type that implements another trait, and for
    /// a reference to a type that implements the trait.
    fn holds(&self, index: usize, layers: &[bool], ty: &str) -> bool {
        let item = STANDARD[index].item;
        let foreign = ty.starts_with('@');
        let direct = self.lookup_facts(ty).into_iter().any(|(facts, path)| {
            facts.implements(layers, &path, |i| matches!(i, Interface::Standard(n) if *n == index))
                || layers.is_empty()
                    && (facts.opaque.contains(&path) || facts.derives.get(&path).is_some_and(|d| d.contains(&index)))
        });
        // A type of a dependency that was not read may implement anything.
        if direct || foreign && !matches!(self.dependency_item(ty), Ok(Some(_))) {
            return true;
        }
        let of = |other: &str, layers: &[bool]| self.holds(standard(other).unwrap(), layers, ty);
        let inner = |layers: &[bool]| self.holds(index, &layers[1..], ty);
        match (item, layers.first()) {
            ("convert::Into" | "convert::TryInto" | "any::Any" | "borrow::Borrow", _) => true,
            ("borrow::BorrowMut", None | Some(true)) => true,
            ("iter::IntoIterator", _) => of("iter::Iterator", layers),
            ("future::IntoFuture", _) => of("future::Future", layers),
            ("borrow::ToOwned" | "clone::CloneToUninit", _) => of("clone::Clone", layers),
            ("string::ToString", _) => of("fmt::Display", layers),
            ("clone::Clone" | "marker::Copy", Some(false)) => true,
            ("ops::Deref", Some(_)) => true,
            ("ops::DerefMut", Some(true)) => true,
            (
                "iter::Iterator"
                | "iter::DoubleEndedIterator"
                | "iter::ExactSizeIterator"
                | "future::Future"
                | "fmt::Write"
                | "hash::Hasher"
                | "convert::AsMut",
                Some(true),
            ) => inner(layers),
            (
                "cmp::PartialEq" | "cmp::PartialOrd" | "cmp::Ord" | "cmp::Eq" | "convert::AsRef" | "hash::Hash"
                | "fmt::Debug" | "fmt::Display" | "fmt::Binary" | "fmt::Octal" | "fmt::LowerHex" | "fmt::UpperHex"
                | "fmt::LowerExp" | "fmt::UpperExp",
                Some(_),
            ) => inner(layers),
            ("fmt::Pointer", Some(_)) => true,
            ("error::Error", Some(false)) => inner(layers),
            ("ops::Fn" | "ops::FnMut" | "ops::FnOnce", Some(false)) => of("ops::Fn", &layers[1..]),
            ("ops::FnMut" | "ops::FnOnce", Some(true)) => of("ops::FnMut", &layers[1..]),
            ("ops::AsyncFn" | "ops::AsyncFnMut" | "ops::AsyncFnOnce", Some(false)) => of("ops::AsyncFn", &layers[1..]),
            ("ops::AsyncFnMut" | "ops::AsyncFnOnce", Some(true)) => of("ops::AsyncFnMut", &layers[1..]),
            _ => false,
        }
    }
}

impl Parser<'_, '_> {
    /// What the imports of the module and of the block bring into scope
    /// that may have a method `name`.
    fn lookup_scope(&self, name: &str) -> Scope {
        let names = &*self.names;
        let mut scope = Scope::default();
        let (paths, anonymous) = names.imported(self.module);
        if anonymous {
            scope.unknown = Some("an import without a name (`as _`)".into());
        }
        for path in paths {
            let Some(path) = path else {
                scope.unknown = Some("an import that does not resolve".into());
                continue;
            };
            // What the path names, in the crate that declares it.
            let (owner, item, library) = match names.dependency_item(&path) {
                Ok(Some((lib, item))) => (&lib.names, item, Some(lib)),
                // The crate itself, under its name.
                Ok(None) if path.starts_with('@') && !path.contains("::") => continue,
                Ok(None) if !path.starts_with('@') => (names, path.clone(), None),
                _ => {
                    scope.unknown = Some(format!("the import of '{}'", path.trim_start_matches('@')));
                    continue;
                }
            };
            if let Some(known) = owner.library_item(&item) {
                if let Some(index) = standard(known) {
                    scope.standard.push(index);
                } else if !(MODULES.contains(&known) || ITEMS.contains(&known) || owner.known_import(&item)) {
                    scope.unknown = Some(format!("the import of '{item}'"));
                }
            } else if let Some(methods) = owner.lookup.traits.get(&item) {
                if library.is_none() {
                    scope.local.push(item);
                } else if let Some(method) = methods.get(name) {
                    scope.foreign.push((*method, path.trim_start_matches('@').to_owned()));
                }
            } else {
                // Anything else has to be known to be no trait. An item
                // that the type namespace of its crate has under the path
                // is none: no trait stands beside it. Where every `trait`
                // of that crate was read, so is anything else the crate
                // has, and anything under a module or a type of the crate.
                // A path that leads out of the crate, to one that is not
                // given, names something that is not known: it may be a
                // trait, with an impl for every type.
                let functions = library.map_or(self.functions, |lib| &lib.functions);
                let nominal = |path: &str| owner.types.named.contains_key(path) || owner.lookup.nominal.contains(path);
                let typed = nominal(&item) || owner.types.aliases.contains_key(&item) || owner.is_module("", &item);
                let valued = functions.contains_key(&item)
                    || owner.constants.contains_key(&item)
                    || owner.const_names.contains(&item)
                    || owner.statics.contains_key(&item);
                let inside = item
                    .rsplit_once("::")
                    .is_none_or(|(parent, _)| owner.is_module("", parent) || nominal(parent));
                if !(typed || owner.lookup.complete && (valued || inside)) {
                    scope.unknown = Some(format!("the import of '{}'", path.trim_start_matches('@')));
                }
            }
        }
        scope
    }

    /// Whether no import of the module, and none of the block, brings a
    /// trait that may have a method `name`: each is a trait whose methods
    /// are all known and are others, or something known to be no trait.
    /// A trait takes a call only by a method of its own: those of a trait
    /// it requires are in scope where that trait is.
    pub(super) fn imports_lack(&self, name: &str) -> bool {
        let names = &*self.names;
        let name = name.strip_prefix("r#").unwrap_or(name);
        let scope = self.lookup_scope(name);
        scope.unknown.is_none()
            && scope.foreign.is_empty()
            && scope
                .standard
                .iter()
                .all(|&i| STANDARD[i].methods.iter().all(|m| m.0 != name))
            && scope.local.iter().all(|path| {
                names.associated.complete_traits.contains(path)
                    && names
                        .lookup
                        .traits
                        .get(path)
                        .is_some_and(|methods| !methods.contains_key(name))
            })
    }

    /// How the method `name` of a trait takes its receiver, by the path
    /// the front end has for the trait.
    fn declared_kind(&self, interface: &str, name: &str) -> Option<Kind> {
        if let Some(methods) = self.names.lookup.traits.get(interface) {
            return methods.get(name)?.kind;
        }
        let item = operators::standard(interface)
            .map(|op| op.public)
            .or_else(|| interface.strip_prefix("core::"))?;
        let methods = STANDARD[standard(item)?].methods;
        methods.iter().find(|m| m.0 == name).map(|m| m.1)
    }

    /// Which reference a receiver is written to be: `&mut` (true) or `&`
    /// (false). Only a parameter of the function says so, by its type as
    /// it is written or by `&self` and `&mut self`: a parameter keeps its
    /// type whatever is assigned to it, and a `let` of its name is another
    /// local.
    fn declared_reference(&self, receiver: &Expr) -> Option<bool> {
        let calls = self.generics.as_ref()?;
        let EK::Load(place) = &receiver.kind else { return None };
        let EK::Local(id) = place.kind else { return None };
        calls.templates.declared_borrow(calls.caller, id)
    }

    /// Refuses a call that is read as the method `path` of the crate where
    /// a method of a trait in scope may be found before it (see the head
    /// of this file). `receiver` is the type of the receiver as it is
    /// written and `first` the type of the first parameter of the method,
    /// which has `params` parameters.
    pub(super) fn earlier_method(&self, path: &str, receiver: &Expr, first: TypeId, params: usize) -> Result<()> {
        let names = &*self.names;
        let name = path.rsplit("::").next().unwrap();
        let name = name.strip_prefix("r#").unwrap_or(name);
        let value = !memory::is_ref(self.prog, first);
        let owner = if value {
            first
        } else {
            self.prog.pointee(first).unwrap()
        };
        let Some(ty) = names.types.paths.get(&owner) else {
            // No struct, enum or union: what a number, a tuple or an array
            // implements is not followed here, and the name decides.
            return match value {
                true => Ok(()),
                false => self.earlier_by_name(path, receiver.ty != first, params),
            };
        };
        let ty = methods::base(ty);
        let reference = (receiver.ty != owner).then(|| self.declared_reference(receiver));
        // How the method takes the receiver it borrows.
        let inherent = !path.starts_with('<');
        let taken = if value {
            Some(V)
        } else if names.shared_methods.contains(path) {
            Some(S)
        } else if inherent {
            names
                .lookup_facts(ty)
                .into_iter()
                .find_map(|(facts, ty)| {
                    if facts.inherent.contains_key(&(String::new(), name.to_owned())) {
                        return Some(None);
                    }
                    facts.inherent.get(&(ty, name.to_owned())).copied()
                })
                .flatten()
        } else {
            (path.split(" as ").nth(1))
                .and_then(|rest| rest.rsplit_once(">::"))
                .and_then(|(interface, _)| self.declared_kind(methods::base(interface), name))
        };
        let steps = earlier_steps(reference, value, taken);
        if steps.is_empty() {
            return Ok(());
        }
        let what = if value {
            "takes its receiver as it is"
        } else {
            "borrows its receiver"
        };
        let own = format!("the method '{name}' of the crate {what}, and");
        let fits = |method: &Method, step: &Step| {
            method.kind.is_none_or(|kind| kind == step.1) && method.params.is_none_or(|n| n == params)
        };
        let scope = self.lookup_scope(name);
        if let Some(what) = &scope.unknown {
            return Err(format!(
                "{own} {what} may bring a trait into scope that has a method '{name}', which is then found before it"
            ));
        }
        if let Some((_, import)) = scope
            .foreign
            .iter()
            .find(|(method, _)| steps.iter().any(|s| fits(method, s)))
        {
            return Err(format!(
                "{own} the method '{name}' of the trait '{import}', which an import brings into scope, is found \
                 before it where the receiver's type implements the trait"
            ));
        }
        // The traits of the crate: those of the module, and those imported.
        for (interface, methods) in &names.lookup.traits {
            let Some(method) = methods.get(name) else { continue };
            let here = interface.rsplit_once("::").map_or("", |(module, _)| module) == self.module;
            if !(here || scope.local.contains(interface)) {
                continue;
            }
            let found = steps.iter().any(|step| {
                fits(method, step)
                    && names
                        .lookup
                        .implements(step.0, ty, |i| matches!(i, Interface::Local(p) if p == interface))
            });
            if found {
                return Err(format!(
                    "{own} the method '{name}' of the trait '{interface}' of the crate is found before it"
                ));
            }
        }
        // A trait that was not read is none of those. Where it is one of
        // this module, an impl that names it gives the type its methods.
        if !names.lookup.complete && steps.iter().any(|step| names.lookup.implements(step.0, ty, |_| false)) {
            return Err(format!(
                "{own} a trait of the crate that is not read may have a method '{name}', which is then found \
                 before it"
            ));
        }
        for (index, entry) in STANDARD.iter().enumerate() {
            let short = short(entry.item);
            for (_, kind, count) in entry.methods.iter().filter(|m| m.0 == name) {
                if usize::from(*count) != params
                    || !steps
                        .iter()
                        .any(|step| step.1 == *kind && names.holds(index, step.0, ty))
                {
                    continue;
                }
                let imported = scope.standard.contains(&index);
                match entry.prelude {
                    0 => {
                        return Err(format!(
                            "{own} `{short}::{name}` of the prelude is found before it where the receiver's type \
                             implements `{short}`"
                        ));
                    }
                    NEVER if imported => {
                        return Err(format!(
                            "{own} `{short}::{name}` of the standard library, which an import brings into scope, \
                             is found before it where the receiver's type implements `{short}`"
                        ));
                    }
                    NEVER => {}
                    since => match names.edition.krate {
                        _ if imported => {
                            return Err(format!(
                                "{own} `{short}::{name}` is found before it: `{short}` is in scope by an import, or \
                                 by the prelude from Rust {since} on"
                            ));
                        }
                        Some(year) if year >= since => {
                            return Err(format!(
                                "{own} `{short}::{name}` is found before it: `{short}` is in scope by an import, or \
                                 by the prelude from Rust {since} on"
                            ));
                        }
                        Some(_) => {}
                        None => {
                            return Err(format!(
                                "{own} `{short}::{name}` is found before it from Rust {since} on, where `{short}` is \
                                 in the prelude, {}",
                                cfg::Edition::untold_crate()
                            ));
                        }
                    },
                }
            }
        }
        Ok(())
    }
}
