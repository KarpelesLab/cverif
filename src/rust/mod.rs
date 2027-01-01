//! Rust source front end for bare-metal Thumb. Read the source directly, producing
//! the same typed expressions, control-flow graphs and coverage points as the C
//! front end. In particular no compiler output stands in for the source.

mod aliases;
mod asm;
mod associated;
mod atomic;
mod block_expr;
mod bounds;
mod bytes;
mod callback;
mod cfg;
mod char_result;
pub(crate) mod character;
mod closure;
mod cmp;
mod combinator;
mod constant;
mod conversion;
pub(crate) mod cstr;
mod deque;
mod derive;
mod destructure;
mod drops;
mod dynamic;
pub use cfg::Options;
mod expr;
pub(crate) mod files;
mod float;
mod future;
mod generic;
mod impls;
mod infer;
mod iterator;
mod labels;
mod layout;
mod lex;
mod lookup;
mod loops;
mod macros;
mod memory;
mod methods;
mod modules;
mod non_null;
pub(crate) mod nonzero;
pub(crate) mod number;
mod operators;
mod option;
mod order;
mod owned_length;
mod pattern;
mod pointer;
pub mod project;
mod standard;
mod statics;
mod stmt;
mod string;
pub(crate) mod symbols;
pub(crate) mod tagged;
mod types;
pub(crate) mod variant;
mod wide;

use crate::c::{ast::*, lex::Loc, lower, parse::Externs};
pub(crate) use generic::Instances;
use lex::Token;
pub(crate) use modules::Libraries;
use modules::Names;
use std::{collections::HashMap, sync::Arc};

/// Build choices needed by a proof of a Rust function, including callers
/// whose proof follows its body. Kept separate from the C build options.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Assumptions {
    pub unchecked: bool,
    pub panic_abort: bool,
    pub pin_drop: bool,
    pub pin_poll: bool,
    pub enum_values: bool,
    pub core_paths: bool,
    /// The crate takes `#[macro_use] extern crate alloc` for the standard
    /// alloc library, which leaves the macros of the prelude as they are.
    pub standard_alloc: bool,
    pub elided_allocation: bool,
    pub pair_abi: bool,
    pub poll_abi: bool,
    pub return_variant: Option<tagged::ReturnVariant>,
    pub unit_tag_abi: bool,
    pub bool_niche_abi: bool,
    pub integer_pair_abi: bool,
    pub float_pair_abi: bool,
    pub bool_pair_abi: bool,
    pub transparent_abi: bool,
    pub object_abi: bool,
    pub atomic_access: bool,
    pub wide_abi: bool,
    pub int128_abi: bool,
    pub float_abi: bool,
    pub float_minmax: bool,
    pub float_signum: bool,
    pub narrow_abi: bool,
    pub boolean_enum_abi: bool,
    pub char_values: bool,
    pub non_null_values: bool,
    pub non_null_dangling: bool,
    pub nonzero_values: bool,
    pub nonzero_option: bool,
    pub str_boundary: bool,
    pub str_continuations: bool,
    pub str_scalars: bool,
    pub cstr_ptr: bool,
    pub cstr_return: bool,
    pub native_abi: bool,
    pub track_caller: bool,
    pub slice_abi: bool,
    pub slice_return_abi: bool,
    pub slice_variant_abi: bool,
    pub thin_variant_abi: bool,
    pub fixed_borrow_extent: bool,
    pub slice_disjoint: bool,
    pub record_disjoint: bool,
    pub array_disjoint: bool,
    pub deque_capacity: bool,
    pub deque_push_len: bool,
    pub deque_slot: bool,
    pub deque_extend: bool,
    pub deque_borrow: bool,
    pub array_abi: bool,
    pub native_array_abi: bool,
    pub native_record_abi: bool,
    pub native_enum_abi: bool,
    pub native_tagged_abi: bool,
    pub c_enum_abi: bool,
    // A private generic definition with a single direct reference in
    // the expanded source. Its binary may use a specialized interface.
    pub private_generic: bool,
    // A checked body with an uninhabited result. This controls the type
    // of a direct call expression. The call still executes in full.
    nonreturning: bool,
    pub mangled: bool,
    pub method: bool,
}

type Result<T> = std::result::Result<T, String>;

/// Rust references to slices and str must fit in one allocation. Even a
/// 32-bit usize length cannot describe more than isize::MAX bytes.
pub(crate) fn slice_max_len(prog: &Program, ty: TypeId) -> Option<u32> {
    if cstr::view(prog, ty) {
        // The logical length excludes the byte occupied by the NUL.
        return Some(i32::MAX as u32 - 1);
    }
    (i32::MAX as u32).checked_div(slice_stride(prog, ty)?)
}

pub(crate) fn slice_stride(prog: &Program, ty: TypeId) -> Option<u32> {
    prog.size_of(memory::slice_elem(prog, ty)?).filter(|&stride| stride > 0)
}

/// The size covered by a thin reference input, including a reference
/// to an entire array. Raw pointers carry no such guarantee.
pub(crate) fn borrow_size(prog: &Program, ty: TypeId) -> Option<u32> {
    if !memory::is_ref(prog, ty) {
        return None;
    }
    prog.size_of(prog.pointee(ty)?)
}

/// Only actual Rust references carry this validity requirement.
pub(crate) fn fixed_borrow_size(prog: &Program, ty: TypeId) -> Option<u32> {
    memory::fixed(prog, prog.pointee(ty)?)?;
    borrow_size(prog, ty)
}

/// A nonempty fixed array of scalar numbers has no interior mutability.
pub(crate) fn numeric_array_borrow(prog: &Program, ty: TypeId) -> bool {
    memory::is_ref(prog, ty) && prog.pointee(ty).is_some_and(|t| memory::numeric_array(prog, t))
}

/// A borrow of a record containing a VecDeque.
pub(crate) fn deque_borrow(prog: &Program, ty: TypeId) -> bool {
    memory::is_ref(prog, ty) && prog.pointee(ty).is_some_and(|t| deque::holder(prog, t))
}

/// A byte slice, excluding strings with the same ABI.
pub(crate) fn byte_slice(prog: &Program, ty: TypeId) -> bool {
    memory::slice_elem(prog, ty) == Some(UCHAR) && !memory::is_str(prog, ty)
}

/// Only a fixed array of bytes, without interior mutability.
pub(crate) fn byte_array_borrow(prog: &Program, ty: TypeId) -> Option<u32> {
    let (elem, n) = memory::fixed(prog, prog.pointee(ty)?)?;
    (n != 0 && matches!(elem, UCHAR | SCHAR) && memory::is_ref(prog, ty)).then_some(n)
}

/// Native slice, str and CStr results pass both words in core registers.
pub(crate) fn native_slice_result(prog: &Program, fid: u32) -> bool {
    prog.rust.get(&fid).is_some_and(|a| a.slice_return_abi)
}

pub(crate) fn cstr_view(prog: &Program, ty: TypeId) -> bool {
    cstr::view(prog, option::payload(prog, ty).unwrap_or(ty))
}

/// A repr(transparent) wrapper has the ABI of its only field. Other
/// types retain their usual calling convention.
pub(crate) fn unwrap_transparent(prog: &Program, ty: TypeId) -> TypeId {
    prog.rust_transparent.get(&ty).copied().unwrap_or(ty)
}

/// Native Rust passes these aggregates in one integer word up to four
/// bytes (even for floats under AAPCS-VFP) or by private pointer above.
pub(crate) fn native_copy(prog: &Program, fid: u32, ty: TypeId) -> bool {
    prog.rust.get(&fid).is_some_and(|a| {
        a.native_array_abi && memory::fixed(prog, ty).is_some()
            || a.native_record_abi && tagged::copy_record(prog, ty)
            || a.native_enum_abi
                && prog
                    .rust_data_enums
                    .get(&ty)
                    .is_some_and(|layout| layout.pair.is_none())
    })
}

/// These native results use the type's own alignment and field layout.
pub(crate) fn native_result_layout(prog: &Program, fid: u32, ty: TypeId) -> bool {
    native_copy(prog, fid, ty)
        || tagged::native_scalar_pair(prog, fid, ty).is_some()
        || future::constructor_result(prog, ty)
}

/// Read a Rust source file from memory. See docs/rust.md for the supported subset.
pub fn parse_text(name: &str, src: &str) -> Result<Program> {
    crate::c::rust_text(name, src, &Default::default())
}

// A cursor is bounded by its item, block or argument list. Recovering from an
// unsupported body never resumes inside the body or consumes the next item.
type Cursor<'a> = Tokens<'a, 'a>;

#[derive(Clone, Copy)]
struct Tokens<'a, 's> {
    t: &'a [Token<'s>],
    file: u16,
    end: u32,
}

impl<'s> Tokens<'_, 's> {
    fn loc(&self) -> Loc {
        Loc {
            file: self.file,
            line: self.t.first().map_or(self.end, |t| t.line),
        }
    }

    fn peek(&self) -> &'s str {
        self.t.first().map_or("", |t| t.text)
    }

    fn next(&mut self) -> Result<&'s str> {
        let Some((t, rest)) = self.t.split_first() else {
            return Err("unexpected end of input".into());
        };
        self.t = rest;
        Ok(t.text)
    }

    fn eat(&mut self, s: &str) -> bool {
        if self.peek() != s {
            return false;
        }
        self.t = &self.t[1..];
        true
    }

    fn expect(&mut self, s: &str) -> Result<()> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(format!("expected '{s}', found '{}'", self.peek()))
        }
    }

    fn done(&self) -> Result<()> {
        if self.t.is_empty() {
            Ok(())
        } else {
            Err(format!("unexpected '{}'", self.peek()))
        }
    }

    /// Outer lint attributes only affect diagnostics. Do not consume
    /// conditional compilation, tool paths or custom attributes here.
    fn skip_lints(&mut self) -> Result<()> {
        while self.peek() == "#" {
            let mut scan = *self;
            scan.next()?;
            if scan.peek() != "[" {
                break;
            }
            let mut attr = scan.group("[")?;
            if !matches!(attr.peek(), "allow" | "warn" | "deny" | "forbid" | "expect") {
                break;
            }
            attr.next()?;
            attr.group("(")?;
            attr.done()?;
            *self = scan;
        }
        Ok(())
    }

    fn ident(&mut self) -> Result<&'s str> {
        let name = self.next()?;
        // Only a macro transcribed from another crate can produce this
        // path segment. The lexer always separates @ and $.
        if name.starts_with("@$") {
            return Ok(name);
        }
        if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') || name.contains(['"', '#', '\'']) {
            return Err(format!("expected a name, found '{name}'"));
        }
        Ok(name)
    }

    fn group(&mut self, open: &str) -> Result<Self> {
        self.expect(open)?;
        let mut stack = vec![open];
        for (i, tok) in self.t.iter().enumerate() {
            match tok.text {
                "(" | "[" | "{" => stack.push(tok.text),
                ")" | "]" | "}" => {
                    if !matches!(
                        (stack.pop(), tok.text),
                        (Some("("), ")") | (Some("["), "]") | (Some("{"), "}")
                    ) {
                        return Err(format!("mismatched '{}' on line {}", tok.text, tok.line));
                    }
                    if stack.is_empty() {
                        let part = Self {
                            t: &self.t[..i],
                            file: self.file,
                            end: tok.line,
                        };
                        self.t = &self.t[i + 1..];
                        return Ok(part);
                    }
                }
                _ => {}
            }
        }
        Err(format!("unclosed '{open}'"))
    }

    fn ty(&mut self, prog: &mut Program, names: &Names, module: &str) -> Result<TypeId> {
        if matches!(self.peek(), "fn" | "unsafe" | "extern") {
            return self.callback_type(prog, names, module);
        }
        let borrow = self.eat("&");
        self.ty_with_borrow(prog, names, module, borrow)
    }

    // The T in size_of_val::<T> is the type behind an implicit reference.
    // Parsing it as &T also permits dynamically sized [U] and str.
    fn ty_with_borrow(&mut self, prog: &mut Program, names: &Names, module: &str, borrow: bool) -> Result<TypeId> {
        let ptr = self.eat("*");
        if borrow && ptr {
            return Err("borrow of a raw pointer".into());
        }
        if borrow {
            if self.peek().starts_with('\'') {
                self.next()?;
            }
            self.eat("mut");
            if let Some(ty) = atomic::atomic_type(self, prog, names, module) {
                return Ok(memory::reference(prog, ty));
            }
            if self.eat("dyn") {
                return self.dyn_type(names, module);
            }
            if self.eat("str") {
                return Ok(memory::str_type(prog));
            }
        } else if ptr && !self.eat("const") {
            self.expect("mut")?;
        }
        let ty = if self.peek() == "[" {
            let mut array = self.group("[")?;
            let elem = if borrow && array.peek() == "[" {
                array.ty(prog, names, module)?
            } else if let Some(ty) = nonzero::optional(&mut array, prog, names, module, 0) {
                ty
            } else if let Some(ty) = aliases::read(&mut array, prog, names, module)? {
                ty
            } else {
                array.scalar_type(names, module)?
            };
            let scalar = prog.is_scalar(elem) || wide::is_wide(prog, elem);
            if borrow && array.t.is_empty() && (scalar || memory::numeric_array(prog, elem)) {
                return Ok(memory::slice_type(prog, elem));
            }
            if !scalar {
                if !names.types.is_struct(elem) || prog.size_of(elem) == Some(0) || array.peek() != ";" {
                    return Err("expected scalar or fixed-layout struct array elements".into());
                }
                names.types.require_layout(elem)?;
            }
            array.expect(";")?;
            let (len, _) = constant::length(prog, names, module, array)?;
            memory::array_type(prog, elem, len)?
        } else if let Some(ty) =
            nonzero::optional(self, prog, names, module, 0).or_else(|| non_null::word(self, prog, names, module, 0))
        {
            ty
        } else if let Some(ty) = aliases::read(self, prog, names, module)? {
            ty
        } else {
            self.scalar_type(names, module)?
        };
        if ptr {
            names.types.require_layout(ty)?;
        }
        if borrow {
            names.types.require_borrow(prog, ty)?;
            Ok(memory::reference(prog, ty))
        } else if ptr
            && ty != BOOL
            && (prog.is_scalar(ty)
                || names.types.has_struct_fields(ty)
                || wide::is_wide(prog, ty)
                || memory::numeric_array(prog, ty))
        {
            Ok(prog.ptr_to(ty))
        } else if ptr {
            Err("unsupported raw pointer target".into())
        } else {
            Ok(ty)
        }
    }

    /// A single optional type argument, including nested NonZero words.
    /// For a layout query on &T, return the reference type expected at
    /// the call site, unless T is omitted or explicitly inferred with _.
    fn type_argument(
        &mut self,
        prog: &mut Program,
        names: &Names,
        module: &str,
        borrow: bool,
    ) -> Result<Option<TypeId>> {
        if !self.eat("<") {
            return Ok(None);
        }
        if !names.types.aliases.is_empty()
            && let Some(ty) = aliases::outer_type(self, prog, names, module)?
        {
            if borrow {
                names.types.require_borrow(prog, ty)?;
                return Ok(Some(memory::reference(prog, ty)));
            }
            return Ok(Some(ty));
        }
        if let Some(ty) = nonzero::optional(self, prog, names, module, 1)
            .or_else(|| nonzero::word(self, names, module, 1))
            .or_else(|| non_null::word(self, prog, names, module, 1))
        {
            return Ok(Some(if borrow { memory::reference(prog, ty) } else { ty }));
        }
        let ty = if borrow && self.eat("_") {
            None
        } else if borrow {
            Some(self.ty_with_borrow(prog, names, module, true)?)
        } else if self.peek() == "(" {
            self.group("(")?.done()?;
            Some(VOID)
        } else {
            Some(self.ty(prog, names, module)?)
        };
        self.eat(",");
        self.expect(">")?;
        Ok(ty)
    }

    fn scalar_type(&mut self, names: &Names, module: &str) -> Result<TypeId> {
        if self.peek() == "<" {
            let path = self.qualified_item(names, module, associated::Kind::Type)?;
            return names
                .scalar_type(&path)?
                .ok_or_else(|| format!("unknown Rust associated type '{path}'"));
        }
        let mut name = self.ident()?.to_owned();
        while self.eat("::") {
            name.push_str("::");
            name.push_str(self.ident()?);
        }
        if let Some(ty) = primitive(&name).or_else(|| names.types.wide_type(&name)) {
            return Ok(ty);
        }
        let mut path = names.resolve(module, &name)?;
        if self.peek() == "<" || names.types.aliases.contains_key(&path) {
            if names.standard_item(&path) == Some("num::NonZero") {
                return nonzero::generic(self, names, module, 0);
            }
            path = impls::concrete_path(self, names, module, &path)?;
        }
        let path = names.associated_path(module, &name, path, associated::Kind::Type)?;
        names
            .scalar_type(&path)?
            .ok_or_else(|| format!("unsupported Rust type '{name}'"))
    }
}

impl<'a> Cursor<'a> {
    fn local_name(&self) -> &'a str {
        self.t.first().map_or("", Token::local_name)
    }

    fn binding_name(&mut self) -> Result<&'a str> {
        let local = self.local_name();
        self.ident()?;
        Ok(local)
    }

    fn new(t: &'a [Token<'a>], file: u16) -> Self {
        Self {
            t,
            file,
            end: t.last().map_or(1, |t| t.line),
        }
    }

    fn attributes(&mut self, module: &str, name: &mut String) -> Result<Export<'a>> {
        self.attributes_with(module, name, None)
    }

    /// The same with the build options, which a refusal for a condition
    /// that is not decided is worded with.
    fn attributes_with(&mut self, module: &str, name: &mut String, opts: Option<&Options>) -> Result<Export<'a>> {
        let mut export = Export::default();
        while self.eat("#") {
            let inner = self.eat("!");
            let attr = self.group("[")?;
            if inner && !module.is_empty() && attr.peek() == "crate_name" {
                return Err("crate name inside a module".into());
            }
            export.attribute(attr, inner, name, opts)?;
        }
        // The attribute registers a static as the allocator and leaves the
        // static itself as written. On any other item it is not this one.
        if export.allocator {
            let mut item = *self;
            if item.eat("pub") && item.peek() == "(" {
                item.group("(")?;
            }
            if item.peek() != "static" {
                return Err("unexpanded Rust attribute 'global_allocator'".into());
            }
        }
        Ok(export)
    }
}

impl Tokens<'_, '_> {
    /// Whether the braces that start here stand in a list of generic
    /// arguments, as the const argument of `Array<{ N + 1 }>` does: a `,`
    /// or the `>` that closes the list follows them. The body of an item
    /// is followed by neither, so these braces belong to its header.
    fn generic_argument(&self) -> bool {
        let mut after = *self;
        after.group("{").is_ok() && matches!(after.peek(), "," | ">" | ">>" | ">=" | ">>=")
    }

    fn item(&mut self) -> Result<(Self, Option<Self>)> {
        let before = *self;
        // A block in an initializer or a type alias's const argument
        // belongs to the expression. Only a semicolon ends the item.
        // During macro expansion the visibility is still part of the item.
        let mut head = before;
        if head.eat("pub") && head.peek() == "(" {
            head.group("(")?;
        }
        let initializer = matches!(head.peek(), "static" | "type")
            || head.peek() == "const" && head.t.get(2).is_some_and(|t| t.text == ":");
        // Skip an entire balanced item, including unsupported impls, macro
        // definitions and modules. Never look for exports inside their tokens.
        let body = loop {
            match self.peek() {
                ";" => {
                    self.next()?;
                    break None;
                }
                "{" if initializer || self.generic_argument() => {
                    self.group("{")?;
                }
                "{" => break Some(self.group("{")?),
                g @ ("(" | "[") => {
                    self.group(g)?;
                }
                "}" | ")" | "]" | "" => return Err(format!("incomplete Rust item on line {}", self.loc().line)),
                _ => {
                    self.next()?;
                }
            }
        };
        let mut head = before;
        let len = before.t.len() - self.t.len() - body.map_or(1, |b| b.t.len() + 2);
        head.t = &before.t[..len];
        Ok((head, body))
    }
}

fn primitive_name(name: &str) -> bool {
    matches!(name, "str" | "i128" | "u128") || primitive(name).is_some()
}

fn primitive(name: &str) -> Option<TypeId> {
    Some(match name {
        "bool" => BOOL,
        "char" => RUST_CHAR,
        "f32" => FLOAT,
        "f64" => DOUBLE,
        "u8" => UCHAR,
        "i8" => SCHAR,
        "u16" => USHORT,
        "i16" => SHORT,
        "u32" | "usize" => UINT,
        "i32" | "isize" => INT,
        "u64" => ULLONG,
        "i64" => LLONG,
        _ => return None,
    })
}

struct Item<'a> {
    bindings: impls::Bindings<'a>,
    trait_default: bool,
    owner: Option<TypeId>,
    interface: Option<String>,
    module: String,
    name: &'a str,
    id: u32,
    // Use the declaration visible in this file at each call site, even
    // when a different file supplied a definition first.
    ty: Arc<FuncType>,
    body: Option<Cursor<'a>>,
}

fn declaration(name: Arc<str>, loc: Loc) -> Func {
    let empty = FuncType {
        ret: VOID,
        params: vec![],
        proto: true,
        variadic: false,
        nonsecure: false,
    };
    Func::declaration(name, Arc::new(empty), false, false, loc)
}

#[derive(Default)]
struct Signature {
    borrows: Vec<(usize, bool)>,
    nonreturning: bool,
}

impl Signature {
    // Contexts that cannot check the body for divergence must not
    // mistake an uninhabited result for a unit result.
    fn returning(self) -> Result<()> {
        if self.nonreturning {
            return Err("unsupported Rust uninhabited result in this context".into());
        }
        Ok(())
    }
}

fn signature(
    prog: &mut Program,
    f: &mut Func,
    head: &mut Cursor<'_>,
    c_abi: bool,
    names: &Names,
    module: &str,
) -> Result<Signature> {
    let mut args = head.group("(")?;
    let mut params = Vec::new();
    let mut borrows = Vec::new();
    while !args.t.is_empty() {
        let borrow = args.eat("&");
        if borrow && args.peek().starts_with('\'') {
            args.next()?;
        }
        let mutable = args.eat("mut");
        let name = args.binding_name()?;
        let ty = if macros::spelling(name) == "self" && params.is_empty() && args.peek() != ":" {
            let owner = names.current_impl.ok_or("self outside an impl")?;
            if borrow {
                names.types.require_borrow(prog, owner)?;
                if mutable && deque::holder(prog, owner) {
                    borrows.push((0, true));
                }
                memory::reference(prog, owner)
            } else {
                owner
            }
        } else {
            if borrow {
                return Err("unsupported Rust parameter pattern".into());
            }
            args.expect(":")?;
            let mut spelling = args;
            let ty = if !c_abi && future::context_ref(&mut args, names, module) {
                names.types.context_ref
            } else {
                tagged::signature_type(&mut args, prog, names, module, c_abi)?
            };
            spelling.t = &spelling.t[..spelling.t.len() - args.t.len()];
            if let Some(mutable) = memory::input_borrow(prog, names, module, ty, spelling) {
                borrows.push((params.len(), mutable));
            }
            ty
        };
        params.push(ty);
        f.locals.push(Local { name: name.into(), ty });
        if !args.eat(",") {
            args.done()?;
        }
    }
    let mut nonreturning = false;
    let ret = if head.eat("->") {
        if head.peek() == "(" && head.t.get(1).is_some_and(|t| t.text == ")") {
            head.group("(")?.done()?;
            VOID
        } else if head.eat("!") || head.marker_type(names, module).is_some() {
            // No result crosses the ABI. Keep the source distinction
            // from () until the body and its calls have been checked.
            nonreturning = true;
            VOID
        } else {
            tagged::signature_type(head, prog, names, module, c_abi)?
        }
    } else {
        VOID
    };
    for &ty in params.iter().chain([&ret]) {
        if let Some((_, count)) = memory::fixed(prog, ty)
            && (count == 0 || count > memory::MAX_ELEMENTS)
        {
            return Err("unsupported Rust array size".into());
        }
    }
    if dynamic::is_object(prog, ret) || (c_abi && params.iter().any(|&ty| dynamic::is_object(prog, ty))) {
        return Err("unsupported Rust trait object calling convention".into());
    }
    if c_abi && memory::slice_elem(prog, ret).is_some() {
        return Err("returning a Rust slice through the C ABI".into());
    }
    for &ty in params.iter().chain([&ret]) {
        if drops::needs_drop(prog, names, ty) {
            return Err("Rust Drop type passed by value".into());
        }
        if memory::fixed(prog, ty).is_some_and(|(elem, _)| names.types.is_struct(elem)) {
            return Err("Rust array of structs passed by value".into());
        }
        if c_abi && cstr_view(prog, ty) {
            return Err("passing a Rust CStr through the C ABI".into());
        }
        if c_abi
            && (types::is_tuple(prog, ty)
                || prog.rust_results.contains_key(&ty)
                || prog.rust_polls.contains_key(&ty)
                || option::payload(prog, ty).is_some() && !nonzero::niche(prog, ty) && !non_null::niche(prog, ty))
        {
            return Err("passing a Rust tuple or variant through the C ABI".into());
        }
        if c_abi && non_null::slice_pointer(prog, ty).is_some() {
            return Err("passing a NonNull slice through the C ABI".into());
        }
        if c_abi && wide::is_wide(prog, ty) {
            return Err("128-bit integer passed by value across the Rust C ABI".into());
        }
        names.types.require_layout(ty)?;
        if names.types.variant_count.contains_key(&ty) && !prog.rust_data_enums.contains_key(&ty) {
            return Err("unsupported Rust data enum calling convention".into());
        }
        if names.types.has_struct_fields(ty) && prog.size_of(ty) == Some(0) {
            return Err("passing a zero-sized Rust struct by value".into());
        }
        if names.types.modified_layout.contains(&ty) {
            return Err("passing a packed or explicitly aligned Rust record by value".into());
        }
        if let Some(&field) = prog.rust_transparent.get(&ty) {
            if !expr::integer(field) && !matches!(field, BOOL | FLOAT | DOUBLE) {
                return Err("unsupported transparent Rust wrapper field".into());
            }
            continue;
        }
        if !c_abi
            && names.types.has_struct_fields(ty)
            && tagged::scalar_pair(prog, ty).is_none()
            && !tagged::copy_record(prog, ty)
        {
            return Err("native Rust aggregate calling convention".into());
        }
    }
    // Native integer arguments and results narrower than a word
    // carry only their low bits. The verifier handles bool separately.
    // Native f32 and f64 use the image's base or VFP calling convention.
    if !c_abi
        && params
            .iter()
            .chain([&ret])
            .any(|&t| t != VOID && !prog.is_arith(t) && prog.bits(t) != 32)
    {
        return Err("unsupported native Rust scalar calling convention".into());
    }
    f.nparams = params.len();
    f.ty = Arc::new(FuncType {
        ret,
        params,
        proto: true,
        variadic: false,
        nonsecure: false,
    });
    Ok(Signature { borrows, nonreturning })
}

/// Match the exact export spelling. Attributes that may select or rewrite the
/// item (including cfg and procedural macros) preclude a verdict on that body.
#[derive(Default)]
struct Export<'a> {
    private: bool,
    derives: Vec<String>,
    derived_body: Option<derive::GeneratedBody>,
    naked: bool,
    track_caller: bool,
    test: bool,
    // The item is the program's allocator. Only a static can be one.
    allocator: bool,
    repr: Option<&'a str>,
    repr_c_tag: bool,
    repr_align: Option<types::ReprAlign>,
    symbol: Option<&'a str>,
    unsupported: Option<String>,
    // Conditional items may not exist in this build. Panic handlers
    // have a special linker identity instead of their source path.
    skip_native: bool,
    path: Option<&'a str>,
    // The condition of a `#[cfg]` that the build options do not decide.
    condition: Option<Cursor<'a>>,
}

fn symbol_name<'a>(attr: &mut Cursor<'a>) -> Result<&'a str> {
    attr.expect("=")?;
    attr.next()?
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        // Some crates deliberately export a diagnostic sentence so the
        // linker names the problem if two versions occur in one image.
        .filter(|s| !s.trim().is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.$:- ".contains(&b)))
        .ok_or_else(|| "unsupported Rust symbol name".into())
}

impl<'a> Export<'a> {
    /// What leaves the item out of the crate that is read, where an
    /// attribute does: a condition that is not decided, with what decides
    /// it, or the attribute.
    fn left_out(&self, opts: &Options) -> Option<String> {
        match (self.undecided(opts), &self.unsupported) {
            (Some(condition), Some(_)) => Some(condition),
            (_, Some(why)) => Some(why.clone()),
            (_, None) => self.symbol.map(|_| "unsupported export attribute".into()),
        }
    }

    /// The condition among the attributes that the build options do not
    /// decide, with what decides it, for a refusal that it causes.
    fn undecided(&self, opts: &Options) -> Option<String> {
        self.condition.map(|condition| cfg::remedy(condition, opts))
    }

    fn representation(&mut self, mut args: Cursor<'a>) -> Result<()> {
        loop {
            let hint = args.next()?;
            if matches!(hint, "align" | "packed") {
                let n = if hint == "packed" && args.peek() != "(" {
                    1
                } else {
                    let mut value = args.group("(")?;
                    let n = value
                        .next()?
                        .replace('_', "")
                        .parse::<u32>()
                        .map_err(|_| "bad alignment")?;
                    value.done()?;
                    if !n.is_power_of_two() || n > 1 << 29 {
                        return Err("invalid Rust alignment".into());
                    }
                    n
                };
                let alignment = if hint == "packed" {
                    types::ReprAlign::Packed(n)
                } else {
                    types::ReprAlign::Aligned(n)
                };
                if self.repr_align.replace(alignment).is_some() {
                    return Err("multiple Rust alignment modifiers".into());
                }
            } else if let Some(previous) = self.repr.replace(hint) {
                let integer = match (previous, hint) {
                    ("C", int) | (int, "C") if !self.repr_c_tag && types::enum_repr(int).is_some() => int,
                    _ => return Err("multiple Rust representations".into()),
                };
                self.repr = Some(integer);
                self.repr_c_tag = true;
            }
            if !args.eat(",") || args.t.is_empty() {
                return args.done();
            }
        }
    }

    fn attribute(
        &mut self,
        mut attr: Cursor<'a>,
        inner: bool,
        krate: &mut String,
        opts: Option<&Options>,
    ) -> Result<()> {
        if attr.eat("unsafe") {
            let wrapped = attr.group("(")?;
            attr.done()?;
            attr = wrapped;
        }
        let key = attr.next()?;
        if key == "rustfmt" && attr.eat("::") {
            attr.expect("skip")?;
            return attr.done();
        }
        // The attributes of this tool namespace are hints for the messages
        // of the compiler, whatever their name and arguments: one it does
        // not know is ignored. That the name is the tool's is checked once
        // the crate is read.
        if key == "diagnostic" && attr.eat("::") {
            return Ok(());
        }
        // What a refusal says of a name that the build has a crate of
        // procedural macros under.
        let procedural = |refusal: String, root: Option<&str>, derive: bool| match root
            .zip(opts)
            .and_then(|(root, opts)| macros::procedural(opts, root))
        {
            Some(why) => format!("{refusal}: {why}"),
            None if derive => format!("{refusal}{}", opts.map(Options::expansion_hint).unwrap_or_default()),
            None => refusal,
        };
        if attr.peek() == "::" {
            return Err(procedural(
                format!("unsupported attribute path '{key}::...'"),
                Some(key),
                false,
            ));
        }
        match key {
            "no_mangle" | "export_name" if !inner => {
                if self.symbol.is_some() {
                    return Err("multiple export attributes".into());
                }
                self.symbol = Some(if key == "no_mangle" {
                    ""
                } else {
                    symbol_name(&mut attr)?
                });
                attr.done()?;
            }
            "path" if !inner => {
                attr.expect("=")?;
                let literal = attr.next()?;
                let path = literal
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .filter(|s| !s.is_empty() && !s.contains('\\'))
                    .ok_or("expected a literal Rust module path")?;
                if self.path.replace(path).is_some() {
                    return Err("duplicate Rust path attribute".into());
                }
                attr.done()?;
            }
            "crate_name" if inner => {
                attr.expect("=")?;
                let name = attr
                    .next()?
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
                    .ok_or("unsupported Rust crate name")?;
                attr.done()?;
                // An instance label distinguishes packages in reports.
                // Only the crate name passed to rustc can match this attribute.
                if opts.and_then(|o| o.crate_name.as_deref()).is_some_and(|n| n != name) {
                    return Err("configured crate name differs from #![crate_name]".into());
                }
                *krate = name.to_string();
            }
            "no_std" | "no_main" if inner => {}
            // A gate of rustdoc changes nothing that is compiled.
            "feature" if inner && attr.group("(").is_ok_and(cfg::documentation_gates) => {}
            "inline" | "cold" | "must_use" | "allow" | "expect" | "deny" | "warn" | "forbid" | "doc"
            | "link_section" | "used" | "deprecated" => {}
            // What is left of a `cfg_attr` is one whose condition is not
            // decided: with it the item has an attribute, without it none.
            // Where each attribute it could add is one that nothing is
            // read from, the item reads the same both ways.
            "cfg_attr" => {
                let args = attr.group("(").ok();
                if args.is_some_and(|args| cfg::adds_nothing(args, inner, 0)) {
                    return attr.done();
                }
                let what = if inner {
                    "unsupported Rust file"
                } else {
                    "unexpanded Rust"
                };
                return Err(match args {
                    Some(args) => format!("{what} attribute 'cfg_attr': {}", cfg::remedy_attr(args, opts)),
                    None => format!("{what} attribute 'cfg_attr'"),
                });
            }
            _ if inner => return Err(format!("unsupported Rust file attribute '{key}'")),
            // Built-in attributes that say how the test harness runs a
            // test. They change nothing in the function they stand on,
            // and no import can take their names: rustc rejects one.
            "should_panic" | "ignore" => {}
            "naked" => {
                attr.done()?;
                if std::mem::replace(&mut self.naked, true) {
                    return Err("duplicate Rust naked attribute".into());
                }
            }
            "non_exhaustive" | "automatically_derived" => attr.done()?,
            "coverage" => {
                let mut mode = attr.group("(")?;
                mode.expect("off")?;
                mode.done()?;
                attr.done()?;
            }
            "repr" => {
                let args = attr.group("(")?;
                attr.done()?;
                if let Err(why) = self.representation(args) {
                    self.unsupported = Some(why);
                }
            }
            "derive" => {
                let mut args = attr.group("(")?;
                attr.done()?;
                while !args.t.is_empty() {
                    let absolute = args.eat("::");
                    let mut name = args.ident()?;
                    let mut path = if absolute { format!("::{name}") } else { name.to_owned() };
                    while args.eat("::") {
                        name = args.ident()?;
                        path = modules::join(&path, name);
                    }
                    let root = path.trim_start_matches("::").split_once("::").map(|(root, _)| root);
                    if absolute && !matches!(root, Some("core" | "std")) || !derive::builtin(name) {
                        return Err(procedural(format!("unexpanded Rust derive '{path}'"), root, true));
                    }
                    self.derives.push(path);
                    if !args.eat(",") {
                        args.done()?;
                    }
                }
            }
            "track_caller" => {
                attr.done()?;
                self.track_caller = true;
            }
            "global_allocator" => {
                attr.done()?;
                if std::mem::replace(&mut self.allocator, true) {
                    return Err("duplicate Rust global_allocator attribute".into());
                }
            }
            "cfg" | "target_feature" | "test" | "panic_handler" | "rustfmt" => {
                if key == "cfg" && self.condition.is_none() {
                    self.condition = attr.group("(").ok();
                }
                self.test |= key == "test" && !inner && attr.t.is_empty();
                self.skip_native |= matches!(key, "cfg" | "test" | "panic_handler");
                self.unsupported = Some(format!("unsupported attribute '{key}'"));
            }
            _ => return Err(format!("unexpanded Rust attribute '{key}'")),
        }
        Ok(())
    }
}

/// Read direct C imports. Stop at an unfamiliar declaration instead of
/// searching for more names inside it. Calls to unread names stay unsupported.
fn imports<'a>(
    prog: &mut Program,
    externs: &mut Externs,
    module: &str,
    mut block: Cursor<'a>,
    names: &mut Names,
    out: &mut Vec<Item<'a>>,
) -> Result<()> {
    while !block.t.is_empty() {
        let mut link = None;
        if block.eat("#") {
            let mut attr = block.group("[")?;
            if !attr.eat("link_name") {
                break;
            }
            link = Some(symbol_name(&mut attr)?);
            attr.done()?;
        }
        if block.eat("pub") && block.peek() == "(" {
            block.group("(")?;
        }
        if !block.eat("safe") {
            block.eat("unsafe");
        }
        let loc = block.loc();
        if block.eat("static") {
            let (declaration, body) = block.item()?;
            if body.is_some() {
                break;
            }
            statics::external(prog, externs, names, module, link, declaration)?;
            continue;
        }
        if !block.eat("fn") {
            break;
        }
        let name = block.ident()?;
        let mut f = declaration(link.unwrap_or(name).into(), loc);
        if signature(prog, &mut f, &mut block, true, names, module)
            .and_then(Signature::returning)
            .is_err()
            || !block.eat(";")
        {
            break;
        }
        if f.ty.params.iter().any(|&t| memory::slice_elem(prog, t).is_some()) {
            // There is no portable C declaration of a Rust fat pointer.
            continue;
        }
        if f.ty.params.iter().chain([&f.ty.ret]).any(|t| {
            prog.rust_transparent.contains_key(t) || nonzero::base(*t).is_some() || prog.rust_non_null.contains_key(t)
        }) {
            // Opaque calls do not model transparent scalar wrappers
            // or require an imported result to be nonzero.
            continue;
        }
        let ty = f.ty.clone();
        let id = externs.function(prog, f)?;
        out.push(Item {
            bindings: vec![],
            trait_default: false,
            owner: None,
            interface: None,
            module: module.to_owned(),
            name,
            id,
            ty,
            body: None,
        });
    }
    Ok(())
}

struct Decl<'a> {
    bindings: impls::Bindings<'a>,
    trait_default: bool,
    owner: Option<TypeId>,
    interface: Option<String>,
    module: String,
    head: Cursor<'a>,
    body: Option<Cursor<'a>>,
    loc: Loc,
    export: Export<'a>,
}

struct Crate<'a> {
    derived_bodies: HashMap<u32, derive::GeneratedBody>,
    async_fns: HashMap<String, future::Definition<'a>>,
    poll_methods: HashMap<TypeId, future::custom::Implementation<'a>>,
    templates: generic::Templates<'a>,
    decls: Vec<Decl<'a>>,
    name: String,
    names: Names,
    items: Vec<Item<'a>>,
    external: HashMap<&'a str, Cursor<'a>>,
    // Every item of a module as it stands after expansion, with its
    // module: checked for macros left in it once the imports are known.
    // The number is the depth of grouping from which the text is that of
    // a block: one for an item with its head, none for the text of a
    // module that is not read, which comes with what leaves it out.
    expanded: Vec<(String, &'a [Token<'a>], usize, Option<String>)>,
    opts: &'a Options,
    // Modules declared under an attribute that leaves them out, whose
    // file was looked for where rustc looks for it and is not there.
    absent: std::collections::HashSet<&'a str>,
}

/// Whether an impl follows the `impl` that stands first in a group of
/// parentheses, as a macro used for a statement leaves it, and not the
/// type `impl Trait`: its body is a group of braces that no `,` or `>`
/// follows. Braces before those hold a const argument of the header.
fn impl_item(rest: &[Token<'_>]) -> bool {
    let mut depth = 0usize;
    let mut body = None;
    for (i, token) in rest.iter().enumerate() {
        match token.text {
            "{" if depth == 0 && body.is_none() => {
                body = Some(i);
                depth = 1;
            }
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                let Some(inner) = depth.checked_sub(1) else {
                    return false;
                };
                depth = inner;
                if depth == 0 && body.take().is_some() {
                    let after = rest.get(i + 1).map_or("", |t| t.text);
                    if !matches!(after, "," | ">" | ">>" | ">=" | ">>=") {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

/// The index after the `>` that closes the list of generics at `start`.
fn after_generics(tokens: &[Token<'_>], start: usize) -> Option<usize> {
    let (mut angles, mut groups) = (0usize, 0usize);
    for (i, token) in tokens.iter().enumerate().skip(start) {
        match token.text {
            "(" | "[" | "{" => groups += 1,
            ")" | "]" | "}" => groups = groups.checked_sub(1)?,
            _ if groups > 0 => {}
            "<" => angles += 1,
            "<<" => angles += 2,
            ">" => angles = angles.checked_sub(1)?,
            ">>" => angles = angles.checked_sub(2)?,
            _ => {}
        }
        if angles == 0 && groups == 0 {
            return Some(i + 1);
        }
    }
    None
}

/// Whether the impl at `at` is for a struct, an enum or a union that the
/// group opened at `open` declares itself. Such a type has no name
/// outside the block, and every item of a block is in scope in all of
/// it: the impl is for that type and reaches nothing else in the crate.
fn owner_in_block(item: &[Token<'_>], open: usize, at: usize) -> bool {
    let name = |token: &Token<'_>| -> String { token.text.strip_prefix("r#").unwrap_or(token.text).to_owned() };
    let mut declared = std::collections::HashSet::new();
    let mut depth = 0usize;
    for (i, token) in item.iter().enumerate().skip(open + 1) {
        match token.text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => match depth.checked_sub(1) {
                Some(inner) => depth = inner,
                None => break,
            },
            "struct" | "enum" | "union" if depth == 0 => {
                if let Some(next) = item.get(i + 1) {
                    declared.insert(name(next));
                }
            }
            _ => {}
        }
    }
    // The type the impl is for: after the `for` of a trait impl, which no
    // `<` follows, or after the generics of an inherent one.
    let mut owner = at + 1;
    if item.get(owner).is_some_and(|t| t.text == "<") {
        let Some(after) = after_generics(item, owner) else {
            return false;
        };
        owner = after;
    }
    let mut depth = 0usize;
    for (i, token) in item.iter().enumerate().skip(at + 1) {
        match token.text {
            "{" if depth == 0 => break,
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => match depth.checked_sub(1) {
                Some(inner) => depth = inner,
                None => return false,
            },
            "for" if depth == 0 && item.get(i + 1).is_some_and(|t| t.text != "<") => {
                owner = i + 1;
                break;
            }
            _ => {}
        }
    }
    item.get(owner).is_some_and(|t| declared.contains(&name(t)))
        && item
            .get(owner + 1)
            .is_some_and(|t| matches!(t.text, "{" | "<" | "where"))
}

/// A compile-time bound assertion at the start of a block, e.g.
/// `trait Check: Sync {} impl Check for Waker {}`. The trait belongs to
/// this block, even if the type does not. Neither item adds any methods.
/// Require the declaration to be unconditional and the impl to name it
/// directly, so a cfg or a qualified path cannot select another trait.
fn local_marker(item: &[Token<'_>], open: usize, at: usize) -> bool {
    let mut decl = Cursor::new(&item[open..at], 0);
    if !decl.eat("{") || decl.skip_lints().is_err() || !decl.eat("trait") {
        return false;
    }
    let Ok(name) = decl.ident() else { return false };
    if decl.eat(":") {
        loop {
            if decl.ident().is_err() {
                return false;
            }
            if !decl.eat("+") {
                break;
            }
        }
    }
    let mut implementation = Cursor::new(&item[at + 1..], 0);
    decl.t.iter().map(|t| t.text).eq(["{", "}"])
        && implementation.eat(name)
        && implementation.eat("for")
        && implementation.ident().is_ok()
        && implementation.eat("{")
        && implementation.eat("}")
}

/// The line of an impl that stands in a block: the body of a function,
/// the initializer of a constant, the length of an array. rustc gives it
/// the reach of an impl of the module, so it can add a destructor to a
/// type of the crate or a method that comes before a trait's. It is read
/// with the block or not at all, and nothing can stand for it. An impl
/// for a type or marker trait that the same block declares is local.
fn impl_in_block(item: &[Token<'_>]) -> Option<u32> {
    let mut open = Vec::new();
    for (i, token) in item.iter().enumerate() {
        match token.text {
            "(" | "[" | "{" => open.push(i),
            ")" | "]" | "}" => {
                open.pop();
            }
            "impl" => {
                let Some(&group) = open.last() else { continue };
                let before = item[..i].iter().rev().find(|t| !matches!(t.text, "unsafe" | "default"));
                let found = match before.map_or("", |t| t.text) {
                    "{" | "}" | ";" | "]" => true,
                    "(" => impl_item(&item[i + 1..]),
                    _ => false,
                };
                if found && !local_marker(item, group, i) && !owner_in_block(item, group, i) {
                    return Some(token.line);
                }
            }
            _ => {}
        }
    }
    None
}

fn anonymous_unit(mut head: Cursor<'_>) -> Option<Cursor<'_>> {
    for token in ["const", "_", ":", "(", ")", "="] {
        if !head.eat(token) {
            return None;
        }
    }
    let body = head.group("{").ok()?;
    head.done().ok()?;
    Some(body)
}

/// An anonymous unit constant can group several impls under one cfg.
/// Only if the entire block consists of impls can we read them in the
/// enclosing module: a local declaration or import could change the
/// meaning of names even in an impl that comes before it.
fn grouped_impls(mut scan: Cursor<'_>) -> bool {
    while !scan.t.is_empty() {
        if scan.skip_lints().is_err() {
            return false;
        }
        scan.eat("unsafe");
        if scan.peek() != "impl" || !matches!(scan.item(), Ok((_, Some(_)))) {
            return false;
        }
    }
    true
}

/// A constant can hide a unit struct, giving the outside world access
/// only through an associated type. Reserve each such impl but leave its
/// projection unresolved: another constant or the module can have an
/// entirely different type of the same name.
fn hidden_projections(mut scan: Cursor<'_>) -> Option<Vec<Cursor<'_>>> {
    scan.eat("pub");
    if !scan.eat("struct") {
        return None;
    }
    let local = scan.ident().ok()?;
    let is_local = |name: &str| name.trim_start_matches("r#") == local.trim_start_matches("r#");
    scan.expect(";").ok()?;
    let mut projections = Vec::new();
    while !scan.t.is_empty() {
        let mut item = scan;
        let (mut head, body) = scan.item().ok()?;
        item.t = &item.t[..item.t.len() - scan.t.len()];
        head.expect("impl").ok()?;
        let mut body = body?;
        // Methods on the local type stay in the block. Check that
        // no generic parameter redeclares its name, and that no method
        // body in turn adds an impl for a type outside the block.
        if let [prefix @ .., keyword, owner] = head.t
            && keyword.text == "for"
            && is_local(owner.text)
        {
            if prefix.iter().any(|t| is_local(t.text)) || impl_in_block(item.t).is_some() {
                return None;
            }
            continue;
        }
        if is_local(head.ident().ok()?) {
            return None;
        }
        head.expect("for").ok()?;
        head.ident().ok()?;
        head.done().ok()?;
        body.expect("type").ok()?;
        body.ident().ok()?;
        body.expect("=").ok()?;
        body.expect(local).ok()?;
        body.expect(";").ok()?;
        body.done().ok()?;
        projections.push(item);
    }
    (!projections.is_empty()).then_some(projections)
}

/// The expression expander puts parentheses around a macro's output,
/// including a macro that emitted items in a constant initializer.
/// Read only complete, braced items. Never descend into a nested block
/// as though its items belonged to this scope.
fn scoped_items(mut src: Cursor<'_>) -> Option<Vec<Cursor<'_>>> {
    let mut groups = Vec::new();
    let mut items = Vec::new();
    loop {
        if src.t.is_empty() {
            let Some(outer) = groups.pop() else { return Some(items) };
            src = outer;
            continue;
        }
        if src.peek() == "(" {
            if groups.len() >= 40 {
                return None;
            }
            let group = src.group("(").ok()?;
            groups.push(src);
            src = group;
            continue;
        }
        loop {
            src.skip_lints().ok()?;
            if !src.eat("#") {
                break;
            }
            let attr = src.group("[").ok()?;
            if attr.t.iter().map(|t| t.text).ne(["doc", "(", "hidden", ")"])
                && attr.t.iter().map(|t| t.text).ne(["inline"])
            {
                return None;
            }
        }
        if src.eat("pub") && src.peek() == "(" {
            src.group("(").ok()?;
        }
        let mut item = src;
        src.item().ok()?.1?;
        item.t = &item.t[..item.t.len() - src.t.len()];
        // A method or helper can itself add an impl to the crate, and
        // a const argument in a header can do so too.
        if item.t.iter().skip(1).any(|t| t.text == "impl") {
            return None;
        }
        items.push(item);
    }
}

/// Some projection macros introduce helper structs, functions and
/// compile-time assertions alongside impls on the enclosing type. Their
/// names stay local. An inherent method, on the other hand, can hide a
/// trait method anywhere in the crate. Record its signature for lookup
/// but never interpret the body outside the scope of the helpers.
fn scoped_impls(block: Cursor<'_>) -> Option<Vec<(Cursor<'_>, Cursor<'_>)>> {
    let mut local = std::collections::HashSet::new();
    let mut markers = std::collections::HashSet::new();
    let mut impls = Vec::new();
    for mut item in scoped_items(block)? {
        let (mut head, body) = item.item().ok()?;
        let body = body?;
        if head.peek() == "impl" {
            impls.push((head, body));
        } else if head.eat("trait") {
            let name = head.ident().ok()?;
            head.done().ok()?;
            body.done().ok()?;
            markers.insert(name);
            local.insert(name);
        } else if head.eat("struct") || head.eat("fn") {
            local.insert(head.ident().ok()?);
        } else {
            return None;
        }
    }
    if local.is_empty() {
        return None;
    }
    let mut reserved = Vec::new();
    for (head, body) in impls {
        let mut sig = head;
        sig.expect("impl").ok()?;
        let parameters = if sig.peek() == "<" {
            impls::parameters(&mut sig).ok()?
        } else {
            Vec::new()
        };
        let name = sig.ident().ok()?;
        if markers.contains(name) && sig.eat("for") {
            body.done().ok()?;
            continue;
        }
        // The owner and trait must be spelled independently of all
        // block-local names. A where clause may use a helper type, so
        // this impl is never assumed to apply.
        if head
            .t
            .iter()
            .take_while(|t| t.text != "where")
            .any(|t| local.contains(t.text.trim_start_matches("r#")))
        {
            return None;
        }
        while sig.eat("::") {
            sig.ident().ok()?;
        }
        let trait_impl = sig.eat("for");
        if trait_impl {
            sig.ident().ok()?;
            while sig.eat("::") {
                sig.ident().ok()?;
            }
        }
        // Only a direct owner or a generic one with exactly its own
        // parameters. A specialization we cannot match could hide a
        // competing trait method without leaving any candidate behind.
        let args = if sig.peek() == "<" {
            impls::arguments(&mut sig, false).ok()?
        } else {
            Vec::new()
        };
        if !matches!(sig.peek(), "" | "where") || parameters.iter().map(|p| p.name).ne(args.iter().map(String::as_str))
        {
            return None;
        }
        if trait_impl {
            // An empty impl can still supply default methods. Leave
            // their selection to the usual incomplete-impl checks.
            body.done().ok()?;
            reserved.push((head, body));
            continue;
        }
        if head.t.iter().any(|t| t.text == "for") {
            return None;
        }
        for method in scoped_items(body)? {
            let mut signature = method;
            signature.expect("fn").ok()?;
            if signature.ident().ok()? == "drop" {
                return None;
            }
            reserved.push((head, method));
        }
    }
    (!reserved.is_empty()).then_some(reserved)
}

fn items<'a>(krate: &mut Crate<'a>, module: &str, mut src: Cursor<'a>, depth: usize) -> Result<()> {
    if depth > 48 {
        return Err("Rust module nesting limit".into());
    }
    while !src.t.is_empty() {
        let mut export = src.attributes_with(module, &mut krate.name, Some(krate.opts))?;
        export.private = src.peek() != "pub";
        if src.t.is_empty() {
            break;
        }
        let loc = src.loc();
        let visible = modules::visibility(&mut src, module)?;
        if src.eat("use") {
            if let Some(why) = export.left_out(krate.opts) {
                return Err(format!(
                    "unsupported attribute on use statement on line {}: {why}",
                    loc.line
                ));
            }
            krate.names.import(module, &visible, &mut src)?;
            continue;
        }
        let whole = src.t;
        let (mut head, body) = src.item()?;
        if let Some(block) = anonymous_unit(head)
            && !block.t.is_empty()
            && export.left_out(krate.opts).is_none()
        {
            if grouped_impls(block) {
                items(krate, module, block, depth + 1)?;
                continue;
            }
            if let Some(reserved) = scoped_impls(block) {
                krate.expanded.push((module.to_owned(), head.t, 1, None));
                for (head, body) in reserved {
                    krate.decls.push(Decl {
                        bindings: vec![],
                        trait_default: false,
                        owner: None,
                        interface: None,
                        module: module.into(),
                        head,
                        body: Some(body),
                        loc: head.loc(),
                        export: Export {
                            unsupported: Some("Rust impl with block-local helper items".into()),
                            ..Export::default()
                        },
                    });
                }
                continue;
            }
            if let Some(projections) = hidden_projections(block) {
                krate.expanded.push((module.to_owned(), head.t, 1, None));
                let start = krate.decls.len();
                for projection in projections {
                    items(krate, module, projection, depth + 1)?;
                }
                for decl in &mut krate.decls[start..] {
                    decl.export.unsupported = Some("Rust associated type local to a block".into());
                }
                continue;
            }
        }
        // rustc drops an ordinary #[test] function outside a test build.
        // Its body cannot introduce an impl or a macro into this crate.
        // An import shadowing the attribute is checked after resolution.
        if export.test && head.peek() == "fn" && krate.opts.check("test") == Some(false) {
            continue;
        }
        // The items of a module are read one by one, each with this check.
        if head.peek() != "mod" {
            let item = &whole[..whole.len() - src.t.len()];
            if let Some(line) = impl_in_block(item) {
                // Without the item there is no block and no impl.
                let refusal = format!("unsupported Rust impl inside a block on line {line}");
                return Err(match export.undecided(krate.opts) {
                    Some(why) => format!("{refusal}: {why}"),
                    None => refusal,
                });
            }
            krate.expanded.push((module.to_owned(), item, 1, None));
        }
        if head.peek() == "extern"
            && head.t.get(1).is_some_and(|t| t.text == "crate")
            && let Some(why) = export.left_out(krate.opts)
        {
            return Err(format!(
                "unsupported attribute on extern crate on line {}: {why}",
                loc.line
            ));
        }
        krate.names.note_item(module, &visible, head, body)?;
        krate.names.core_shadowed |= modules::shadows_root(head, "core");
        krate.names.alloc_shadowed |= modules::shadows_root(head, "alloc");
        // A raw identifier designates the same item. Item macros can
        // introduce a shadowing type even when it does not occur in the
        // invocation. An attribute macro can likewise introduce more items.
        let shadows_type = |name: &str| primitive_name(name.strip_prefix("r#").unwrap_or(name));
        // Initializers of const and static items are expressions. A
        // macro there cannot introduce a name in the surrounding module.
        let declaration = if matches!(head.peek(), "const" | "static")
            && let Some(i) = head.t.iter().position(|t| t.text == "=")
        {
            &head.t[..i]
        } else {
            head.t
        };
        let macro_call = declaration.iter().enumerate().position(|(i, t)| {
            t.text == "!"
                && i > 0
                && head.t[i - 1]
                    .text
                    .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && head
                    .t
                    .get(i + 1)
                    .map_or(body.is_some(), |n| matches!(n.text, "(" | "["))
        });
        let shadows = match head.peek() {
            "mod" if export.unsupported.is_none() && export.symbol.is_none() => false,
            "type" | "struct" | "enum" | "union" | "mod" | "trait" => {
                head.t.get(1).is_some_and(|t| shadows_type(t.text))
            }
            "extern" if head.t.get(1).is_some_and(|t| t.text == "crate") => head.t.iter().any(|t| shadows_type(t.text)),
            _ => false,
        };
        // The macro is named, with what is known of the crate it is from.
        if let Some(at) = macro_call.filter(|_| !shadows) {
            let mut start = at - 1;
            while start >= 2 && head.t[start - 1].text == "::" {
                start -= 2;
            }
            let path: Vec<&str> = head.t[start..at].iter().step_by(2).map(|t| t.text).collect();
            return Err(macros::unread_macro(
                &krate.names,
                krate.opts,
                module,
                &path.join("::"),
                loc.line,
            ));
        }
        if shadows {
            return Err(format!(
                "a declaration on line {} may shadow a primitive type",
                loc.line
            ));
        }
        if head.eat("mod") {
            let name = head.ident()?;
            head.done()?;
            let path = modules::join(module, name);
            let Some(why) = export.left_out(krate.opts) else {
                krate.names.add_module(&path)?;
                let body = body
                    .or_else(|| krate.external.remove(path.as_str()))
                    .ok_or_else(|| format!("external module '{path}' needs a source file"))?;
                items(krate, &path, body, depth + 1)?;
                continue;
            };
            // An attribute leaves the module out: a condition that is
            // not known, for one. Whether rustc compiled it is not
            // known either, and an impl in it would hold for the whole
            // crate. So it has to be a module that adds nothing to
            // the rest: its text is in hand, with no impl, no module
            // in another file, and no macro that could make either.
            let Some(body) = body.or_else(|| krate.external.remove(path.as_str())) else {
                // A module in a file that is not there is in no crate
                // rustc compiles from these files: with the attribute
                // taking it away there is none to read, and without, rustc
                // stops at the declaration. So the crate has no such
                // module, whatever the condition.
                if krate.absent.contains(path.as_str()) {
                    continue;
                }
                return Err(format!(
                    "the file of the module '{path}' is not read, and an impl there would hold for the crate: {why}"
                ));
            };
            for (i, token) in body.t.iter().enumerate() {
                let file = token.text == "mod" && body.t.get(i + 2).is_some_and(|t| t.text == ";");
                if token.text == "impl" || file {
                    return Err(format!(
                        "unsupported Rust {} on line {} in the module '{path}' that an attribute leaves out: {why}",
                        token.text, token.line
                    ));
                }
            }
            krate.expanded.push((path, body.t, 0, Some(why)));
            continue;
        }
        krate.decls.push(Decl {
            bindings: vec![],
            trait_default: false,
            owner: None,
            interface: None,
            module: module.into(),
            head,
            body,
            loc,
            export,
        });
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Abi {
    C,
    Native,
    TrackCaller,
}

fn functions<'a>(
    prog: &mut Program,
    externs: &mut Externs,
    krate: &mut Crate<'a>,
    layouts: &mut std::collections::BTreeMap<&String, &layout::Layout>,
) -> Result<()> {
    // A generic parameter can itself be named u16, giving a blanket
    // impl the legacy spelling of a concrete impl for u16. Such a
    // parameter is rejected by generic::parameters. Keep unread impls
    // from lending their symbols to an unrelated specialization.
    let concrete_legacy = !krate.decls.iter().any(|d| {
        let mut head = d.head;
        head.eat("unsafe");
        head.eat("impl")
            && head.peek() == "<"
            && d.head.t.iter().any(|t| primitive_name(t.text.trim_start_matches("r#")))
            && generic::parameters(&mut head).is_err()
    });
    for Decl {
        mut bindings,
        trait_default,
        owner,
        interface,
        module,
        mut head,
        body,
        loc,
        mut export,
    } in std::mem::take(&mut krate.decls)
    {
        krate.names.current_impl = owner;
        krate.names.associated.context = interface.clone().map(|path| (path, trait_default));
        let module = module.as_str();
        head.eat("const");
        let asynchronous = head.eat("async");
        head.eat("unsafe");
        let c_abi = head.eat("extern");
        if c_abi {
            head.eat("\"C\"");
            if head.t.is_empty()
                && let Some(block) = body
            {
                if export.unsupported.is_none() && export.symbol.is_none() {
                    imports(prog, externs, module, block, &mut krate.names, &mut krate.items)?;
                }
                continue;
            }
        }
        if !head.eat("fn") {
            if export.symbol.is_none() || head.peek() == "static" {
                continue;
            }
            return Err(format!("unsupported Rust export on line {}", loc.line));
        }
        let name = head.ident()?;
        let abi = match (c_abi, export.track_caller) {
            (true, false) => Abi::C,
            (false, false) => Abi::Native,
            (false, true) if !export.naked => Abi::TrackCaller,
            _ => return Err("unsupported Rust track_caller calling convention".into()),
        };
        generic::erase_lifetimes(&mut head);
        if head.peek() == "<"
            && owner.is_none()
            && !export.naked
            && export.symbol.is_none()
            && export.unsupported.is_none()
            && let Some(body) = body
        {
            let Ok(template) = generic::Template::parse(module, head, body, loc, abi) else {
                continue;
            };
            if asynchronous {
                if abi == Abi::Native {
                    let path = modules::join(module, name);
                    if krate
                        .async_fns
                        .insert(path, future::Definition::Generic(template))
                        .is_some()
                    {
                        return Err(format!("ambiguous Rust async function '{name}'"));
                    }
                }
            } else {
                krate.templates.register(name, template, export.private)?;
            }
            continue;
        }
        if export.symbol.is_none() && (head.peek() != "(" || export.skip_native && bindings.is_empty()) {
            continue;
        }
        let body = body.ok_or("missing Rust function body")?;
        let sym: Arc<str> = match export.symbol {
            Some("") => name.into(),
            Some(s) => s.into(),
            None => format!(
                "{}::{}",
                krate.name,
                krate.names.item_path(owner, interface.as_deref(), module, name)
            )
            .into(),
        };
        let mut f = declaration(sym, loc);
        if asynchronous {
            // The declared output is the result of awaiting the function.
            // The exported constructor itself returns a compiler-private future.
            let mut constructor = None;
            if owner.is_none()
                && abi == Abi::Native
                && !export.naked
                && export.unsupported.is_none()
                && let Ok(function) = future::function(prog, &krate.names, module, head, body, loc)
            {
                let path = modules::join(module, name);
                let full = format!("{}::{}{}", krate.name, path, future::SUFFIX);
                if let Some(layout) = layouts.remove(&full) {
                    constructor = Some(future::constructor(&function.params, prog, &mut f, layout, &full)?);
                }
                if krate
                    .async_fns
                    .insert(path, future::Definition::Plain(function))
                    .is_some()
                {
                    return Err(format!("ambiguous Rust async function '{name}'"));
                }
            }
            register_constructor(
                prog,
                externs,
                f,
                abi,
                export.symbol.is_some(),
                owner.is_some(),
                constructor,
            )?;
            prog.unread_names.extend(
                body.t
                    .iter()
                    .filter(|t| t.text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'))
                    .map(|t| Arc::from(t.text)),
            );
            continue;
        }
        if export.naked {
            // The caller sees an opaque call. The function's own check
            // compares the assembled text in verify_naked.
            f.opaque = true;
            prog.naked.insert(f.name.clone());
        }
        if owner.is_none()
            && abi == Abi::Native
            && !export.naked
            && export.symbol.is_none()
            && export.unsupported.is_none()
            && head.t.iter().any(|t| t.text == "impl")
            && let Ok(ranges) = iterator::Ranges::read(head, body, &krate.names, module)
        {
            krate
                .names
                .iterator_ranges
                .insert(modules::join(module, name), Arc::new(ranges));
        }
        let original = head;
        let scoped;
        let names = if bindings.is_empty() {
            &krate.names
        } else {
            match impls::bind(&krate.names, module, &bindings) {
                Ok(bound) => {
                    scoped = bound;
                    &scoped
                }
                Err(why) => {
                    // An inapplicable impl must not hide unrelated methods
                    // on other specializations or make its body callable.
                    bindings.clear();
                    export.unsupported = Some(why);
                    &krate.names
                }
            }
        };
        let signature = signature(prog, &mut f, &mut head, c_abi, names, module).and_then(|sig| {
            head.done()?;
            if sig.nonreturning && (export.naked || export.derived_body.is_some()) {
                return Err("uninhabited Rust result needs an explicit body".into());
            }
            if let (Some(owner), Some(path)) = (owner, interface.as_deref())
                && let Some(op) = operators::standard(methods::base(path))
            {
                op.signature(prog, names, owner, path, &f.ty)?;
            }
            Ok(sig)
        });
        let signature = match signature {
            Ok(sig) => {
                f.unsupported = export.unsupported;
                sig
            }
            Err(e) => {
                f.locals.clear();
                f.unsupported = Some(e);
                Signature::default()
            }
        };
        f.body = Some(Body::default());
        // No native helper acquires a C linkage name. Even private
        // functions are checked for every input, whatever extra callers
        // other modules or macro expansions may contain.
        let id = if export.symbol.is_some() {
            externs.function(prog, f)?
        } else {
            let id = prog.funcs.len() as u32;
            prog.funcs.push(f);
            id
        };
        register_function(prog, id, abi, export.symbol.is_none(), owner.is_some(), signature);
        if let Some(owner) = owner
            && export.symbol.is_none()
            && krate.opts.instance.is_none()
            && (concrete_legacy
                || (!names.types.paths[&owner].contains('<') && !interface.as_ref().is_some_and(|t| t.contains('<'))))
            && (!trait_default || interface.as_ref().is_some_and(|t| names.legacy_single_impl.contains(t)))
            && let Some(prefix) = symbols::legacy_method(
                &krate.name,
                module,
                &names.types.paths[&owner],
                interface.as_deref(),
                name,
                trait_default,
                &bindings,
            )
        {
            if bindings.is_empty() {
                prog.rust_legacy_methods.insert(id, (prefix, trait_default));
            } else {
                prog.rust_legacy_instances.insert(id, (prefix, Default::default()));
            }
        }
        if interface.as_deref().is_some_and(|path| {
            path == drops::TRAIT
                || derive::standard(path)
                || methods::base(path) == conversion::FROM
                || methods::slice_conversion(methods::base(path))
                || operators::standard(methods::base(path)).is_some()
        }) {
            prog.rust.get_mut(&id).unwrap().core_paths = true;
        }
        if let Some(body) = export.derived_body {
            krate.derived_bodies.insert(id, body);
        }
        let free_path = owner.is_none().then(|| modules::join(module, name));
        krate.templates.record_signature(id, original, free_path);
        krate.items.push(Item {
            bindings,
            trait_default,
            owner,
            interface,
            module: module.to_owned(),
            name,
            id,
            ty: prog.funcs[id as usize].ty.clone(),
            body: Some(body),
        });
    }
    Ok(())
}

fn register_constructor(
    prog: &mut Program,
    externs: &mut Externs,
    mut f: Func,
    abi: Abi,
    exported: bool,
    method: bool,
    constructor: Option<Stmt>,
) -> Result<()> {
    if constructor.is_none() {
        f.unsupported = Some("Rust: private async constructor ABI".into());
    }
    f.body = Some(Body::default());
    let id = if exported {
        externs.function(prog, f)?
    } else {
        let id = prog.funcs.len() as u32;
        prog.funcs.push(f);
        id
    };
    register_function(prog, id, abi, !exported, method, Signature::default());
    if let Some(tree) = constructor {
        let cfg = lower::lower(prog, id, &tree).map_err(|e| e.msg)?;
        prog.funcs[id as usize].body = Some(cfg);
    }
    Ok(())
}

fn register_function(prog: &mut Program, id: u32, abi: Abi, mangled: bool, method: bool, signature: Signature) {
    let Signature { borrows, nonreturning } = signature;
    let c_abi = abi == Abi::C;
    if borrows.len() > 1 && borrows.iter().any(|&(_, mutable)| mutable) {
        prog.rust_input_borrows.insert(id, borrows);
    }
    let ty = &prog.funcs[id as usize].ty;
    let scalar = |&t: &TypeId| unwrap_transparent(prog, t);
    let mut int128_abi = false;
    let mut non_null_values = false;
    let mut non_null_option = false;
    let mut nonzero_values = false;
    let mut nonzero_option = false;
    let mut enum_abi = false;
    let mut enum_core_paths = false;
    let mut enum_float_abi = false;
    let mut char_values = false;
    for &t in ty.params.iter().chain([&ty.ret]) {
        if let Some(layout) = prog.rust_data_enums.get(&t) {
            enum_abi = true;
            enum_core_paths |= layout.core_paths;
            enum_float_abi |= !c_abi && layout.pair.as_ref().is_some_and(|pair| prog.is_float(pair[1].ty));
            let mut pending = vec![layout];
            while let Some(layout) = pending.pop() {
                char_values |= layout
                    .variants
                    .iter()
                    .any(|(tag, _)| *tag == variant::Selector::Character);
                for f in layout.variants.iter().flat_map(|(_, fields)| fields) {
                    if let Some(inner) = prog.rust_data_enums.get(&f.ty) {
                        pending.push(inner);
                    }
                    nonzero_values |= nonzero::base(f.ty).is_some();
                    nonzero_option |= nonzero::niche(prog, f.ty);
                    char_values |= f.ty == RUST_CHAR;
                }
            }
        }
        let stored = nonzero::stored(prog, t);
        nonzero_values |= nonzero::base(stored).is_some();
        non_null_values |= prog.rust_non_null.contains_key(&stored)
            || non_null::slice_pointer(prog, stored).is_some()
            || tagged::non_null_slice_option(prog, stored);
        non_null_option |= non_null::niche(prog, stored);
        nonzero_option |= tagged::nonzero_niche(prog, stored);
        enum_core_paths |= prog.rust_options.contains_key(&t)
            || prog.rust_results.contains_key(&t)
            || tagged::enum_niche(prog, stored).is_some();
    }
    let mut integer_pair_abi = false;
    let mut float_pair_abi = false;
    let mut bool_pair_abi = false;
    if !c_abi {
        for &t in ty.params.iter().chain([&ty.ret]) {
            if wide::is_wide(prog, t) {
                int128_abi = true;
            } else if let Some(pair) = tagged::scalar_pair(prog, t) {
                let has_bool = pair.iter().any(|f| tagged::boolean_scalar(prog, f.ty));
                let has_float = pair.iter().any(|f| prog.is_float(f.ty));
                bool_pair_abi |= has_bool;
                float_pair_abi |= has_float;
                integer_pair_abi |= !has_bool && !has_float;
            }
        }
    }
    let arrays = ty
        .params
        .iter()
        .chain([&ty.ret])
        .any(|&t| memory::fixed(prog, t).is_some());
    let poll_abi = ty
        .params
        .iter()
        .chain([&ty.ret])
        .any(|ty| prog.rust_polls.contains_key(ty));
    prog.rust.insert(
        id,
        Assumptions {
            panic_abort: false,
            nonreturning,
            pin_drop: false,
            pin_poll: false,
            unchecked: false,
            core_paths: nonzero_values
                || nonzero_option
                || non_null_values
                || non_null_option
                || poll_abi
                || enum_core_paths,
            standard_alloc: false,
            elided_allocation: false,
            non_null_values,
            non_null_dangling: false,
            cstr_ptr: false,
            cstr_return: false,
            poll_abi,
            return_variant: None,
            nonzero_values,
            nonzero_option,
            pair_abi: ty.params.iter().chain([&ty.ret]).any(|&t| tagged::pair(prog, t)),
            bool_niche_abi: !c_abi && ty.params.iter().chain([&ty.ret]).any(|&t| tagged::bool_niche(prog, t)),
            unit_tag_abi: ty.params.iter().chain([&ty.ret]).any(|&t| tagged::tag_only(prog, t)),
            atomic_access: false,
            object_abi: ty.params.iter().any(|&t| dynamic::is_object(prog, t)),
            integer_pair_abi,
            int128_abi,
            float_pair_abi,
            bool_pair_abi,
            transparent_abi: ty
                .params
                .iter()
                .chain([&ty.ret])
                .any(|t| prog.rust_transparent.contains_key(t)),
            wide_abi: !c_abi
                && ty
                    .params
                    .iter()
                    .chain([&ty.ret])
                    .map(scalar)
                    .any(|t| prog.is_integer(t) && prog.bits(t) == 64),
            float_minmax: false,
            float_signum: false,
            float_abi: float_pair_abi
                || enum_float_abi
                || !c_abi && ty.params.iter().chain([&ty.ret]).map(scalar).any(|t| prog.is_float(t)),
            enum_values: enum_abi
                || !c_abi
                    && ty
                        .params
                        .iter()
                        .chain([&ty.ret])
                        .any(|&t| tagged::enum_fields(prog, t).next().is_some()),
            native_enum_abi: enum_abi && !c_abi,
            native_tagged_abi: !c_abi
                && ty.params.iter().chain([&ty.ret]).any(|&t| {
                    tagged::native_tagged(prog, t)
                        && option::payload(prog, t)
                            .and_then(|inner| option::byte_array(prog, inner))
                            .is_none()
                }),
            c_enum_abi: enum_abi && c_abi,
            char_values,
            str_boundary: false,
            str_continuations: false,
            str_scalars: false,
            native_abi: !c_abi,
            track_caller: abi == Abi::TrackCaller,
            narrow_abi: !c_abi
                && ty
                    .params
                    .iter()
                    .chain([&ty.ret])
                    .map(scalar)
                    .any(|t| prog.bits(t) < 32 && !tagged::boolean_scalar(prog, t)),
            boolean_enum_abi: ty
                .params
                .iter()
                .chain([&ty.ret])
                .any(|&t| t != BOOL && tagged::boolean_scalar(prog, t)),
            slice_abi: ty.params.iter().any(|&t| {
                memory::slice_elem(prog, t).is_some() || tagged::slice_variant(prog, t).is_some() || cstr::view(prog, t)
            }),
            slice_return_abi: !c_abi
                && (memory::slice_elem(prog, ty.ret).is_some()
                    || tagged::slice_variant(prog, ty.ret).is_some()
                    || cstr::view(prog, ty.ret)),
            fixed_borrow_extent: false,
            slice_disjoint: false,
            record_disjoint: false,
            array_disjoint: false,
            deque_capacity: false,
            deque_push_len: false,
            deque_slot: false,
            deque_extend: false,
            deque_borrow: false,
            slice_variant_abi: !c_abi
                && ty
                    .params
                    .iter()
                    .chain([&ty.ret])
                    .any(|&t| tagged::slice_variant(prog, t).is_some() && !cstr_view(prog, t)),
            thin_variant_abi: !c_abi
                && ty
                    .params
                    .iter()
                    .chain([&ty.ret])
                    .any(|&t| tagged::thin_variant(prog, t).is_some()),
            array_abi: c_abi && arrays,
            native_array_abi: !c_abi && arrays,
            native_record_abi: !c_abi && ty.params.iter().chain([&ty.ret]).any(|&t| tagged::copy_record(prog, t)),
            private_generic: false,
            mangled,
            method,
        },
    );
    prog.func_def_unit.resize(prog.funcs.len(), None);
    prog.func_def_unit[id as usize] = Some(prog.units.len() as u16);
}

struct Parser<'p, 'a> {
    control: block_expr::Control,
    futures: future::State,
    async_fns: Option<&'a HashMap<String, future::Definition<'a>>>,
    poll_methods: Option<&'a HashMap<TypeId, future::custom::Implementation<'a>>>,
    closures: HashMap<u32, closure::Closure<'a>>,
    inferred_arrays: HashMap<u32, infer::Array>,
    owned_lengths: HashMap<u32, u32>,
    generics: Option<generic::Calls<'p, 'a>>,
    prog: &'p mut Program,
    module: &'a str,
    names: std::borrow::Cow<'p, Names>,
    functions: &'p HashMap<String, (u32, Arc<FuncType>)>,
    locals: Vec<Local>,
    scope: Vec<u32>,
    ret: TypeId,
    unchecked: bool,
    core_paths: bool,
    overflow_checks: bool,
    array_traits: bool,
    // `array_traits` is set for the imports of the module alone: every
    // trait of the crate was read, with all its methods where it is one
    // of this module.
    imports_alone: bool,
}

pub(crate) fn parse_unit(
    prog: &mut Program,
    externs: &mut Externs,
    ids: &[u16],
    sources: &[files::Source],
    opts: &Options,
    libraries: &mut Libraries,
    instances: &mut Instances,
) -> Result<()> {
    let (tokens, mut macros, mut macro_calls) = files::tokens(sources, opts, libraries)?;
    let name = opts.crate_id(&prog.files[ids[0] as usize])?;
    let core = opts.rust_src.as_ref().map(|s| lex::lex(&s.drop_text)).transpose()?;
    let mut krate = Crate {
        derived_bodies: HashMap::new(),
        async_fns: HashMap::new(),
        poll_methods: HashMap::new(),
        templates: generic::Templates::default(),
        name,
        names: Names::default(),
        decls: Vec::new(),
        items: Vec::new(),
        external: HashMap::new(),
        expanded: Vec::new(),
        opts,
        absent: sources
            .iter()
            .flat_map(|source| source.absent())
            .map(String::as_str)
            .collect(),
    };
    let edition = cfg::Edition::new(opts.edition, macro_calls.mixed);
    krate.names.attach(
        opts,
        edition,
        libraries,
        &tokens,
        std::mem::take(&mut macro_calls.generated_imports),
    )?;
    for ((source, tokens), &id) in sources.iter().zip(&tokens).zip(ids).skip(1) {
        if krate.external.insert(&source.module, Cursor::new(tokens, id)).is_some() {
            return Err(format!("ambiguous Rust module '{}'", source.module));
        }
    }
    items(&mut krate, "", Cursor::new(&tokens[0], ids[0]), 0)?;
    // Use the declared crate name before any Cargo instance renaming.
    prog.rust_legacy_ambiguous.extend(
        krate
            .names
            .legacy_ambiguous()
            .iter()
            .filter_map(|path| symbols::legacy_free(&krate.name, path)),
    );
    // The standard prelude supplies this attribute, so an import of the
    // name comes first. Only an attribute of another crate can be imported.
    if krate.decls.iter().any(|d| d.export.allocator) && krate.names.may_import_macro("global_allocator") {
        return Err("an import may shadow the Rust attribute 'global_allocator'".into());
    }
    if let Some(instance) = &opts.instance {
        let declared = std::mem::replace(&mut krate.name, instance.clone());
        prog.rust_instances.insert(instance.clone(), declared);
    }
    if opts.reexport_only
        && krate.decls.iter().any(|d| {
            let mut head = d.head;
            !head.eat("extern") || !head.eat("crate") || d.body.is_some()
        })
    {
        return Err(format!(
            "ambiguous Cargo library '{}' contains declarations beyond re-exports",
            krate.name
        ));
    }
    krate.names.check_editions()?;
    let exports = krate.names.finish_imports(
        modules::ImportPass::Expanded,
        &macro_calls.exported,
        &macro_calls.private,
    )?;
    krate.names.compare_editions()?;
    macro_calls.validate(&krate.names)?;
    // A macro that is left in an item was not read. With the imports
    // known, each one has to be a macro that adds no item to the crate.
    // A block glob of an enum imports only variants, even when its
    // payloads or generic parameters prevent modelling the enum itself.
    let enums = krate
        .decls
        .iter()
        .filter_map(|d| {
            let mut head = d.head;
            if !head.eat("enum") || d.body.is_none() || d.export.left_out(opts).is_some() {
                return None;
            }
            Some((d.module.as_str(), head.ident().ok()?))
        })
        .collect();
    for (module, item, outside, left_out) in std::mem::take(&mut krate.expanded) {
        macros::check_unread(&krate.names, opts, &enums, &module, item, outside).map_err(|e| match left_out {
            Some(why) => format!("{e} in the module '{module}' that an attribute leaves out: {why}"),
            None => e,
        })?;
    }
    drop(enums);
    // A module, a crate or an import with the name of a tool comes before
    // the tool: an attribute under it would be a macro of the crate.
    for tool in ["rustfmt", "diagnostic"] {
        let heads = |file: &Vec<Token>| {
            file.windows(3)
                .filter(|w| w[0].text == "[" && w[1].text == tool && w[2].text == "::")
                .count()
        };
        let attributes = tokens.iter().map(heads).sum::<usize>();
        if attributes == 0 && !(tool == "rustfmt" && macro_calls.formatting) {
            continue;
        }
        if tokens.iter().flatten().filter(|t| t.text == tool).count() != attributes
            || krate.names.binds(tool)
            || opts.dependencies.contains_key(tool)
            || opts.opaque_dependencies.contains(tool)
        {
            return Err(format!(
                "a name of the crate may shadow the tool attributes '{tool}::...'"
            ));
        }
    }
    // `derive` and `test` are names of the standard prelude, which an
    // import of the crate comes before: the attribute is then the macro
    // that was imported, and it writes what it likes.
    for name in ["derive", "test"] {
        let attribute = |w: &[Token]| {
            w[1].text == name && matches!(w[0].text, "[" | "," | "(") && matches!(w[2].text, "(" | "]" | "," | ")")
        };
        if krate.names.binds(name) && tokens.iter().any(|file| file.windows(3).any(attribute)) {
            return Err(format!("an import may shadow the Rust attribute '{name}'"));
        }
    }
    macro_calls.reexport(&mut macros)?;
    krate.names.reexport_macros(&mut macros)?;
    let anonymous = bounds::anonymous_names(&krate.decls);
    let signatures = krate
        .decls
        .iter()
        .enumerate()
        .filter_map(|(i, d)| bounds::desugar(d, &anonymous).map(|sig| (i, sig)))
        .collect::<Vec<_>>();
    for (i, sig) in &signatures {
        let item = &mut krate.decls[*i];
        item.head = Cursor::new(sig, item.head.file);
    }
    // A trait inside a block or an unreadable module may never reach
    // method collection. Only use individual names for complete declarations.
    let trait_count = tokens.iter().flatten().filter(|t| t.text == "trait").count();
    let impl_count = tokens.iter().flatten().filter(|t| t.text == "impl").count();
    krate.names.trait_count = trait_count;
    methods::record_trait_names(&mut krate);
    types::collect(prog, &mut krate, opts)?;
    layout::apply(prog, &krate, opts)?;
    dynamic::collect(prog, &mut krate)?;
    statics::collect(prog, externs, &mut krate)?;
    let (declared, mut incomplete) = methods::collect(prog, &mut krate, impl_count)?;
    let unfinished = incomplete.clone();
    krate.names.lookup = Arc::new(lookup::collect(&krate, declared == trait_count));
    conversion::collect(prog, &mut krate)?;
    // Imports only affect method lookup in their own module. If any
    // trait declaration was skipped, we cannot determine its scope.
    let mut checked = std::collections::HashSet::new();
    for decl in &krate.decls {
        if checked.insert(&decl.module) && krate.names.may_import_trait(&decl.module) {
            incomplete.insert(decl.module.clone());
        }
    }
    let derived = derive::definitions(prog, &mut krate)?;
    derive::install(&mut krate, &derived)?;
    future::custom::collect(prog, &mut krate, &incomplete)?;
    let mut layouts = opts
        .layouts
        .iter()
        .filter(|(path, _)| path.ends_with(future::SUFFIX))
        .collect::<std::collections::BTreeMap<_, _>>();
    functions(prog, externs, &mut krate, &mut layouts)?;
    krate.templates.check_private_references(&tokens);
    if krate.async_fns.keys().any(|path| krate.templates.contains(path)) {
        return Err("ambiguous generic Rust async function".into());
    }
    future::custom::install(prog, &mut krate);
    if let (Some(source), Some(core)) = (&opts.rust_src, &core) {
        standard::install(prog, &mut krate, &source.drop_path, core)?;
    }
    let mut functions = HashMap::new();
    for i in &krate.items {
        let path = krate
            .names
            .item_path(i.owner, i.interface.as_deref(), &i.module, i.name);
        if krate.templates.contains(&path)
            || krate.async_fns.contains_key(&path)
            || krate.names.is_imported(&path)
            || krate.names.statics.contains_key(&path)
            || functions.insert(path, (i.id, i.ty.clone())).is_some()
        {
            return Err(format!("ambiguous Rust definition of {}", i.name));
        }
    }
    let method_scope = |module: &str| {
        (
            declared != trait_count || incomplete.contains(module),
            declared == trait_count && !unfinished.contains(module),
        )
    };
    let mut callers = Vec::new();
    let mut items = krate.items.into_iter();
    loop {
        let scoped;
        let (instance, tokens, mut signatures);
        let mut external = None;
        let (module, id, body, names) = if let Some(Item {
            bindings,
            interface,
            trait_default,
            owner,
            module,
            id,
            body,
            ..
        }) = items.next()
        {
            krate.names.current_impl = owner;
            krate.names.associated.context = interface.map(|path| (path, trait_default));
            let Some(body) = body else { continue };
            if opts.cargo {
                callers.push(id);
            }
            if bindings.is_empty() {
                (module, id, body, &krate.names)
            } else {
                scoped = impls::bind(&krate.names, &module, &bindings)?;
                (module, id, body, &scoped)
            }
        } else {
            let Some(next) = instances.pending.pop() else { break };
            instance = next;
            if let Some(lib) = &instance.library {
                // A specialization requested from another crate sees only
                // the declaring module's imports, functions and build flags.
                let source = &lib.templates[&instance.path];
                tokens = source.tokens();
                let def = source.read(&tokens)?;
                scoped = def.bind(&lib.names, &instance.args)?;
                signatures = generic::Templates::default();
                signatures.record_signature(instance.id, def.signature, None);
                external = Some((lib, source, &signatures));
                (def.module, instance.id, def.body, &scoped)
            } else {
                let (module, body, bindings) = krate.templates.local(&instance, &krate.names)?;
                scoped = bindings;
                (module, instance.id, body, &scoped)
            }
        };
        let (array_traits, imports_alone) = external.map_or_else(
            || method_scope(&module),
            |(_, source, _)| (source.array_traits, source.imports_alone),
        );
        let library = external.map(|(lib, _, _)| lib);
        let f = &prog.funcs[id as usize];
        let parsed = if let Some(why) = &f.unsupported {
            Err(why.clone())
        } else {
            let naked = f.opaque;
            let mut parser = Parser {
                control: block_expr::Control {
                    nonreturning: prog.rust[&id].nonreturning,
                    // The parameters are dropped after every temporary of
                    // the body, in each edition.
                    tail_scope: f.nparams,
                    ..Default::default()
                },
                futures: future::State::new(&f.locals, names),
                async_fns: library.is_none().then_some(&krate.async_fns),
                poll_methods: library.is_none().then_some(&krate.poll_methods),
                closures: HashMap::new(),
                inferred_arrays: HashMap::new(),
                owned_lengths: HashMap::new(),
                module: &module,
                names: std::borrow::Cow::Borrowed(names),
                generics: Some(generic::Calls {
                    templates: external.map_or(&krate.templates, |(_, _, templates)| templates),
                    library,
                    names: library.map_or(&krate.names, |lib| &lib.names),
                    instances,
                    krate: library.map_or(&krate.name, |lib| &lib.krate),
                    root_file: library.map_or(ids[0], |lib| lib.root_file),
                    caller: id,
                    receivers: HashMap::new(),
                    slices: HashMap::new(),
                }),
                functions: library.map_or(&functions, |lib| &lib.functions),
                locals: f.locals.clone(),
                scope: (0..f.nparams as u32).collect(),
                ret: f.ty.ret,
                unchecked: false,
                core_paths: f.ty.params.contains(&names.types.context_ref)
                    || f.ty.params.iter().chain([&f.ty.ret]).any(|&ty| {
                        ty == names.types.ordering
                            || prog.pointee(ty) == Some(names.types.ordering)
                            || tagged::enum_fields(prog, ty).any(|f| f.ty == names.types.ordering)
                    }),
                overflow_checks: library.map_or(opts.overflow_checks, |lib| lib.overflow_checks),
                array_traits,
                imports_alone,
                prog,
            };
            if parser.prog.rust[&id].pin_poll {
                parser.futures.receivers.insert(0);
            }
            let tree = if let Some(&kind) = krate.derived_bodies.get(&id) {
                parser.derived_body(kind, body.loc())
            } else if naked {
                parser.naked_asm(body)
            } else {
                parser.block(body, true, 0)
            };
            tree.and_then(|tree| {
                parser.prog.funcs[id as usize].locals = parser.locals;
                parser.prog.stmt_exprs.extend(parser.control.pending);
                if parser.control.atomic {
                    parser.prog.rust.get_mut(&id).unwrap().atomic_access = true;
                }
                if parser.core_paths {
                    parser.prog.rust.get_mut(&id).unwrap().core_paths = true;
                }
                if library.map_or(macro_calls.standard_alloc, |lib| lib.standard_alloc) {
                    parser.prog.rust.get_mut(&id).unwrap().standard_alloc = true;
                }
                if !parser.owned_lengths.is_empty() {
                    parser.prog.rust.get_mut(&id).unwrap().elided_allocation = true;
                }
                if parser.unchecked {
                    parser.prog.rust.get_mut(&id).unwrap().unchecked = true;
                }
                lower::lower(parser.prog, id, &tree).map_err(|e| e.msg)
            })
        };
        let f = &mut prog.funcs[id as usize];
        // Expressions refer to local slots after lowering. Restore the
        // source spelling for diagnostics and argument-name options.
        for local in &mut f.locals {
            if local.name.contains('$') {
                local.name = macros::spelling(&local.name).into();
            }
        }
        match parsed {
            Ok(cfg) => f.body = Some(cfg),
            Err(why) => {
                f.unsupported = Some(format!(
                    "Rust: {why} ({}:{})",
                    prog.files[f.loc.file as usize], f.loc.line
                ));
                prog.unread_names.extend(
                    body.t
                        .iter()
                        .filter(|t| t.text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'))
                        .map(|t| Arc::from(t.text)),
                );
            }
        }
    }
    // Generic constructors become known as the callers are lowered.
    // A supplied layout must match an exact source instance.
    for (symbol, (loc, params)) in std::mem::take(&mut instances.constructors) {
        let full = format!("{symbol}{}", future::SUFFIX);
        let mut f = declaration(symbol.into(), loc);
        let tree = layouts
            .remove(&full)
            .map(|layout| future::constructor(&params, prog, &mut f, layout, &full))
            .transpose()?;
        register_constructor(prog, externs, f, Abi::Native, false, false, tree)?;
    }
    if let Some((name, _)) = layouts.first_key_value() {
        return Err(format!(
            "Rust layout '{name}' needs a supported async function in this crate"
        ));
    }
    if opts.cargo {
        instances.instantiators(prog, ids[0], &krate.name, callers);
        if let Some(root) = &opts.expanded_from {
            prog.rust_expansions.push((
                format!("Rust expansion {}", krate.name),
                format!(
                    "checked {} assuming it faithfully represents the build of {} including macro hygiene and name resolution",
                    sources[0].path.display(), root.display()
                ),
            ));
        }
        krate.names.current_impl = None;
        krate.names.associated.context = None;
        libraries.insert(
            sources[0].path.clone(),
            Arc::new(modules::Library {
                macro_root: libraries.len().to_string(),
                exports,
                macros,
                names: krate.names,
                functions,
                templates: krate.templates.save(method_scope),
                krate: krate.name,
                root_file: ids[0],
                overflow_checks: opts.overflow_checks,
                standard_alloc: macro_calls.standard_alloc,
            }),
        );
    }
    Ok(())
}
