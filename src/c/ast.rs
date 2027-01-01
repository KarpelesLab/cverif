//! Typed C program representation (target: ARM EABI, ILP32, little-endian).

use super::lex::Loc;
use std::collections::HashMap;
use std::sync::Arc as Rc; // shared read-only between verification threads

pub type TypeId = u32;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct FuncType {
    pub ret: TypeId,
    pub params: Vec<TypeId>,
    pub variadic: bool,
    /// Declared with a prototype (`f(void)` or `f(int)`, as opposed to `f()`).
    pub proto: bool,
    /// `__attribute__((cmse_nonsecure_call))`: a call through a pointer to this type is a
    /// call into the non-secure state of an ARMv8-M core (the security extension), to the
    /// pointer's address with bit 0 cleared.
    pub nonsecure: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Type {
    Void,
    Bool,
    /// `long` marks `long` / `unsigned long`, which are distinct from `int` / `unsigned int`
    /// although they have the same size (see `Program::distinct_long`).
    #[non_exhaustive]
    Int {
        size: u8,
        signed: bool,
        long: bool,
    },
    Float {
        size: u8,
    },
    Ptr(TypeId),
    Array(TypeId, Option<u32>),
    Func(Rc<FuncType>),
    Record(u32),
}

pub const VOID: TypeId = 0;
pub const BOOL: TypeId = 1;
pub const UCHAR: TypeId = 2;
pub const SCHAR: TypeId = 3;
pub const SHORT: TypeId = 4;
pub const USHORT: TypeId = 5;
pub const INT: TypeId = 6;
pub const UINT: TypeId = 7;
pub const LLONG: TypeId = 8;
pub const ULLONG: TypeId = 9;
pub const FLOAT: TypeId = 10;
pub const DOUBLE: TypeId = 11;
pub const LONG: TypeId = 12;
pub const ULONG: TypeId = 13;
/// Rust char has u32's representation and a distinct set of valid values.
pub(crate) const RUST_CHAR: TypeId = 14;
/// Distinct Rust NonZero identities, in the order used by Program::new.
pub(crate) const RUST_NONZERO_START: TypeId = 15;
pub(crate) const RUST_NONZERO_BASES: [TypeId; 8] = [UINT, INT, UCHAR, SCHAR, USHORT, SHORT, ULLONG, LLONG];

/// The tag of the structure `Program::untold_pointer` points to (a name no C tag can have).
const UNTOLD_POINTEE: &str = "<the type of a conditional expression of two pointers>";

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Field {
    pub name: Rc<str>,
    pub ty: TypeId,
    pub offset: u32,
    /// Bit-field: (first bit within the byte at `offset`, width in bits).
    pub bits: Option<(u8, u8)>,
    /// Declared `__attribute__((cverif_public))`: the member never holds a value that
    /// depends on the secrets (see `crate::ct`).
    pub public: bool,
    /// A pointer member declared with `__attribute__((cverif_public))` after its `*`: the
    /// memory it points to never holds a value that depends on the secrets.
    pub pointee_public: bool,
}

/// The compiler whose convention GNU vectors follow in calls. GCC applies the
/// procedure call standard's rules for containerized vectors to every
/// `vector_size` type of 8 or 16 bytes: core registers under the base standard,
/// d0-d7 under the hard-float variant. Without
/// Advanced SIMD or MVE, clang passes a vector of 32- or 64-bit lanes in core
/// registers under both, and each 8- or 16-bit lane as a word of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum VectorCalls {
    /// The image does not name one compiler.
    #[default]
    Unknown,
    Gcc,
    Clang,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Record {
    pub name: Option<Rc<str>>,
    pub is_union: bool,
    /// A GNU vector of 8 or 16 bytes uses the record layout (one array of lanes)
    /// for initialization, copies and subscripts. Its calling convention is that
    /// of a containerized vector (AAPCS32 §6.4).
    pub(crate) vector: bool,
    pub fields: Vec<Field>,
    pub size: u32,
    pub align: u32,
    pub complete: bool,
    /// Positions (in bits from the start) of zero-width bit-fields, which end a sequence of
    /// bit-fields and so limit the containers of volatile bit-fields (AAPCS).
    pub zero_width: Vec<u64>,
    /// The runs of adjacent bit-fields of nonzero width (named or not: the memory locations
    /// of C11 3.14), each with the bit the next member starts at (or the end of the
    /// structure): (first bit, end bit, limit), in bits from the start.  Not for unions.
    /// See `Record::bit_region`.
    pub(crate) bit_runs: Vec<(u64, u64, u64)>,
    /// The anonymous structure and union members, at every depth: their members are in
    /// `fields` (flattened), and an initializer without designators takes them as units.
    pub(crate) anon: Vec<Anon>,
}

/// An anonymous structure or union member of a [`Record`]: its members are
/// `fields[start..end]` of the record.  A member nested in another comes after it, with
/// `parent` its index.
#[derive(Clone, Debug)]
pub(crate) struct Anon {
    pub start: usize,
    pub end: usize,
    pub ty: TypeId,
    pub offset: u32,
    pub union: bool,
    pub parent: Option<usize>,
}

impl Record {
    /// The bits GCC lets a store to the bit-field at bit `pos` touch (its "bit region", the
    /// `DECL_BIT_FIELD_REPRESENTATIVE` of the field's run, see `finish_bitfield_representative`
    /// in GCC's stor-layout.cc): from the byte the run starts in, the smallest integer mode of
    /// 8, 16, 32 or 64 bits that holds the run, unless that reaches past the next member (or
    /// the end of the structure), when it is the run's bytes.  (start bit, end bit).
    pub(crate) fn bit_region(&self, pos: u64) -> Option<(u64, u64)> {
        let &(first, end, limit) = self.bit_runs.iter().find(|r| r.0 <= pos && pos < r.1)?;
        let start = first & !7;
        let bits = (end - start).next_multiple_of(8);
        let size = [8, 16, 32, 64]
            .into_iter()
            .find(|&m| m >= bits && m <= limit.saturating_sub(start))
            .unwrap_or(bits);
        Some((start, start + size))
    }

    /// The innermost anonymous member holding field `i`.  (Nested members come after the
    /// ones holding them, and members at one depth don't overlap.)
    fn anon_of(&self, i: usize) -> Option<usize> {
        self.anon.iter().rposition(|a| a.start <= i && i < a.end)
    }

    /// The field a positional initializer goes to after one for field `i` (C11 6.7.9p17, as
    /// GCC reads it): the next member of the structure holding it; after a member of a union,
    /// what follows the union.
    pub(crate) fn after_field(&self, i: usize) -> usize {
        match self.anon_of(i) {
            None => i + 1,
            Some(g) if !self.anon[g].union && i + 1 < self.anon[g].end => i + 1,
            Some(g) => self.after_anon(g),
        }
    }

    /// The field a positional initializer goes to after one for anonymous member `g`.
    pub(crate) fn after_anon(&self, g: usize) -> usize {
        let a = &self.anon[g];
        match a.parent {
            None => a.end,
            Some(p) if !self.anon[p].union && a.end < self.anon[p].end => a.end,
            Some(p) => self.after_anon(p),
        }
    }

    /// The outermost anonymous member (with members) that starts at field `i`.
    pub(crate) fn anon_at(&self, i: usize) -> Option<usize> {
        self.anon.iter().position(|a| a.start == i && a.end > i)
    }
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum SymRef {
    Global(u32),
    Func(u32),
    Str(u32),
    /// The address of a label of a function (GNU labels as values, `&&label`, in the
    /// initializer of a static object of that function): (function, label).  Where the label
    /// is in the function's machine code is not known (see `verify::check_data`), so an
    /// object holding one has no known initial contents.
    Label(u32, Rc<str>),
}

/// Initial contents of a global: raw bytes plus address relocations.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Init {
    pub bytes: Vec<u8>,
    /// (offset, target, addend): a 32-bit pointer to `target + addend` is stored at `offset`.
    pub relocs: Vec<(u32, SymRef, i64)>,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Global {
    pub name: Rc<str>,
    pub ty: TypeId,
    /// Internal linkage (file-scope `static`) or function-local `static`.
    pub is_static: bool,
    /// Function-local static: the binary symbol is `name.N`.
    pub is_local_static: bool,
    pub is_const: bool,
    pub is_volatile: bool,
    /// Has a definition (initializer or tentative definition) rather than only `extern`.
    pub defined: bool,
    pub init: Option<Init>,
    pub loc: Loc,
    /// A compound literal outside any function (C11 6.5.2.5p5: an object of static storage
    /// duration without a name), numbered in its unit as GCC numbers them: the binary's
    /// `__compound_literal.N` (GCC) or `.compoundliteral.N` (clang), if it has a symbol at
    /// all.  It is placed where the binary's copy of an object pointing to it points, else by
    /// GCC's name (see `exec::bind_symbols`).
    pub(crate) literal: bool,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Local {
    pub name: Rc<str>,
    pub ty: TypeId,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Func {
    pub name: Rc<str>,
    pub ty: Rc<FuncType>,
    pub is_static: bool,
    pub is_inline: bool,
    /// The first `nparams` locals are the parameters.
    pub nparams: usize,
    pub locals: Vec<Local>,
    pub body: Option<Body>,
    pub loc: Loc,
    /// The body uses something the front end cannot model ("line N: reason"); the function
    /// has an empty stand-in body and must be reported as unsupported, as must its callers.
    pub unsupported: Option<String>,
    /// Incompatible return types on declarations without a definition.
    /// Only calls of this symbol are affected. This is separate from an
    /// unread body, which could call other functions of the same unit.
    pub(crate) return_conflict: Option<String>,
    /// Number of fixed parameters is `nparams`; this one also takes variable arguments.
    pub variadic_def: bool,
    /// Written in assembly (a `naked` function, or a body that is nothing but inline assembly
    /// the front end has no meaning for): the function itself cannot be verified, but its
    /// callers treat it like a function defined elsewhere.
    pub opaque: bool,
    /// The whole body in assembly, statement after statement (a `naked` function made of
    /// assembly statements without operands): what its machine code must consist of.
    pub asm: Option<Rc<str>>,
    /// Assembly statements of the body that are compared as blocks (see [`AsmBlock`]).
    pub asm_blocks: Vec<AsmBlock>,
    /// A `naked` function with a C body: it has no return sequence, and reaching its end
    /// is undefined.
    pub naked: bool,
    /// The locals of fixed size declared without an initialiser that GCC fills under
    /// `-ftrivial-auto-var-init=zero` or `=pattern`, which the source does not (see
    /// `parse::parse_unit_filling`): the binary may fill each with a call of `memset`.
    pub auto_filled: Vec<u32>,
    /// The GNU C nested functions defined in the body, by name: their calls are part of the
    /// body (see `parse::NestedFn`), but a binary may have compiled one apart, as a function
    /// of its own (`name.N`) reached through a static chain, whose calls are then followed
    /// (see `verify::is_nested_out_of_line`).
    pub(crate) nested: Vec<Rc<str>>,
    /// The compiler's built-in function of this name, which the source calls as
    /// `__builtin_NAME` (see `parse::Parser::builtin_function`): the function the compiler
    /// documents, with the C library's contract, whatever the program defines under the
    /// plain name.  Never the program's function of that name: it has no body, takes none
    /// from a definition, and is no other name of one (`verify::aliases`).
    pub(crate) builtin: bool,
    /// The registers that the GNU file-scope register variables declared before this
    /// definition name, r4 to r11 as bits 0 to 7 (`register unsigned x __asm__("r8");`,
    /// whatever the type): the compiler keeps them for those variables in this function.
    /// (See `results::register_use`.)
    pub(crate) file_regs: u8,
}

impl Func {
    pub(crate) fn declaration(name: Rc<str>, ft: Rc<FuncType>, is_static: bool, is_inline: bool, loc: Loc) -> Self {
        Func {
            name,
            ty: ft,
            is_static,
            is_inline,
            nparams: 0,
            locals: Vec::new(),
            body: None,
            loc,
            unsupported: None,
            return_conflict: None,
            variadic_def: false,
            opaque: false,
            asm: None,
            asm_blocks: Vec::new(),
            naked: false,
            auto_filled: Vec::new(),
            nested: Vec::new(),
            builtin: false,
            file_regs: 0,
        }
    }
}

/// An inline assembly statement that the front end has no meaning for, but whose place in
/// the function makes it comparable all the same: the binary must contain exactly these
/// instructions (see `thumb::asm`) and reach them when the source reaches the statement, with
/// the operand the source gives.  Two kinds:
///
/// * a statement that never falls through (it ends in an unconditional branch or a return):
///   control leaves C for good, like a call to a function that does not return;
/// * `ldr sp, =symbol` as the first thing a `naked` function does: the stack is switched,
///   and the rest of the function is verified for whatever stack it runs on.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AsmBlock {
    /// Name of the event (the statement's text, blanks collapsed, in braces).
    pub name: Rc<str>,
    /// The template; `%0` stands for the register of the operand.
    pub text: Rc<str>,
    /// The statement has a register input operand.
    pub operand: bool,
    /// The operand's constraint restricts it to r0-r7.
    pub low: bool,
    /// The second kind above.
    pub sets_sp: bool,
}

/// One instruction of an inline assembly statement that the front end knows the meaning of: an
/// observable event the binary must reproduce with the same instruction.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AsmInsn {
    /// The instruction without its register operand: `cpsid i`, `wfi`, `bkpt 3`, `mrs primask`,
    /// `msr basepri`.
    pub name: Rc<str>,
    /// The value an MSR writes.
    pub input: Option<Expr>,
    /// The instruction produces a value (MRS): it is the value of the expression.
    pub output: bool,
    /// The statement lists `memory` among the things it clobbers: as far as memory is concerned
    /// it is a call to an unknown function.
    pub memory: bool,
    /// A statement compared as a block that never falls through (see [`AsmBlock`]).
    pub noreturn: bool,
    /// A statement compared as a block.
    pub block: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    /// A Rust subscript before pointer arithmetic: the index itself,
    /// only where the current path proves it is within bounds. Slice
    /// boundaries, unlike element indices, may be one past the end.
    CheckedIndex {
        allow_end: bool,
    },
    Eq,
    Ne,
    Lt,
    Le,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Expr {
    pub kind: EK,
    pub ty: TypeId,
    pub loc: Loc,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum EK {
    Const(u64),
    /// The entry value of a callee-saved register, named by a GNU
    /// file-scope register variable or read by an initial inline move.
    EntryReg(u8),
    /// `&&label` in the initializer of a static object of the function the label is in.
    LabelAddr(Rc<str>),
    FConst(f64),
    // --- lvalues ---
    Str(u32),
    Local(u32),
    Global(u32),
    /// Function designator.
    Func(u32),
    Deref(Box<Expr>),
    /// Member of the lvalue at byte offset.
    Member(Box<Expr>, u32),
    /// Bit-field member of the lvalue: byte offset, first bit within that byte, width.
    BitField(Box<Expr>, u32, u8, u8),
    /// Compound literal: an unnamed local that is (re)initialised whenever the expression is evaluated.
    Compound {
        var: u32,
        zero: bool,
        items: Vec<(u32, Expr)>,
    },
    /// Only as an initialiser item: the value of a bit-field (first bit, width) of the unit at the item's offset.
    Bits(Box<Expr>, u8, u8),
    // --- rvalues ---
    /// Address of an lvalue (also array and function decay).
    Addr(Box<Expr>),
    /// Lvalue-to-rvalue conversion.
    Load(Box<Expr>),
    /// Conversion to `ty`.
    Cast(Box<Expr>),
    Neg(Box<Expr>),
    BitNot(Box<Expr>),
    LogNot(Box<Expr>),
    /// Operands already converted to the operation type (the left operand's type).
    Bin(BinOp, Box<Expr>, Box<Expr>),
    /// pointer + index * elem_size; index is a 32-bit signed integer.
    PtrAdd(Box<Expr>, Box<Expr>, u32),
    /// (a - b) / elem_size
    PtrDiff(Box<Expr>, Box<Expr>, u32),
    LogAnd(Box<Expr>, Box<Expr>),
    LogOr(Box<Expr>, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    Comma(Box<Expr>, Box<Expr>),
    Assign(Box<Expr>, Box<Expr>),
    /// Read-modify-write of an lvalue.  The second operand computes the new value and refers
    /// to the old one through `EK::Prev`.  With `post`, the result is the old value.
    AssignOp(Box<Expr>, Box<Expr>, bool),
    Prev,
    /// Callee is a pointer-to-function rvalue.
    Call(Box<Expr>, Vec<Expr>),
    /// `va_start(ap, last)`: the operand is the `va_list` lvalue.
    VaStart(Box<Expr>),
    /// `va_arg(ap, type)`: the operand is the `va_list` lvalue, the expression type is `type`.
    VaArg(Box<Expr>),
    /// The address of a new object with automatic storage whose size in bytes is the operand
    /// (`alloca`, and the storage of a variable-length array).  The object lives until the
    /// function returns.  The operand counts elements of the given size; a variable-length
    /// array names its declaration (the hidden local that holds its address), must have at
    /// least one element, and lives until its scope is left (see `VlaLive`).
    Alloca(Box<Expr>, u32, Option<u32>),
    /// Control is at a point where only these variable-length array declarations of the
    /// function are in scope: the objects of the others are dead.
    VlaLive(Rc<[u32]>),
    /// Control has left the scope of these locals (of fixed size, whose address the
    /// statement that declares them takes): their objects are dead, and a pointer to them
    /// that external code may still hold is one it can no longer use.
    ScopeEnd(Rc<[u32]>),
    /// A round of a loop body that declares these locals (as for `ScopeEnd`) has ended:
    /// their contents are forgotten, the next round beginning new lifetimes in the same
    /// place, but they stay among the objects callees can reach until control falls out of
    /// the loop statement (a `ScopeEnd` there), which only compares more.
    RoundEnd(Rc<[u32]>),
    /// An inline assembly statement (type `void`).
    Asm(Rc<Asm>),
    /// An inline assembly statement compared as a block of instructions (see [`AsmBlock`]),
    /// type `unsigned int`.
    AsmBlock(Box<AsmInsn>),
}

/// A GNU inline assembly statement, `asm [volatile] (template [: outputs [: inputs [: clobbers]]])`.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Asm {
    /// The template (concatenated string literals).
    pub template: String,
    pub volatile: bool,
    /// Basic asm (no colon): the template is used as written, `%` included.
    pub basic: bool,
    pub outputs: Vec<AsmOperand>,
    pub inputs: Vec<AsmOperand>,
    /// Clobber list, lower case (`memory`, `cc`, register names).
    pub clobbers: Vec<String>,
}

/// One operand of an extended `asm`.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AsmOperand {
    /// `[name]`
    pub name: Option<Rc<str>>,
    /// The constraint as written (`"=r"`, `"+l"`, `"I"`, `"Q"`, `"0"`).
    pub constraint: String,
    /// Outputs and memory operands: the lvalue.  Other inputs: the value.
    pub expr: Expr,
    /// Register of a local register variable (`register int x asm("r0")`).
    pub reg: Option<u8>,
}

impl Expr {
    /// The operands of this expression, in no particular order.
    pub fn children(&self) -> Vec<&Expr> {
        match &self.kind {
            EK::Const(_)
            | EK::FConst(_)
            | EK::EntryReg(_)
            | EK::LabelAddr(_)
            | EK::Str(_)
            | EK::Local(_)
            | EK::Global(_)
            | EK::Func(_)
            | EK::Prev
            | EK::VlaLive(_)
            | EK::ScopeEnd(_)
            | EK::RoundEnd(_) => Vec::new(),
            EK::Asm(a) => a.outputs.iter().chain(&a.inputs).map(|o| &o.expr).collect(),
            EK::AsmBlock(a) => a.input.iter().collect(),
            EK::Alloca(a, ..)
            | EK::Deref(a)
            | EK::Member(a, _)
            | EK::BitField(a, ..)
            | EK::Bits(a, ..)
            | EK::Addr(a)
            | EK::Load(a)
            | EK::Cast(a)
            | EK::Neg(a)
            | EK::BitNot(a)
            | EK::LogNot(a)
            | EK::VaStart(a)
            | EK::VaArg(a) => vec![a],
            EK::Bin(_, a, b)
            | EK::PtrAdd(a, b, _)
            | EK::PtrDiff(a, b, _)
            | EK::LogAnd(a, b)
            | EK::LogOr(a, b)
            | EK::Comma(a, b)
            | EK::Assign(a, b)
            | EK::AssignOp(a, b, _) => vec![a, b],
            EK::Cond(a, b, c) => vec![a, b, c],
            EK::Compound { items, .. } => items.iter().map(|x| &x.1).collect(),
            EK::Call(f, args) => std::iter::once(&**f).chain(args.iter()).collect(),
        }
    }
}

impl Body {
    /// Every expression the body evaluates (the roots, not their operands).
    pub fn exprs(&self) -> impl Iterator<Item = &Expr> {
        self.blocks.iter().flat_map(|b| {
            let ops = b.ops.iter().flat_map(|op| -> Vec<&Expr> {
                match &op.kind {
                    OpKind::Eval(e) => vec![e],
                    OpKind::Init { items, .. } => items.iter().map(|x| &x.1).collect(),
                }
            });
            let term = match &b.term {
                Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => Some(e),
                Term::Jump(_) | Term::Ret(None) | Term::Unreachable => None,
            };
            ops.chain(term)
        })
    }
}

impl Program {
    /// Mark the bytes of an object of type `t` at `off` that hold (part of) a member; what
    /// stays unmarked in `out` is padding.  False if the layout is not known well enough, in
    /// which case every byte counts as data.
    fn mark_data(&self, t: TypeId, off: u32, out: &mut [bool]) -> bool {
        match self.ty(t) {
            Type::Record(r) => {
                let rec = &self.records[*r as usize];
                if !rec.complete {
                    return false;
                }
                if rec.is_union {
                    // Which member is live is not known: no byte is known to be padding.
                    let end = (off + rec.size).min(out.len() as u32);
                    out[off as usize..end as usize].fill(true);
                    return true;
                }
                rec.fields.iter().all(|f| match f.bits {
                    Some(_) => {
                        // The whole storage unit of a bit-field counts.
                        let n = self.size_of(f.ty).unwrap_or(4);
                        let end = (off + f.offset + n).min(out.len() as u32);
                        out[(off + f.offset) as usize..end as usize].fill(true);
                        true
                    }
                    None => self.mark_data(f.ty, off + f.offset, out),
                })
            }
            Type::Array(e, Some(n)) => {
                let Some(size) = self.size_of(*e) else { return false };
                (0..*n).all(|i| self.mark_data(*e, off + i * size, out))
            }
            Type::Array(_, None) => false,
            _ => match self.size_of(t) {
                Some(n) if (off + n) as usize <= out.len() => {
                    out[off as usize..(off + n) as usize].fill(true);
                    true
                }
                _ => false,
            },
        }
    }

    /// The padding of an object of type `t`: (offset, length) of each run of bytes that
    /// belong to no member.  Empty when there is none or the layout is not fully known.
    pub fn padding(&self, t: TypeId) -> Vec<(u32, u32)> {
        let Some(size) = self.size_of(t).filter(|&s| s <= 4096) else {
            return Vec::new();
        };
        let mut data = vec![false; size as usize];
        if !self.mark_data(t, 0, &mut data) {
            return Vec::new();
        }
        let mut out: Vec<(u32, u32)> = Vec::new();
        for (i, _) in data.iter().enumerate().filter(|x| !*x.1) {
            match out.last_mut() {
                Some(last) if last.0 + last.1 == i as u32 => last.1 += 1,
                _ => out.push((i as u32, 1)),
            }
        }
        out
    }

    /// The parameter of function `fid` that the function returns unchanged on every return,
    /// as its source shows: every `return` gives the value of that parameter, and nothing
    /// else in the body refers to the parameter except to read it (so it is never assigned
    /// and its address is never taken).  This is a fact about the source function alone; a
    /// caller's proof may use it because the function is verified against that source.
    pub fn returns_param(&self, fid: u32) -> Option<usize> {
        let f = &self.funcs[fid as usize];
        let body = f.body.as_ref()?;
        if f.opaque
            || f.unsupported.is_some()
            || f.variadic_def
            || !self.is_scalar(f.ty.ret)
            || self.bits(f.ty.ret) != 32
        {
            return None;
        }
        fn strip(p: &Program, e: &Expr) -> Option<u32> {
            match &e.kind {
                EK::Load(x) => match x.kind {
                    EK::Local(k) => Some(k),
                    _ => None,
                },
                // A conversion between 32-bit integers and pointers keeps the value.
                EK::Cast(x) if p.is_scalar(e.ty) && p.is_scalar(x.ty) && !p.is_float(e.ty) && !p.is_float(x.ty) => {
                    (p.bits(e.ty) == 32 && p.bits(x.ty) == 32 && !matches!(p.ty(e.ty), Type::Bool))
                        .then(|| strip(p, x))
                        .flatten()
                }
                _ => None,
            }
        }
        let mut param: Option<u32> = None;
        for b in &body.blocks {
            // Flowing off the end of a function whose value the caller uses is undefined
            // (C11 6.9.1p12): only the returns that give a value count.
            if let Term::Ret(Some(e)) = &b.term {
                let k = strip(self, e)?;
                if param.is_some_and(|q| q != k) {
                    return None;
                }
                param = Some(k);
            }
        }
        let k = param.filter(|&k| (k as usize) < f.nparams)?;
        let l = &f.locals[k as usize];
        if !self.is_scalar(l.ty) || self.is_float(l.ty) || self.bits(l.ty) != 32 || self.is_volatile(l.ty) {
            return None;
        }
        // Any mention of the parameter other than reading its value disqualifies it.
        fn only_read(e: &Expr, k: u32) -> bool {
            match &e.kind {
                EK::Local(j) => *j != k,
                EK::Load(x) if matches!(x.kind, EK::Local(_)) => true,
                EK::Compound { var, .. } if *var == k => false,
                EK::Alloca(_, _, Some(v)) if *v == k => false,
                _ => e.children().into_iter().all(|c| only_read(c, k)),
            }
        }
        let inits = body.blocks.iter().flat_map(|b| b.ops.iter()).any(|op| match &op.kind {
            OpKind::Init { var, .. } => *var == k,
            OpKind::Eval(_) => false,
        });
        (!inits && body.exprs().all(|e| only_read(e, k))).then_some(k as usize)
    }
}

/// A GNU statement expression `({ ... })` whose statements include control flow (a
/// selection, an iteration or a jump statement): in an expression, it stands as the hidden
/// local that holds its value (`EK::Load` of `EK::Local`, the key in
/// `Program::stmt_exprs`), or, if its value is `void`, as that local's (unused) value
/// converted to `void`.  The statements end with the assignment of the value of the last
/// expression statement to that local.  `lower` places the statements in the control-flow
/// graph where the expression is evaluated (see `lower::Lower::hoist`).
#[derive(Clone, Debug)]
pub(crate) struct StmtExpr {
    pub(crate) stmts: Vec<Stmt>,
    pub(crate) void: bool,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Stmt {
    pub kind: SK,
    pub loc: Loc,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum SK {
    Expr(Expr),
    /// Initialise a local: optionally zero it, then store each (offset, value).
    Init {
        var: u32,
        zero: bool,
        items: Vec<(u32, Expr)>,
    },
    Block(Vec<Stmt>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    For(Option<Box<Stmt>>, Option<Expr>, Option<Expr>, Box<Stmt>),
    Switch(Expr, Box<Stmt>),
    /// Inclusive range of values (a single value when both are equal).
    Case(u64, u64),
    Default,
    Break,
    Continue,
    Return(Option<Expr>),
    Goto(Rc<str>),
    Label(Rc<str>),
    Empty,
    /// The rest of a block after the declaration of a variable with GNU C's `cleanup`
    /// attribute: `body` is what follows the declaration up to the end of its block, and
    /// `call` (the attribute's function called with the variable's address) is evaluated
    /// whenever control leaves `body`: by falling out of it, by `break`, `continue` or
    /// `goto` to a place outside it, and by `return` once the value returned is computed
    /// (see `lower`).  Not when a call inside does not return.
    Cleanup {
        call: Expr,
        body: Vec<Stmt>,
    },
}

/// Control-flow graph of a function body.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Body {
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Block {
    pub ops: Vec<Op>,
    pub term: Term,
    /// Coverage point of the terminator.
    pub term_cov: u32,
    pub term_loc: Loc,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Op {
    pub kind: OpKind,
    /// Coverage point id, unique within the program, or `NO_COV` for a synthetic operation.
    pub cov: u32,
    pub loc: Loc,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum OpKind {
    Eval(Expr),
    Init {
        var: u32,
        zero: bool,
        items: Vec<(u32, Expr)>,
    },
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Term {
    Jump(usize),
    Br(Expr, usize, usize),
    /// Cases are inclusive ranges (low, high, target), compared in the type of the controlling expression.
    Switch(Expr, Vec<(u64, u64, usize)>, usize),
    Ret(Option<Expr>),
    /// Falling off the end of a non-void function, or a block not yet terminated.
    Unreachable,
}

/// The program read with other answers to what only the compiler knows (the not_sure
/// answers of some units: `__has_builtin(x)`, `defined(__has_include)`, an `#if` on
/// `__ARM_FEATURE_LDREX`...): a function whose source, or that of what it depends on, may
/// differ between the readings is proved only if it is proved under each (see
/// `verify::readings` and `c::readings`).
#[derive(Clone)]
pub(crate) struct Reading {
    /// Makes the whole program, read so (made when it is verified, one at a time).
    pub prog:
        Rc<dyn Fn() -> Result<Program, String> + Send + Sync + std::panic::RefUnwindSafe + std::panic::UnwindSafe>,
    /// The answers of this reading that differ from the first's, in words
    /// (`__has_builtin(x) is nonzero`).
    pub what: String,
    /// The functions to verify under it, as (name, unit, the answers of this reading that
    /// differ from the first's for it, those of the first): their source, or what their
    /// verification reads of their unit (the callers of a function with internal linkage,
    /// the unit's objects they name), differs.
    pub funcs: Vec<(Rc<str>, u16, String, String)>,
    /// Functions that call some of `funcs`, directly or not, and so may have been verified
    /// following their code: verified again under it where one of those is not proved under
    /// every reading.
    pub callers: Vec<ReadingCaller>,
    /// Indices in the first program of objects whose initializers may change.
    pub data: Vec<usize>,
    /// Every function it changes (of every unit it reads otherwise), as (name, unit).
    pub changed: Vec<(Rc<str>, u16)>,
}

/// See [`Reading::callers`].
#[derive(Clone)]
pub(crate) struct ReadingCaller {
    pub name: Rc<str>,
    pub unit: u16,
    /// The answers of the reading that differ from the first's, for the callees, and
    /// those of the first.
    pub what: String,
    pub first: String,
    /// What it calls of what the reading changes (its `funcs`) or of their callers, as
    /// (name, unit): it is verified again where one of those is not proved under every
    /// reading (or has no code of its own: it was inlined).
    pub direct: Vec<(Rc<str>, u16)>,
    /// Its own source differs under readings of its own unit, which is not the one this
    /// reading reads otherwise: it is not verified under the combinations.
    pub combined: bool,
}

/// Why the code of a translation unit is held to no type-based aliasing rule
/// (`Program::unit_untyped`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Untyped {
    /// A C unit built with `-fno-strict-aliasing`, as its recorded options or the ones
    /// cverif was given for it say: the compiler assumed nothing of the types of its
    /// accesses, and its code may rely on accesses through incompatible types meeting.
    Options,
    /// A Rust unit of a program whose Rust code accesses memory with no type of its own
    /// (`Program::strict_aliasing_off`): Rust has no effective-type rule.
    Rust,
}

/// Per-unit switches for the library functions whose built-in semantics
/// the compiler may use. MAX disables all built-ins, even unlisted ones.
pub(crate) type BuiltinMask = u16;

/// The bit of an output function of the C library in the per-unit record of those that are
/// not the compiler's built-ins (`Program::unit_output_off`): the functions whose calls the
/// compilers turn into calls of simpler ones (see `verify::output_call`).  0 for any other.
pub(crate) fn output_builtin(name: &str) -> BuiltinMask {
    match name {
        "printf" => 1,
        "fprintf" => 2,
        "fputs" => 4,
        "puts" => 8,
        "vprintf" => 16,
        _ => 0,
    }
}

/// The bit of `memcmp`, `strcmp`, `strcpy` and `strchr` in the same record: one for the four,
/// so a unit that turns the built-in of one of them off (`-fno-builtin-strcmp`) is read as
/// turning off all four, which asks no less of the binary (see `c::exec::CEnv::is_library`).
/// 0 for any other.
pub(crate) fn string_builtin(name: &str) -> BuiltinMask {
    match name {
        "memcmp" | "strcmp" | "strcpy" | "strchr" => 32,
        _ => 0,
    }
}

/// The bit of `malloc`, `calloc`, `realloc` and `aligned_alloc` in the same record: one for
/// the four, like the one above, so a unit that turns the built-in of one of them off
/// (`-fno-builtin-malloc`) is read as turning off all four, which asks no less of the binary
/// (see `c::exec::CExec::allocation_alignment`). The effect of `free`
/// on private statics is independent of alignment and has its own bit.
pub(crate) fn alloc_builtin(name: &str) -> BuiltinMask {
    match name {
        "malloc" | "calloc" | "realloc" | "aligned_alloc" => 64,
        "free" => 256,
        _ => 0,
    }
}

/// The bit of `memcpy`, `memmove` and `memset` in the same record: one for the three, like
/// the two above, so a unit that turns the built-in of one of them off
/// (`-fno-builtin-memset`) is read as turning off all three, which asks no less of the
/// binary (see `c::exec::CExec::memory_builtin_on`).  0 for any other.
pub(crate) fn memory_builtin(name: &str) -> BuiltinMask {
    match name {
        "memcpy" | "memmove" | "memset" => 128,
        _ => 0,
    }
}

impl Program {
    /// Is the output function `name` (see [`output_builtin`]) declared as the C library's
    /// wherever the program declares it: with external linkage and the library's type?
    pub(crate) fn output_declared(&self, name: &str) -> bool {
        let word = |t| self.bits(t) == 32 && !self.is_ptr(t);
        let (params, variadic) = match name {
            "printf" => (1, true),
            "fprintf" => (2, true),
            "puts" => (1, false),
            _ => (2, false),
        };
        let mut declared = self.funcs.iter().filter(|f| *f.name == *name).peekable();
        declared.peek().is_some()
            && declared.all(|f| {
                !f.is_static
                    && f.ty.variadic == variadic
                    && f.ty.params.len() == params
                    // (`vprintf`'s list of arguments is whatever the target makes it.)
                    && (f.ty.params.iter().enumerate()).all(|(i, &t)| self.is_ptr(t) || (i == 1 && name == "vprintf"))
                    && word(f.ty.ret)
            })
    }
}

/// The constant-time marks of the source (`cverif.h`), by the function (index of
/// `Program::funcs`) or object (index of `Program::globals`) whose declaration carries them,
/// as a declaration is resolved: a static one of the unit, else the one of external linkage
/// of that name (C11 6.2.2), whose marks add up over the units that declare it.
#[derive(Clone, Debug, Default)]
pub(crate) struct CtMarks {
    /// Functions declared `__attribute__((cverif_constant_time))`.
    pub(crate) constant_time: std::collections::HashSet<u32>,
    /// Parameters declared `cverif_secret` in some declaration of the function: positions.
    pub(crate) secret_params: HashMap<u32, std::collections::BTreeSet<usize>>,
    /// Pointer parameters declared `cverif_public` in some declaration of the function.
    pub(crate) public_params: HashMap<u32, std::collections::BTreeSet<usize>>,
    /// Objects declared `cverif_secret`.
    pub(crate) secret_globals: std::collections::HashSet<u32>,
    /// Objects declared `cverif_public`.
    pub(crate) public_globals: std::collections::HashSet<u32>,
    /// Pointer objects declared `cverif_public` after their `*`.
    pub(crate) public_pointee_globals: std::collections::HashSet<u32>,
}

#[derive(Clone, Default)]
pub struct Program {
    pub types: Vec<Type>,
    // A worker rewriting a loop usually finds every type it needs
    // already interned. Only a new type needs an independent index.
    type_map: Rc<HashMap<Type, TypeId>>,
    pub records: Vec<Record>,
    pub globals: Vec<Global>,
    pub funcs: Vec<Func>,
    /// Leaf functions with implicit register inputs outside the ordinary ABI.
    pub(crate) register_inputs: std::collections::HashSet<u32>,
    pub strings: Vec<Rc<[u8]>>,
    pub files: Vec<String>,
    /// Some declaration carries `__attribute__((may_alias))`: an access through an lvalue of
    /// such a type may alias any other (see [`Program::aliases_all`]).
    pub may_alias: bool,
    /// The attribute `may_alias` was seen where the parser does not attach it to a type
    /// (anywhere but a typedef or the definition of a structure or union): every access
    /// of the program is then taken to alias any other.
    pub(crate) may_alias_untracked: bool,
    /// Variants of types a typedef declared `may_alias`: the variant's id -> the type it is
    /// a variant of (never qualified), and back.
    may_alias_base: HashMap<TypeId, TypeId>,
    may_alias_variants: HashMap<TypeId, TypeId>,
    /// The variants a typedef made of a structure or union type itself (not of an array of
    /// them), by the type: clang follows such a typedef, GCC ignores the attribute there
    /// (`ignoring attributes applied to 'struct s' after definition`).  And their ids.
    may_alias_record_variants: HashMap<TypeId, TypeId>,
    may_alias_clang_only: std::collections::HashSet<TypeId>,
    /// Structures and unions defined with the attribute `may_alias`.
    may_alias_records: std::collections::HashSet<u32>,
    /// Structures and unions with a member declared as an array of a character type written
    /// by its keywords (`char b[8]`, `unsigned char b[8]`, a typedef of such an array; not
    /// `uint8_t b[8]`, whose element type is a typedef's): see [`Program::typeless`].
    pub(crate) typeless_records: std::collections::BTreeSet<u32>,
    /// Translation units, in the order they were parsed: the path of each main file.
    pub units: Vec<String>,
    /// For each translation unit, whether its floating-point expressions may be contracted
    /// (see [`crate::c::FpContract`]).
    pub unit_fp_contract: Vec<crate::c::FpContract>,
    /// For each translation unit, whether nothing says whether its floating-point
    /// expressions may be contracted (its `unit_fp_contract` is then `Fast`, and a proof
    /// that fused a product there is verified again with contraction off).
    pub(crate) unit_fp_contract_guessed: Vec<bool>,
    /// For each translation unit, what its options say about signed overflow: `Some(true)`
    /// where it was built with `-fwrapv` (signed `+`, `-`, `*` and negation wrap around),
    /// `Some(false)` where its options are known and do not say so (overflow is undefined),
    /// None where they are not known (overflow is taken to be undefined, which a proof that
    /// relies on it then says: see `exec::CExec::no_overflow`).
    pub(crate) unit_wrapv: Vec<Option<bool>>,
    /// Rust references use a distinct id from the raw pointer with the
    /// same layout. The key is the target type of the reference.
    pub(crate) rust_refs: HashMap<TypeId, TypeId>,
    /// Rust array wrappers used to name opaque C storage. The size and
    /// alignment allow address operations, but not typed field accesses.
    pub(crate) rust_opaque_storage: std::collections::BTreeSet<TypeId>,
    /// Element type of each thin Rust NonNull scalar.
    pub(crate) rust_non_null: std::collections::BTreeMap<TypeId, TypeId>,
    /// Build-specific empty word of a Rust char with a unit alternative.
    pub(crate) rust_char_empty: Option<u32>,
    /// Empty bit pattern and defining path for a fieldless enum payload.
    pub(crate) rust_enum_empty: std::collections::BTreeMap<TypeId, (u64, String)>,
    /// Byte counts with an explicit native Option<[u8; N]> layout.
    pub(crate) rust_option_arrays: std::collections::BTreeSet<u32>,
    /// Build-specific Ok tag and defining path of the error enum by (Ok, Err) payload types.
    pub(crate) rust_result_niches: std::collections::BTreeMap<(TypeId, TypeId), (u32, String)>,
    /// Explicit build facts and inferred layout assumptions by Rust type.
    pub(crate) rust_layouts: std::collections::BTreeMap<TypeId, String>,
    /// Rust crate expansions supplied as source, for the verification report.
    pub(crate) rust_expansions: Vec<(String, String)>,
    /// Fixed-size Rust array values by element layout.
    pub(crate) rust_arrays: HashMap<TypeId, TypeId>,
    /// Logical tuples for Rust local values, indexed by component types.
    pub(crate) rust_tuples: HashMap<Vec<TypeId>, TypeId>,
    /// Payload identity of Rust Option values, including types with no storage.
    pub(crate) rust_options: std::collections::BTreeMap<TypeId, TypeId>,
    /// The Ready payload of a Rust Poll. Its stored tag is one for Pending.
    pub(crate) rust_polls: std::collections::BTreeMap<TypeId, TypeId>,
    /// Success and error types of Rust Result values.
    pub(crate) rust_results: std::collections::BTreeMap<TypeId, (TypeId, TypeId)>,
    /// The innermost field reached through Rust repr(transparent) wrappers.
    /// Their ABI follows that field even where a one-field C record would differ.
    pub(crate) rust_transparent: std::collections::BTreeMap<TypeId, TypeId>,
    /// Valid discriminants for integer-representation Rust enums.
    pub(crate) rust_enums: std::collections::BTreeMap<TypeId, Vec<u64>>,
    /// Overlapping active fields and calling convention of Rust data enums.
    pub(crate) rust_data_enums: std::collections::BTreeMap<TypeId, crate::rust::variant::Layout>,
    /// Source static definitions for which the initial value could not be read.
    pub(crate) rust_unverified_statics: Vec<String>,
    /// Rust crates that share their name with another crate of the build: the name
    /// their items go by here, and the crate name their symbols have.
    pub(crate) rust_instances: std::collections::BTreeMap<String, String>,
    /// Legacy paths where a value and a module, type or trait share a
    /// name. Items nested inside the value have the same symbol prefix.
    pub(crate) rust_legacy_ambiguous: std::collections::BTreeSet<String>,
    /// Exact legacy method symbol prefixes reconstructed from local
    /// non-generic impls. A default body erases the owner in this format.
    pub(crate) rust_legacy_methods: std::collections::BTreeMap<u32, (String, bool)>,
    /// Legacy symbols erase type arguments. Keep each specialization's
    /// expected prefix and the functions that requested it in this crate.
    pub(crate) rust_legacy_instances: std::collections::BTreeMap<u32, (String, std::collections::BTreeSet<u32>)>,
    /// Rust generic free functions instantiated by other Cargo crates.
    /// A v0 symbol can end with one of these observed caller crate names.
    pub(crate) rust_instantiators: std::collections::BTreeMap<Rc<str>, std::collections::BTreeSet<Rc<str>>>,
    /// Static objects with a Rust-mangled symbol (crate and module path).
    pub(crate) rust_statics: std::collections::BTreeSet<u32>,
    /// Explicit Rust record references, primitive slices and str by function id.
    /// Parameter positions and mutability must survive type erasure.
    pub(crate) rust_input_borrows: std::collections::BTreeMap<u32, Vec<(usize, bool)>>,
    /// Rust functions by id, with the assumptions their proofs need.
    pub(crate) rust: std::collections::BTreeMap<u32, crate::rust::Assumptions>,
    /// For each translation unit, the stack protector its options ask for: `Some(0)` none,
    /// `Some(1)` `-fstack-protector`, `Some(2)` `-all`, `Some(3)` `-strong`, `Some(4)`
    /// `-explicit` (see `target::Flags::stack_protector`); None where the options are not
    /// known (see `verify::Protector`).
    pub(crate) unit_ssp: Vec<Option<u8>>,
    /// For each translation unit, the functions of the C library that are not the
    /// compiler's built-ins there ([`output_builtin`] bits, with [`string_builtin`]'s,
    /// [`alloc_builtin`]'s and [`memory_builtin`]'s; all of them under `-ffreestanding` or
    /// `-fno-builtin`); None where the unit's options are not known.
    pub(crate) unit_output_off: Vec<Option<BuiltinMask>>,
    /// The other readings of the program: for units whose source depends on what only the
    /// compiler knows (not_sure answers), the program read with each other answer that
    /// changes something (see [`Reading`]).  Empty in those programs.
    /// A local rewrite of a function shares this immutable plan, including
    /// each reading's lists of callers and their dependencies.
    pub(crate) readings: Rc<[Reading]>,
    /// Functions whose source depends on more not_sure answers than cverif reads it under,
    /// or that a reading cverif could not read changes: (function, why).  UNSUPPORTED.
    pub(crate) not_sure: Vec<(u32, String)>,
    /// Likewise for initializers the front end could not read every way.
    pub(crate) not_sure_data: Vec<(usize, String)>,
    /// Rust code of the program reads or writes memory with no type of its own (a raw
    /// pointer dereferenced, a reference to bytes read as another type, an `asm!` memory
    /// operand...): set by the Rust front end where it reads such code.  Rust has no
    /// effective-type rule, so the code of every Rust unit of the program is then held to
    /// no type-based aliasing rule (`unit_untyped`); the C units keep their own.
    pub(crate) strict_aliasing_off: bool,
    /// For each translation unit, why its code is held to no type-based aliasing rule, if
    /// it is not (see [`Untyped`]): an access made while a function of such a unit runs
    /// (the innermost, or one it was called or inlined from) may meet an access of any
    /// type, whatever unit made the other (see `exec::CExec::aliasing`).
    pub(crate) unit_untyped: Vec<Option<Untyped>>,
    /// For each translation unit, whether its options are not recorded: whether it was
    /// built with strict aliasing is not known (see `exec::CExec::aliasing`).
    pub(crate) unit_aliasing_guessed: Vec<bool>,
    /// For each translation unit, whether GCC's strict aliasing, its rule beyond ISO C's
    /// effective types included, is known to hold there (see `c::GccFacts::aliasing`):
    /// what that rule lets a proof assume of accesses made in such units only is not
    /// verified again under ISO C's rules alone (see `exec::CExec::aliasing`).
    pub(crate) unit_gcc_aliasing: Vec<bool>,
    /// For each translation unit, the GCC facts taken as known and where they were read
    /// (for the report: `gcc_facts_described`).
    pub(crate) unit_gcc_facts: Vec<super::GccFacts>,
    /// Plain `char` is signed in the unit being parsed (`-fsigned-char`); otherwise it is
    /// the ARM ABI's, unsigned.  Plain `char` is then `signed char` (`SCHAR`) or `unsigned
    /// char` (`UCHAR`): the same representation, value and conversions (C11 6.2.5p15).
    pub(crate) signed_char: bool,
    /// `wchar_t` is `unsigned short` in the unit being parsed (`-fshort-wchar`, see
    /// `target::Target::short_wchar`); otherwise `unsigned int`.
    pub(crate) short_wchar: bool,
    /// How `-fpack-struct` makes the compiler of the unit being parsed lay out its
    /// structures (see `parse::PackStruct`).
    pub(crate) pack_struct: super::parse::PackStruct,
    /// For each function / global, the translation unit that first declared it.  For objects
    /// with internal linkage this is the unit that owns them.
    pub func_unit: Vec<u16>,
    /// For each function with a body, the translation unit that defined it (indexed like
    /// `units`; shorter than `funcs` where functions defined later have no body yet).
    pub(crate) func_def_unit: Vec<Option<u16>>,
    pub global_unit: Vec<u16>,
    /// Number of coverage points allocated.
    pub ncov: u32,
    /// Coverage point -> (function index, location).
    pub cov_info: Vec<(u32, Loc)>,
    /// The flags the source passes to the fortified `printf` functions (`__builtin___snprintf_chk`
    /// and the like), by the name of the plain function; `None` for one that is not a constant.
    pub fortify_flags: std::collections::BTreeSet<(Rc<str>, Option<u32>)>,
    /// Coverage points no execution reaches: an integer constant condition decides against
    /// them, so no code exists for them.  Indexed by coverage point.
    pub cov_dead: Vec<bool>,
    /// Enumerated types are at least as wide as `int` (`-fno-short-enums`, the AAPCS variant
    /// clang uses) instead of the smallest type that fits (`-fshort-enums`, GCC's bare-metal default).
    pub int_enums: bool,
    /// The compiler is known (`Options::toolchain`): `long` is a type of its own, distinct from
    /// `int` for the aliasing rules, as both GCC and clang treat it.  Otherwise `long` is read
    /// as `int`, which assumes less.
    pub distinct_long: bool,
    /// The compiler of the unit being parsed is GCC before 13 (`Some(true)`): once an
    /// enumeration is complete, each of its constants that fits `int` keeps type `int` (the
    /// others have the enumeration's type).  Otherwise (`Some(false)`: GCC 13 and later,
    /// clang, the C23 rule) the constants are all `int` when every value fits `int`, and all
    /// of the enumeration's type when one doesn't.  None where the unit's compiler is not
    /// known: an enumeration the two rules type differently is then refused.
    pub(crate) per_value_enum_consts: Option<bool>,
    /// The compiler of the unit being parsed (`Unknown`: not identified), for what GCC and
    /// clang type differently: a decimal constant above `LLONG_MAX`, `U'x'` and `U"x"`
    /// (`char32_t`), `__builtin_bswap32` (`uint32_t`), a bit-field in `_Generic`.
    pub(crate) parsed_by: super::target::Compiler,
    /// An enumeration the two rules of `per_value_enum_consts` type differently was parsed
    /// (since this was last cleared), or something else GCC and clang type differently
    /// (see `parsed_by`): the unit's reading rests on which compiler built it.
    pub(crate) enum_rule_used: bool,
    /// The compiler whose convention GNU vectors follow in calls, where every C unit of the
    /// program was built by one family (see [`VectorCalls`]).
    pub(crate) vector_calls: VectorCalls,
    /// Functions whose definition (so far) is `__attribute__((weak))`: a strong definition
    /// in this or a later unit takes its place, as the linker's choice does.
    pub(crate) weak_defs: std::collections::HashSet<u32>,
    /// Coverage points of a weak definition a strong one replaced: no code exists for them.
    pub(crate) cov_dropped: std::collections::HashSet<u32>,
    /// While a function is parsed: its GNU statement expressions with control flow inside,
    /// by the hidden local that holds the value (see [`StmtExpr`]).
    pub(crate) stmt_exprs: HashMap<u32, StmtExpr>,
    /// Names of functions declared `_Noreturn` / `__attribute__((noreturn))`.  A name is
    /// not a function: two units may each have a static function of one name, one of
    /// which returns.  Nothing is decided from this set; see `noreturn_fns`.
    pub noreturn: std::collections::HashSet<Rc<str>>,
    /// The functions declared `_Noreturn` / `__attribute__((noreturn))`, by function id:
    /// the function the declaration that carries it declares, as a call is resolved (a
    /// static function of the unit, else the one function of external linkage of that
    /// name).  See `Program::is_noreturn`, the only reader.
    pub(crate) noreturn_fns: std::collections::HashSet<u32>,
    /// Names of functions declared `__attribute__((returns_twice))`.
    pub returns_twice: std::collections::HashSet<Rc<str>>,
    /// Names of functions declared `__attribute__((no_stack_protector))`: no stack protector
    /// is asked for them, whatever the options say.
    pub(crate) no_stack_protector: std::collections::HashSet<Rc<str>>,
    /// Names of functions declared with an `optimize` attribute whose operands name the
    /// stack protector (`__attribute__((optimize("no-stack-protector")))`), or declared
    /// where a `#pragma GCC optimize` that names it is in force, with what GCC, which builds
    /// the function with the options named, is then asked for it: `Some(false)` no
    /// protector, `Some(true)` one, None where its declarations ask for both or what they
    /// ask is not known.  Per unit that declares it so (an index of `units`): what one unit
    /// says of a function is nothing to the unit that defines it.  clang ignores the
    /// attribute and the pragma and goes by the unit's options (see `verify::protector`).
    pub(crate) optimize_ssp: HashMap<Rc<str>, Vec<(u16, Option<bool>)>>,
    /// Names of functions that GCC builds without strict aliasing whatever their unit's
    /// options: declared with an `optimize` attribute that names `no-strict-aliasing`
    /// (`__attribute__((optimize("no-strict-aliasing")))`), or where a `#pragma GCC
    /// optimize` that names it is in force (`target::gcc_optimize_strict_aliasing`), with
    /// the units that declare them so (indices of `units`).  Where GCC is known to have
    /// built the unit that defines such a function, its code is held to no type-based
    /// aliasing rule, like the code of a unit built with `-fno-strict-aliasing`
    /// (`func_untyped`).  clang ignores the attribute and the pragma: of a unit that is
    /// not known to be GCC's, whether it was built with the rule is then not known
    /// (`unit_aliasing_guessed`).
    pub(crate) optimize_untyped: HashMap<Rc<str>, Vec<u16>>,
    /// Names of functions declared with an attribute saying they may be entered from code
    /// the source does not show (`used`, `constructor`, `interrupt`, ...): their callers are
    /// not only the calls of the source (see `callers`).
    pub(crate) entered_elsewhere: std::collections::HashSet<Rc<str>>,
    /// `restrict`-qualified pointer parameters of function definitions: (function, parameter).
    pub restrict_params: std::collections::HashSet<(u32, u32)>,
    /// Names of functions declared `__attribute__((naked))`.
    pub naked: std::collections::HashSet<Rc<str>>,
    /// File-scope `asm` statements: (location, text).
    pub file_asm: Vec<(Loc, String)>,
    /// Objects declared with an attribute that lets the linker or code the unit does not show
    /// see them (`used`, `section`, `retain`, `alias`, ...) or with an asm label, by global id.
    pub(crate) pinned: std::collections::HashSet<u32>,
    /// The symbols of the objects and functions whose address may be a null pointer: those a
    /// declaration of some unit makes weak (`__attribute__((weak))`, `weakref`, a
    /// `#pragma weak` or `_Pragma("weak ...")` of the name), which the link may leave
    /// undefined, at address zero (GCC and clang keep `if (&x)` and `if (f)` for them).
    /// Those declared with an asm label count too: the pragma names the identifier, and
    /// only the symbol is kept.  The address of any other object or function is not null
    /// (C11 6.3.2.3p3), wherever the definition is.  See `Program::may_be_weak`, which is
    /// the only reader: the set alone does not say that a symbol is not weak.
    pub(crate) weak_syms: std::collections::HashSet<Rc<str>>,
    /// The declarations and the weak pragmas of the program's units were read into
    /// `weak_syms`: set by the front ends, where they read a unit (the C parser, which is
    /// given the unit's pragmas with its tokens, `parse::weak_pragmas`; the Rust front end,
    /// see `c::assemble`).  Unset, as in a program made by other means, nothing says which
    /// symbols are weak, and any may be.
    pub(crate) weak_read: bool,
    /// A `#pragma weak` of some unit names a symbol that is not known (`lex::WEAK_ANY`):
    /// any symbol may be weak.
    pub(crate) weak_any: bool,
    /// The strings in attributes of the program (`alias("x")`, `section(".s")`...): an object
    /// of one of these names may be referred to by them.
    pub(crate) attr_names: std::collections::HashSet<Rc<str>>,
    /// The names the function definitions the front end could not read mention: their
    /// identifiers, and the words of their string literals (adjacent literals joined, as in
    /// the text of an `asm`).  Such a body may do anything with an object it names, and with
    /// no other one of internal linkage whose address nothing takes.
    pub(crate) unread_names: std::collections::HashSet<Rc<str>>,
    /// The string literals (indices into `strings`) whose text a not_sure answer may change:
    /// a token of theirs depends on one (`__FILE__` where a header falls back to it for a
    /// `__FILE_NAME__` the compiler may predefine).  In another reading of the source the
    /// literal holds other bytes.
    pub(crate) not_sure_strings: std::collections::HashSet<u32>,
    /// Functions declared `__attribute__((cverif_constant_time))` (see `crate::ct`).
    pub constant_time: std::collections::HashSet<Rc<str>>,
    /// Parameters declared `__attribute__((cverif_secret))` in some declaration of the
    /// function: function name -> positions.
    pub secret_params: HashMap<Rc<str>, std::collections::BTreeSet<usize>>,
    /// Objects declared `__attribute__((cverif_secret))`: their contents are secret.
    pub secret_globals: std::collections::HashSet<Rc<str>>,
    /// Pointer parameters declared `__attribute__((cverif_public))` in some declaration of
    /// the function (the memory they point to holds no secret): function name -> positions.
    pub public_params: HashMap<Rc<str>, std::collections::BTreeSet<usize>>,
    /// Objects declared `__attribute__((cverif_public))`: they never hold a secret.
    pub public_globals: std::collections::HashSet<Rc<str>>,
    /// Pointer objects declared `__attribute__((cverif_public))` after their `*`: the memory
    /// they point to never holds a secret.
    pub public_pointee_globals: std::collections::HashSet<Rc<str>>,
    /// The marks above by function and by object (see [`CtMarks`]): what is read.  A name
    /// is not a function nor an object: two units may each have a static one of a name,
    /// only one of them marked.  The sets of names are still filled, and decide nothing.
    pub(crate) ct_marks: CtMarks,
    /// File-scope type names (`typedef`) of every unit, with the types they name.
    pub typedefs: HashMap<Rc<str>, std::collections::BTreeSet<TypeId>>,
    /// The program was declared freestanding (`Some(false)`) or hosted by the user
    /// (`-ffreestanding`, `-fhosted`), in place of what the image records: library functions
    /// keep their standard meaning only in a hosted program.
    pub hosted: Option<bool>,
    /// The library mode from `--options`, used only if the image supplied
    /// to the verifier has no recorded mode and there is no direct override.
    pub(crate) fallback_hosted: Option<bool>,
    /// Volatile-qualified variants of types: unqualified id -> qualified id and back.
    volatile: HashMap<TypeId, TypeId>,
    unqualified: HashMap<TypeId, TypeId>,
    /// `_Atomic`-qualified variants of types: type (possibly volatile) -> qualified id, and
    /// qualified id -> its unqualified type.
    atomic: HashMap<TypeId, TypeId>,
    atomic_unqualified: HashMap<TypeId, TypeId>,
    /// Types a typedef gave another alignment (`typedef struct {...} T
    /// __attribute__((aligned(1)))`, see [`Program::aligned_of`]): the variant's id -> (the
    /// type it is a variant of, its alignment), and back.
    aligned_types: HashMap<TypeId, (TypeId, u32)>,
    aligned_variants: HashMap<(TypeId, u32), TypeId>,
    /// The structures `untold_pointer` made for a type the operands were read with: record
    /// -> that pointer type (see `untold_read`).
    untold_read: HashMap<u32, TypeId>,
}

impl Program {
    /// Is the function `fid` declared `_Noreturn` / `__attribute__((noreturn))`: does some
    /// declaration of that very function carry it?  Its returning to its caller is then
    /// undefined (C11 6.7.4p8), so a path of the source ends at a call of it.
    ///
    /// Of the function, never of its name: a static function is its unit's own, and what
    /// another unit says of a function of the same name (a static one of its own, or the
    /// external one) is nothing to it.  A function of external linkage is one function in
    /// every unit (6.2.2p2), defined in the program or not (the library's `abort`), so what
    /// one unit's declaration says holds of every call of it:
    ///
    /// - declared `noreturn` where it is called and defined without it in another unit:
    ///   the caller's compiler was told and may have dropped the code after the call; if
    ///   the definition returns, that is undefined, whatever the definition's unit says;
    /// - defined (or declared in one unit) `noreturn` and called through a declaration
    ///   without it: the caller's compiler kept the code after the call, which no defined
    ///   execution reaches, the function being one that shall not return; the path ends at
    ///   the call there too, and that code is not compared.
    ///
    /// Units that see no declaration of the function at all (one with a static function of
    /// that name) do not call it.
    pub(crate) fn is_noreturn(&self, fid: u32) -> bool {
        self.noreturn_fns.contains(&fid)
    }

    /// What is taken as known of GCC in the program's units, for the report's "source read
    /// as" line (None where nothing is): GCC's strict aliasing (with its rule beyond ISO C)
    /// and predefined macros, each with the units it holds in and whether any of it came from
    /// cverif's command line rather than the image's records.
    pub fn gcc_facts_described(&self) -> Option<String> {
        use super::FactSource;
        let n = self.unit_gcc_facts.len();
        let part = |what: &str, of: &dyn Fn(usize) -> Option<FactSource>| -> Option<String> {
            let (mut rec, mut cl) = (0, 0);
            for i in 0..n {
                match of(i) {
                    Some(FactSource::Recorded) => rec += 1,
                    Some(FactSource::CommandLine) => cl += 1,
                    None => {}
                }
            }
            if rec + cl == 0 {
                return None;
            }
            let whence = match (rec, cl) {
                (_, 0) => "from the image's records".to_string(),
                (0, _) => "from cverif's command line (--compiler, --options, --compile-commands)".to_string(),
                (_, c) => format!(
                    "from the image's records, in {c} of them from cverif's command line (--compiler, --options, --compile-commands)"
                ),
            };
            Some(format!("{what} in {} of {n} units ({whence})", rec + cl))
        };
        // (Strict aliasing where it is in force: not in a unit whose options, or cverif's
        // own, turn it off.  What another unit was built with changes nothing here.)
        let parts: Vec<String> = [
            part(
                "GCC's strict aliasing (-O2, -O3, -Os or -fstrict-aliasing; its rule beyond ISO C's effective types included)",
                &|i| (self.unit_gcc_facts[i].aliasing).filter(|_| self.unit_gcc_aliasing.get(i).copied().unwrap_or(false)),
            ),
            part(
                "__FILE_NAME__ defined (GCC 12 or later: the file's base name)",
                &|i| self.unit_gcc_facts[i].file_name,
            ),
            part(
                "__GCC_ATOMIC_TEST_AND_SET_TRUEVAL predefined as 1 (ARM GCC)",
                &|i| self.unit_gcc_facts[i].atomic_trueval,
            ),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    /// Whether the code of function `fid` is held to no type-based aliasing rule: the unit
    /// that defines it (else the one that first declared it) is one of `unit_untyped`, or
    /// is one GCC built and has the function built without the rule (`optimize_untyped`).
    pub(crate) fn func_untyped(&self, fid: u32) -> bool {
        let fid = fid as usize;
        (self.func_def_unit.get(fid).copied().flatten())
            .or_else(|| self.func_unit.get(fid).copied())
            .is_some_and(|u| {
                self.unit_untyped.get(u as usize).is_some_and(|w| w.is_some())
                    || (!self.optimize_untyped.is_empty() && self.func_optimized_untyped(fid, u))
            })
    }

    /// Whether GCC built the function `fid`, of unit `u`, without strict aliasing by an
    /// `optimize` attribute or pragma of that unit (`optimize_untyped`): the unit is one
    /// GCC is known to have built (its records, or `--compiler`).
    fn func_optimized_untyped(&self, fid: usize, u: u16) -> bool {
        self.unit_gcc_facts.get(u as usize).is_some_and(|f| f.gcc.is_some())
            && (self.optimize_untyped.get(&self.funcs[fid].name)).is_some_and(|units| units.contains(&u))
    }

    /// Whether the unit `u` has a function its `optimize` attributes or pragmas would have
    /// GCC build without strict aliasing (`optimize_untyped`).
    pub(crate) fn unit_optimizes_untyped(&self, u: u16) -> bool {
        self.optimize_untyped.values().any(|units| units.contains(&u))
    }

    /// Whether the code of every unit is held to no type-based aliasing rule: the program
    /// as a whole then is (see `exec::effective_aliasing`).
    pub(crate) fn all_untyped(&self) -> bool {
        !self.unit_untyped.is_empty() && self.unit_untyped.iter().all(|w| w.is_some())
    }

    /// The units whose code is held to no type-based aliasing rule while the others keep
    /// theirs, and the functions of the others that are (`optimize_untyped`), for the
    /// report's "aliasing" line: None where no unit and no function is, and where every
    /// unit is (the run as a whole then has none, which the line says by itself).
    pub fn untyped_units_described(&self) -> Option<String> {
        let n = self.unit_untyped.len();
        let count = |why: Untyped| self.unit_untyped.iter().filter(|w| **w == Some(why)).count();
        let (options, rust) = (count(Untyped::Options), count(Untyped::Rust));
        // (The functions of the other units that GCC built without the rule: those the
        // program defines.)
        let funcs = if self.optimize_untyped.is_empty() {
            0
        } else {
            (0..self.funcs.len())
                .filter(|&fid| {
                    self.funcs[fid].body.is_some()
                        && self.func_def_unit.get(fid).copied().flatten().is_some_and(|u| {
                            self.unit_untyped.get(u as usize).is_some_and(|w| w.is_none())
                                && self.func_optimized_untyped(fid, u)
                        })
                })
                .count()
        };
        if options + rust + funcs == 0 || self.all_untyped() {
            return None;
        }
        let mut parts = Vec::new();
        if options > 0 {
            parts.push(format!(
                "{options} of {n} units built with -fno-strict-aliasing (as recorded or given)"
            ));
        }
        if rust > 0 {
            parts.push(format!(
                "{rust} of {n} units in Rust (its code accesses memory with no type of its own: raw pointers and the like)"
            ));
        }
        if funcs > 0 {
            parts.push(format!(
                "{funcs} function{} GCC built without it (optimize(\"no-strict-aliasing\"), by attribute or pragma)",
                if funcs == 1 { "" } else { "s" }
            ));
        }
        Some(format!(
            "none in the code of {}; the {} keep theirs",
            parts.join(", nor of "),
            if options + rust > 0 {
                "other units"
            } else {
                "other functions"
            }
        ))
    }

    /// The compiler the unit `u` is read as built by (Unknown: none is identified, and for
    /// a unit that is not C).
    pub(crate) fn unit_compiler(&self, u: usize) -> super::target::Compiler {
        self.unit_gcc_facts.get(u).map_or(Default::default(), |f| f.compiler)
    }

    /// Whether `__builtin_signbit` gives 1 for a set sign bit in the unit `u`, as clang's
    /// code does (`Some(true)`), or the sign bit in place (`0x80000000`), as GCC's does.
    /// C11 7.12.3.6 asks only for a nonzero value; the value is the compiler's choice, which
    /// the binary's code shows: None where the unit's compiler is not known.
    pub(crate) fn signbit_is_one(&self, u: usize) -> Option<bool> {
        match self.unit_compiler(u) {
            super::target::Compiler::Gcc(..) => Some(false),
            super::target::Compiler::Clang(..) => Some(true),
            super::target::Compiler::Unknown => None,
        }
    }

    /// What the unit `u` is assumed to have been built by, where its reading rests on a
    /// compiler nothing of the unit's own names (`GccFacts::compiler_assumed`).
    pub(crate) fn assumed_compiler(&self, u: usize) -> Option<super::target::Compiler> {
        self.unit_gcc_facts
            .get(u)
            .filter(|f| f.compiler_assumed)
            .map(|f| f.compiler)
    }

    /// Where the function `fid` is read with `long` as `int` (`distinct_long`: the compiler
    /// of some C unit is not identified, and the units share their types) although the
    /// compiler of its own unit is identified, and has the two as two types: the units
    /// whose compiler is not identified, as a reason names them ("a.c and of 2 other
    /// units").  None for a function of one of those units (read so on its own too), of a
    /// unit that is not C, and where `long` is a type of its own.
    ///
    /// That reading is wider than the unit's own: every execution its compiler's reading
    /// defines is defined in it, with the same result (what tells the two types apart makes
    /// executions undefined, as an access to an `int` through a `long` is, and nothing that
    /// has another value for it is answered: `long_not_told`, `untold_pointer`).  So what is
    /// proved under it is proved; a difference found under it may be one of an execution
    /// the unit's compiler was free to ignore (see `verify::long_as_int_unsettles`).
    pub(crate) fn long_as_int_though_told(&self, fid: u32) -> Option<String> {
        use super::target::{Compiler, CompilerBy};
        if self.distinct_long {
            return None;
        }
        let unit = (self.func_def_unit.get(fid as usize).copied().flatten())
            .or_else(|| self.func_unit.get(fid as usize).copied())?;
        // (A unit whose compiler nobody was asked about, `Told`, is not C.)
        let c_unit = |f: &super::GccFacts| f.compiler_by != CompilerBy::Told;
        let own = self.unit_gcc_facts.get(unit as usize)?;
        if !c_unit(own) || own.compiler == Compiler::Unknown {
            return None;
        }
        let unknown: Vec<&str> = (self.unit_gcc_facts.iter().enumerate())
            .filter(|(_, f)| c_unit(f) && f.compiler == Compiler::Unknown)
            .filter_map(|(u, _)| self.units.get(u).map(String::as_str))
            .collect();
        let first = unknown.first()?;
        Some(match unknown.len() - 1 {
            0 => first.to_string(),
            1 => format!("{first} and of one other unit"),
            n => format!("{first} and of {n} other units"),
        })
    }

    /// How the compiler of each C unit is known, for the report's "source read as" line:
    /// None where every unit's is what the image names as a whole and none rests on it.
    pub fn compilers_described(&self) -> Option<String> {
        use super::target::{Compiler, CompilerBy};
        // (A unit whose compiler nobody was asked about, `Told`, is not C, or is a caller's
        // of the library that set it.)
        let units: Vec<&super::GccFacts> = (self.unit_gcc_facts.iter())
            .filter(|f| f.compiler_by != CompilerBy::Told)
            .collect();
        let n = units.len();
        let count = |by: CompilerBy| units.iter().filter(|f| f.compiler_by == by).count();
        let (rec, cl) = (count(CompilerBy::Record), count(CompilerBy::CommandLine));
        let assumed = units.iter().filter(|f| f.compiler_assumed).count();
        let unknown = (units.iter())
            .filter(|f| f.compiler == Compiler::Unknown && f.compiler_by == CompilerBy::Image)
            .count();
        let mut parts = Vec::new();
        if rec > 0 {
            let mut names: Vec<String> = (units.iter())
                .filter(|f| f.compiler_by == CompilerBy::Record)
                .map(|f| f.compiler.name())
                .collect();
            names.sort();
            names.dedup();
            parts.push(format!("{rec} by its own debug record ({})", names.join(", ")));
        }
        if cl > 0 {
            parts.push(format!("{cl} by --compiler"));
        }
        if assumed > 0 {
            parts.push(format!(
                "{assumed} assumed (no record of its own, and its source depends on the compiler: the only one \
                 the image names is taken, see assumptions)"
            ));
        }
        if unknown > 0 {
            // (Which: the first, since nothing else names it where every function is proved.)
            let first = (self.units.iter().zip(&self.unit_gcc_facts))
                .find(|(_, f)| f.compiler == Compiler::Unknown && f.compiler_by == CompilerBy::Image)
                .map_or("", |(u, _)| u.as_str());
            let which = match unknown - 1 {
                _ if first.is_empty() => String::new(),
                0 => format!("{first}: "),
                1 => format!("{first} and one other: "),
                n => format!("{first} and {n} others: "),
            };
            parts.push(format!(
                "{unknown} not known ({which}no record of its own, and the image names no one compiler: --compiler)"
            ));
        }
        (rec + cl + assumed + unknown > 0 && n > 0)
            .then(|| format!("the compiler of {n} C units: {}", parts.join(", ")))
    }

    /// The assumption `compilers_described` names, for the run's assumptions: None where no
    /// unit's reading rests on a compiler that is only assumed.
    pub fn assumed_compilers_described(&self) -> Option<String> {
        let units: Vec<(&String, &super::GccFacts)> = (self.units.iter().zip(&self.unit_gcc_facts))
            .filter(|(_, f)| f.compiler_assumed)
            .collect();
        let (_, first) = units.first()?;
        let mut names: Vec<&str> = units.iter().map(|(u, _)| u.as_str()).collect();
        let more = names.len().saturating_sub(4);
        names.truncate(4);
        Some(format!(
            "{} built {} unit(s) whose source depends on the compiler and that have no record of their own ({}{}): \
             the only compiler the image names, which says nothing of an object that kept no record (clang's with \
             -Qn or -fno-ident and without -g, any whose .comment was stripped); --compiler names it instead, \
             and a unit built with -g records its own",
            first.compiler.name(),
            units.len(),
            names.join(", "),
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            }
        ))
    }

    /// Where cverif's command line says otherwise than a unit's records of the facts
    /// `gcc_facts_described` names: the records are taken.
    pub fn build_fact_notes(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for n in self.unit_gcc_facts.iter().flat_map(|f| &f.notes) {
            if !v.contains(n) {
                v.push(n.clone());
            }
        }
        v
    }

    /// The type of plain `char` in the unit being parsed (see `signed_char`).
    pub(crate) fn plain_char(&self) -> TypeId {
        if self.signed_char { SCHAR } else { UCHAR }
    }

    pub fn new() -> Program {
        let mut p = Program::default();
        let base = [
            Type::Void,
            Type::Bool,
            Type::Int {
                size: 1,
                signed: false,
                long: false,
            },
            Type::Int {
                size: 1,
                signed: true,
                long: false,
            },
            Type::Int {
                size: 2,
                signed: true,
                long: false,
            },
            Type::Int {
                size: 2,
                signed: false,
                long: false,
            },
            Type::Int {
                size: 4,
                signed: true,
                long: false,
            },
            Type::Int {
                size: 4,
                signed: false,
                long: false,
            },
            Type::Int {
                size: 8,
                signed: true,
                long: false,
            },
            Type::Int {
                size: 8,
                signed: false,
                long: false,
            },
            Type::Float { size: 4 },
            Type::Float { size: 8 },
            Type::Int {
                size: 4,
                signed: true,
                long: true,
            },
            Type::Int {
                size: 4,
                signed: false,
                long: true,
            },
        ];
        for t in base {
            p.intern(t);
        }
        // Keep UINT as the canonical id returned by interning this structure.
        let rust_char = p.distinct_copy(UINT);
        debug_assert_eq!(rust_char, RUST_CHAR);
        for (index, raw) in RUST_NONZERO_BASES.into_iter().enumerate() {
            let id = p.distinct_copy(raw);
            debug_assert_eq!(id, RUST_NONZERO_START + index as TypeId);
        }
        p
    }

    pub fn intern(&mut self, t: Type) -> TypeId {
        if let Some(&id) = self.type_map.get(&t) {
            return id;
        }
        let id = self.types.len() as TypeId;
        self.types.push(t.clone());
        Rc::make_mut(&mut self.type_map).insert(t, id);
        id
    }

    /// The volatile-qualified variant of `t`: a distinct id with the same structure.  Only lvalues
    /// and pointees carry it; values always have the unqualified type.
    pub fn volatile_of(&mut self, t: TypeId) -> TypeId {
        if self.unqualified.contains_key(&t) {
            return t;
        }
        // (`volatile` on an `_Atomic` type: the atomic variant of the volatile type.)
        if let Some(&u) = self.atomic_unqualified.get(&t) {
            let v = self.volatile_of(u);
            return self.atomic_of(v);
        }
        if let Some(&v) = self.volatile.get(&t) {
            return v;
        }
        let ty = match self.ty(t).clone() {
            // Qualifying an array qualifies its elements.
            Type::Array(e, n) => Type::Array(self.volatile_of(e), n),
            other => other,
        };
        let id = self.types.len() as TypeId;
        self.types.push(ty);
        self.volatile.insert(t, id);
        self.unqualified.insert(id, t);
        id
    }

    pub fn is_volatile(&self, t: TypeId) -> bool {
        self.unqualified.contains_key(&t)
    }

    /// The `_Atomic`-qualified variant of `t` (C11 6.7.3): a distinct id with the same
    /// structure, volatile if `t` is.  Only lvalues and pointees carry it, as `volatile`;
    /// [`Program::unqual`] removes both.  An access to an object through it is an atomic
    /// access (sequentially consistent, C11 6.2.6.1p9, 6.5.16.2p3), which `c::exec` does not
    /// model and refuses; the atomic built-ins reach the object through the unqualified
    /// type.  Its layout is the unqualified type's: where a compiler gives the atomic type
    /// another (a structure whose size is not its alignment), the parser refuses it.
    pub fn atomic_of(&mut self, t: TypeId) -> TypeId {
        if self.atomic_unqualified.contains_key(&t) {
            return t;
        }
        if let Some(&a) = self.atomic.get(&t) {
            return a;
        }
        let ty = match self.ty(t).clone() {
            // An array type is not atomic, its elements are (C11 6.7.3p9 for qualifiers).
            Type::Array(e, n) => Type::Array(self.atomic_of(e), n),
            other => other,
        };
        let base = self.unqual_cv(t);
        let id = self.types.len() as TypeId;
        self.types.push(ty);
        if self.is_volatile(t) {
            self.unqualified.insert(id, base);
        }
        self.atomic.insert(t, id);
        self.atomic_unqualified.insert(id, base);
        id
    }

    /// Is `t` `_Atomic`-qualified (an array: its elements)?
    pub fn is_atomic(&self, t: TypeId) -> bool {
        self.atomic_unqualified.contains_key(&t)
    }

    /// Is an object declared with type `t` itself volatile: `t`, or the element type of an
    /// array `t` (qualifying an array qualifies its elements, C11 6.7.3p9)?  Not a pointer to
    /// volatile: `volatile uint32_t *const regs[]` is a table of constant pointers, an ordinary
    /// constant object, whatever the objects it points to are.
    pub fn object_is_volatile(&self, mut t: TypeId) -> bool {
        while let Type::Array(e, _) = self.ty(t) {
            if self.is_volatile(t) {
                return true;
            }
            t = *e;
        }
        self.is_volatile(t)
    }

    /// The variant of structure, union or array type `t` that a typedef declared with the
    /// attribute `aligned(align)` names: GCC's documented rule for `aligned` on a typedef
    /// ("Common Type Attributes": as part of a typedef it can both increase and decrease
    /// the alignment), which clang follows.  The variant is the same type in everything but
    /// its alignment: the same structure (members, their offsets, `sizeof`), compatible with
    /// it, an object of the one may be accessed through the other; only what places an
    /// object of the type changes: its offset as a member of another structure, the stride
    /// and alignment of an array of it, `_Alignof`, and the alignment an access through a
    /// pointer to it may rely on (C11 6.3.2.3p7, see `c::exec`).  Not where the calling
    /// convention puts an argument of the type: that is its natural alignment (see
    /// [`Program::natural_align_of`]).
    ///
    /// A distinct id with the same `Type` (as the qualified variants): code that matches on
    /// the type sees the structure, [`Program::align_of`] sees the alignment, and
    /// [`Program::unaligned`] gives the type it is a variant of.  `t` must not be qualified.
    pub(crate) fn aligned_of(&mut self, t: TypeId, align: u32) -> TypeId {
        let base = self.unaligned(t);
        if self.align_of(base) == align {
            return base;
        }
        if let Some(&v) = self.aligned_variants.get(&(base, align)) {
            return v;
        }
        let id = self.types.len() as TypeId;
        self.types.push(self.ty(base).clone());
        self.aligned_types.insert(id, (base, align));
        self.aligned_variants.insert((base, align), id);
        id
    }

    /// A new id for the structure of `t` that is no other type (see `parse::typedef_type`).
    pub(crate) fn distinct_copy(&mut self, t: TypeId) -> TypeId {
        let id = self.types.len() as TypeId;
        self.types.push(self.ty(t).clone());
        id
    }

    /// `t` (unqualified) without the alignment a typedef gave it (see [`Program::aligned_of`]).
    pub(crate) fn unaligned(&self, t: TypeId) -> TypeId {
        let t = self.unqual(t);
        self.aligned_types.get(&t).map_or(t, |&(base, _)| base)
    }

    /// The alignment of `t` as the calling convention sees it: an argument of a type a
    /// typedef gave another alignment is passed as one of the type itself (the AAPCS places
    /// an argument by its natural alignment; GCC and clang both pass a structure of
    /// alignment 4 that a typedef aligns to 8 in the next register, and one of alignment 8
    /// that a typedef aligns to 1 in an even pair, and `va_arg` takes them so).
    pub(crate) fn natural_align_of(&self, t: TypeId) -> u32 {
        self.align_of(self.unaligned(t))
    }

    pub fn unqual(&self, t: TypeId) -> TypeId {
        let t = self.unqual_cv(t);
        if !self.may_alias {
            return t;
        }
        self.may_alias_base.get(&t).copied().unwrap_or(t)
    }

    /// `t` without `volatile` and `_Atomic`, still the `may_alias` variant if it is one.
    fn unqual_cv(&self, t: TypeId) -> TypeId {
        (self.atomic_unqualified.get(&t))
            .or_else(|| self.unqualified.get(&t))
            .copied()
            .unwrap_or(t)
    }

    /// May the address of the object or function whose symbol is `sym` be a null pointer:
    /// is it weak for some declaration or pragma (see `weak_syms`), or is that not known
    /// (`weak_read`, `weak_any`)?  False only for a symbol of a program whose declarations
    /// and pragmas were all read and make it weak nowhere.
    pub(crate) fn may_be_weak(&self, sym: &str) -> bool {
        !self.weak_read || self.weak_any || self.weak_syms.contains(sym)
    }

    /// A `#pragma weak` of a unit names `name` (`lex::WEAK_ANY`: a symbol that is not
    /// known).
    pub(crate) fn weak_pragma(&mut self, name: &str) {
        if name == super::lex::WEAK_ANY {
            self.weak_any = true;
        } else if !name.is_empty() {
            self.weak_syms.insert(name.into());
        }
    }

    /// The type a declaration with the attribute `may_alias` gives, for the type `t` it
    /// declares: a distinct id with the same structure (as the qualified variants), which
    /// [`Program::unqual`] turns back into `t`, so values, conversions and layout are those
    /// of `t`; only lvalues and pointees carry it.
    ///
    /// GCC and clang both give the attribute to the declared type alone: a typedef of a
    /// pointer type marks the pointer, not what it points to.  An array is marked through
    /// its elements.  A typedef of a structure or union type is clang's alone (see
    /// `may_alias_clang_only`); an array of them is both compilers'.  A function type is
    /// never accessed as an object: the attribute changes nothing there.
    ///
    /// `deep`: where the attribute is written does not tell which type it belongs to (the
    /// standard attribute syntax, `[[gnu::may_alias]]`): a pointer and what it points to
    /// are both marked, for both compilers, and a function type makes the program count as
    /// using `may_alias` everywhere.
    pub(crate) fn may_alias_of(&mut self, t: TypeId, deep: bool) -> TypeId {
        self.may_alias_variant(t, deep, false)
    }

    fn may_alias_variant(&mut self, t: TypeId, deep: bool, element: bool) -> TypeId {
        self.may_alias = true;
        // (An array is qualified through its elements: they carry the mark the same way.)
        if let Type::Array(e, n) = self.ty(t).clone() {
            let e = self.may_alias_variant(e, deep, true);
            return self.intern(Type::Array(e, n));
        }
        let mut base = self.unqual_cv(t);
        let both = deep || element;
        if self.may_alias_base.contains_key(&base) {
            if !(both && self.may_alias_clang_only.contains(&base)) {
                return t;
            }
            // (clang's variant of a structure, now marked for GCC too.)
            base = self.may_alias_base[&base];
        }
        let base = match self.ty(base).clone() {
            Type::Void => return t,
            Type::Func(_) => {
                self.may_alias_untracked |= deep;
                return t;
            }
            Type::Ptr(e) if deep => {
                let e = self.may_alias_variant(e, deep, false);
                self.intern(Type::Ptr(e))
            }
            _ => base,
        };
        let clang_only = !both && matches!(self.ty(base), Type::Record(_));
        let known = match clang_only {
            true => self.may_alias_record_variants.get(&base),
            false => self.may_alias_variants.get(&base),
        };
        let mut v = match known {
            Some(&v) => v,
            None => {
                let id = self.types.len() as TypeId;
                self.types.push(self.ty(base).clone());
                self.may_alias_base.insert(id, base);
                if clang_only {
                    self.may_alias_record_variants.insert(base, id);
                    self.may_alias_clang_only.insert(id);
                } else {
                    self.may_alias_variants.insert(base, id);
                }
                id
            }
        };
        if self.is_volatile(t) {
            v = self.volatile_of(v);
        }
        if self.is_atomic(t) {
            v = self.atomic_of(v);
        }
        v
    }

    /// `t` with no `may_alias` at any depth: what `t` is compared by where two types are
    /// asked whether they are the same (`_Generic`, `__builtin_types_compatible_p`), which
    /// the attribute does not change.
    pub(crate) fn without_may_alias(&mut self, t: TypeId) -> TypeId {
        if !self.may_alias {
            return t;
        }
        let base = self.unqual(t);
        let mut plain = match self.ty(base).clone() {
            Type::Ptr(e) => {
                let e = self.without_may_alias(e);
                self.intern(Type::Ptr(e))
            }
            Type::Array(e, n) => {
                let e = self.without_may_alias(e);
                self.intern(Type::Array(e, n))
            }
            Type::Func(f) => {
                let mut f = (*f).clone();
                f.ret = self.without_may_alias(f.ret);
                for i in 0..f.params.len() {
                    f.params[i] = self.without_may_alias(f.params[i]);
                }
                self.intern(Type::Func(Rc::new(f)))
            }
            _ => base,
        };
        if self.is_volatile(t) {
            plain = self.volatile_of(plain);
        }
        if self.is_atomic(t) {
            plain = self.atomic_of(plain);
        }
        plain
    }

    /// The structure or union `r` is defined with the attribute `may_alias`.
    pub(crate) fn set_record_may_alias(&mut self, r: u32) {
        self.may_alias = true;
        self.may_alias_records.insert(r);
    }

    /// May an access through an lvalue of type `t`, or along a path that starts at an object
    /// of type `t`, alias an access of any type (GCC's `may_alias`: such an lvalue is treated
    /// as one of character type, C11 6.5p7)?  So for a type declared `may_alias`, a structure
    /// or union defined with the attribute, and an array or a structure that holds one of
    /// those structures or an array of marked elements at any depth (the access may then go
    /// through that member).  A GNU vector counts too: clang gives an access to a vector, or
    /// to one of its lanes, no type at all.
    ///
    /// A member that itself has a marked scalar or pointer type does not make its structure
    /// count: both compilers reach it by the structure's path, as they do a member of
    /// character type (see [`Program::char_like`]).  It does make a union count.
    ///
    /// This is what either compiler takes to alias everything; see
    /// [`Program::aliases_all_for`] for GCC's reading alone.
    pub fn aliases_all(&self, t: TypeId) -> bool {
        self.aliases_all_for(t, false)
    }

    /// [`Program::aliases_all`], for accesses made in code GCC is known to have built with
    /// strict aliasing where `gcc`.  These do not count there: a GNU vector (GCC gives it
    /// the alias set of its lanes, see [`Program::vector_lane`]), a typedef of a structure
    /// or union type (GCC ignores the attribute), and a member that is an array of marked
    /// scalars (reached by the structure's path).  Inside a union they all count.
    pub(crate) fn aliases_all_for(&self, t: TypeId, gcc: bool) -> bool {
        self.may_alias && (self.may_alias_untracked || self.aliases_all_at(t, gcc, 0))
    }

    /// Is `t` itself a `may_alias` variant of a type (not an array of them)?
    pub(crate) fn is_may_alias(&self, t: TypeId) -> bool {
        self.may_alias && self.may_alias_base.contains_key(&self.unqual_cv(t))
    }

    /// Is `t` a scalar or pointer type declared `may_alias`: as a member of a structure
    /// reached through that structure, it is accessed like a member of character type.
    pub(crate) fn char_like(&self, t: TypeId) -> bool {
        let t = self.unqual_cv(t);
        self.may_alias_base.contains_key(&t) && !matches!(self.ty(t), Type::Record(_))
    }

    /// Does the member type `t` leave its structure an ordinary one (see `aliases_all`)?
    fn char_like_member(&self, mut t: TypeId, gcc: bool) -> bool {
        while gcc && let Type::Array(e, _) = self.ty(self.unqual_cv(t)) {
            t = *e;
        }
        self.char_like(t)
    }

    fn aliases_all_at(&self, t: TypeId, gcc: bool, depth: u32) -> bool {
        let t = self.unqual_cv(t);
        if self.may_alias_base.contains_key(&t) && !(gcc && self.may_alias_clang_only.contains(&t)) {
            return true;
        }
        match self.ty(t) {
            Type::Array(e, _) => self.aliases_all_at(*e, gcc, depth),
            Type::Record(r) if self.records[*r as usize].vector => !gcc,
            Type::Record(r) => {
                let rec = &self.records[*r as usize];
                // (What a union holds counts as widely as it can: its members share their
                // bytes, and nothing is assumed of which one an access goes through.)
                let gcc = gcc && !rec.is_union;
                self.may_alias_records.contains(r)
                    || depth >= 16
                    || (rec.fields.iter()).any(|f| {
                        !(!rec.is_union && self.char_like_member(f.ty, gcc))
                            && self.aliases_all_at(f.ty, gcc, depth + 1)
                    })
            }
            _ => false,
        }
    }

    /// [`Program::aliases_all_for`] for an access to the bytes `lo..hi` of an object of
    /// type `t`, reached by a path of members: only what covers one of those bytes counts
    /// (a member next to a vector, or next to a `may_alias` structure, is an access like
    /// any other for both compilers).
    pub(crate) fn aliases_all_within(&self, t: TypeId, (lo, hi): (u32, u32), gcc: bool) -> bool {
        self.may_alias && (self.may_alias_untracked || self.aliases_all_in(t, (lo, hi), gcc, 0))
    }

    fn aliases_all_in(&self, t: TypeId, (lo, hi): (u32, u32), gcc: bool, depth: u32) -> bool {
        let t = self.unqual_cv(t);
        let Type::Record(r) = self.ty(t) else {
            return self.aliases_all_at(t, gcc, depth);
        };
        let rec = &self.records[*r as usize];
        let marked = self.may_alias_base.contains_key(&t) && !(gcc && self.may_alias_clang_only.contains(&t));
        if marked || rec.vector || self.may_alias_records.contains(r) || depth >= 16 {
            return self.aliases_all_at(t, gcc, depth);
        }
        if rec.is_union {
            return self.aliases_all_at(t, gcc, depth);
        }
        rec.fields.iter().any(|f| {
            if self.char_like_member(f.ty, gcc) {
                return false;
            }
            // (A bit-field's place is counted in another way: it covers anything.)
            if f.bits.is_some() {
                return self.aliases_all_at(f.ty, gcc, depth + 1);
            }
            let end = match self.size_of(f.ty) {
                Some(n) if n > 0 => f.offset.saturating_add(n),
                _ => u32::MAX,
            };
            end > lo
                && f.offset < hi
                && self.aliases_all_in(f.ty, (lo.saturating_sub(f.offset), hi - f.offset), gcc, depth + 1)
        })
    }

    /// Does GCC give the type `t` the alias set of a character type ("typeless storage")?
    /// It does for an array whose element type is `char`, `signed char` or `unsigned char`
    /// itself (not a typedef of one), and for every array, structure and union that holds
    /// such an array: an access GCC reads with the alias set of such a structure or union
    /// conflicts with an access of any type.  (A member of character type that is no array
    /// does not make its structure one.)  Known for structures and unions, by their members.
    ///
    /// Only GCC 14.3 and later do (`target::gcc_char_array_typeless`): what this says counts
    /// for accesses made in units such a GCC built, see [`Program::unit_typeless`].
    pub(crate) fn typeless(&self, t: TypeId) -> bool {
        self.typeless_at(t, 0)
    }

    /// Whether the GCC that built unit `u` gives the types of [`Program::typeless`] the
    /// alias set of a character type; None where its version does not tell (a snapshot
    /// named without its date).  For units GCC is known to have built with strict aliasing
    /// (`unit_gcc_aliasing`); of another unit nothing of GCC's is taken anyway.
    pub(crate) fn unit_typeless(&self, u: usize) -> Option<bool> {
        self.unit_gcc_facts.get(u).and_then(|f| f.char_array_typeless)
    }

    /// Whether some unit GCC built with strict aliasing may be one whose GCC gives the
    /// types of [`Program::typeless`] the alias set of a character type.  For the rules
    /// between an access and a declared object, which may be of two units: a type that may
    /// be read so by either is taken to reach any object.
    pub(crate) fn typeless_somewhere(&self) -> bool {
        (0..self.unit_gcc_aliasing.len()).any(|u| self.unit_gcc_aliasing[u] && self.unit_typeless(u) != Some(false))
    }

    fn typeless_at(&self, t: TypeId, depth: u32) -> bool {
        let t = self.unqual(t);
        match self.ty(t) {
            Type::Array(e, _) => self.typeless_at(*e, depth),
            Type::Record(r) => {
                depth >= 16
                    || self.typeless_records.contains(r)
                    || (self.records[*r as usize].fields.iter())
                        .any(|f| f.bits.is_none() && self.typeless_at(f.ty, depth + 1))
            }
            _ => false,
        }
    }

    /// The type of the lanes of the GNU vector type `t` (or of an array of such vectors).
    pub(crate) fn vector_lane(&self, mut t: TypeId) -> Option<TypeId> {
        loop {
            match self.ty(self.unqual(t)) {
                Type::Array(e, _) => t = *e,
                Type::Record(r) if self.records[*r as usize].vector => {
                    let Type::Array(lane, _) = self.ty(self.records[*r as usize].fields[0].ty) else {
                        return None;
                    };
                    return Some(*lane);
                }
                _ => return None,
            }
        }
    }

    /// What the cache key says of `may_alias`: the variants (with whether clang alone
    /// follows each) and the records, in order.
    pub(crate) fn may_alias_key(&self) -> (bool, Vec<(TypeId, TypeId, bool)>, Vec<u32>) {
        let mut variants: Vec<_> = (self.may_alias_base.iter())
            .map(|(&v, &b)| (v, b, self.may_alias_clang_only.contains(&v)))
            .collect();
        variants.sort_unstable();
        let mut records: Vec<_> = self.may_alias_records.iter().copied().collect();
        records.sort_unstable();
        (self.may_alias_untracked, variants, records)
    }

    /// Bits of an object of type `t` that hold a value (as opposed to padding): bit ranges
    /// (first bit, length) relative to the start of the object.
    pub fn value_bits(&self, t: TypeId, base: u32, out: &mut Vec<(u32, u32)>) {
        match self.ty(t) {
            Type::Array(e, n) => {
                let es = self.size_of(*e).unwrap_or(0);
                for i in 0..n.unwrap_or(0) {
                    self.value_bits(*e, base + i * es * 8, out);
                }
            }
            Type::Record(r) => {
                for f in &self.records[*r as usize].fields {
                    match f.bits {
                        Some((bit, w)) => out.push((base + f.offset * 8 + bit as u32, w as u32)),
                        None => self.value_bits(f.ty, base + f.offset * 8, out),
                    }
                }
            }
            _ => out.push((base, self.size_of(t).unwrap_or(0) * 8)),
        }
    }

    /// Per-byte masks of the value bits of an object of type `t`.
    pub fn value_mask(&self, t: TypeId) -> Vec<u8> {
        let mut m = vec![0u8; self.size_of(t).unwrap_or(0) as usize];
        let mut ranges = Vec::new();
        self.value_bits(t, 0, &mut ranges);
        for (first, len) in ranges {
            for b in first..first + len {
                if let Some(x) = m.get_mut(b as usize / 8) {
                    *x |= 1 << (b % 8);
                }
            }
        }
        m
    }

    pub fn ty(&self, id: TypeId) -> &Type {
        &self.types[id as usize]
    }

    pub fn ptr_to(&mut self, t: TypeId) -> TypeId {
        self.intern(Type::Ptr(t))
    }

    /// Whether the type `t` is, or is made of (through pointers, arrays and function types),
    /// a 4-byte integer type in a program that reads `long` as `int` (`distinct_long`): the
    /// type the compiler has there may be the other of the two, so whether `t` is the same
    /// type as another one that reads alike is not known.
    pub(crate) fn long_not_told(&self, t: TypeId) -> bool {
        if self.distinct_long {
            return false;
        }
        let (mut todo, mut seen) = (vec![t], 0);
        while let Some(t) = todo.pop() {
            seen += 1;
            match self.ty(self.unqual(t)) {
                _ if seen > 64 => return true,
                Type::Int { size: 4, .. } => return true,
                Type::Ptr(to) | Type::Array(to, _) => todo.push(*to),
                Type::Func(f) => {
                    todo.push(f.ret);
                    todo.extend(f.params.iter().copied());
                }
                _ => {}
            }
        }
        false
    }

    /// The type of a conditional expression whose second and third operands are two
    /// pointers, where cverif does not know which type its compiler gave it: a pointer to a
    /// structure of its own that is never completed.  Its value is converted, compared and
    /// copied as any pointer's is, and nothing is made of what it points to (`untold`).
    ///
    /// C gives the expression a type where the two point to compatible types (C11
    /// 6.5.15p6).  Where they do not, GCC (before 14, or with `-fpermissive`) and clang warn
    /// and give it the type `void *`: `(c ? p : q) + 1` then steps by one byte, and
    /// `sizeof *(c ? p : q)` is 1.  Two types cverif reads as one because `long` is read as
    /// `int` (`long_not_told`) may be two such types: `read` is then the pointer type the
    /// two are read with (see `untold_read`), and each such type has a structure of its own.
    pub(crate) fn untold_pointer(&mut self, read: Option<TypeId>) -> TypeId {
        let made = (0..self.records.len() as u32).find(|r| {
            self.records[*r as usize].name.as_deref() == Some(UNTOLD_POINTEE)
                && self.untold_read.get(r).copied() == read
        });
        let r = match made {
            Some(r) => r,
            None => {
                self.records.push(Record {
                    name: Some(UNTOLD_POINTEE.into()),
                    is_union: false,
                    vector: false,
                    fields: Vec::new(),
                    size: 0,
                    align: 1,
                    complete: false,
                    zero_width: Vec::new(),
                    bit_runs: Vec::new(),
                    anon: Vec::new(),
                });
                let r = self.records.len() as u32 - 1;
                self.untold_read.extend(read.map(|t| (r, t)));
                r
            }
        };
        let t = self.intern(Type::Record(r));
        self.ptr_to(t)
    }

    /// The pointer type the operands of a conditional expression of type `t` (an
    /// `untold_pointer`) were read with, where they read alike.  It is the type of the
    /// expression wherever the two were one type to their compiler, which a use that no
    /// compiler accepts of a `void *` says they were: a call through it.
    pub(crate) fn untold_read(&self, t: TypeId) -> Option<TypeId> {
        let Type::Record(r) = self.ty(self.unqual(self.pointee(t)?)) else {
            return None;
        };
        self.untold_read.get(r).copied()
    }

    /// Whether the type `t` is, or is made of (through pointers, arrays and function types),
    /// what an `untold_pointer` points to: the type its compiler has in its place is not
    /// known, so nothing that depends on it is answered.
    pub(crate) fn untold(&self, mut t: TypeId) -> bool {
        // (The types of a function's result and parameters still to look at: none for most.)
        let mut rest: Vec<TypeId> = Vec::new();
        loop {
            match self.ty(self.unqual(t)) {
                Type::Record(r) => {
                    if self.records[*r as usize].name.as_deref() == Some(UNTOLD_POINTEE) {
                        return true;
                    }
                }
                Type::Ptr(to) | Type::Array(to, _) => {
                    t = *to;
                    continue;
                }
                Type::Func(f) => {
                    rest.push(f.ret);
                    rest.extend(f.params.iter().copied());
                }
                _ => {}
            }
            match rest.pop() {
                Some(next) => t = next,
                None => return false,
            }
        }
    }

    pub fn is_integer(&self, t: TypeId) -> bool {
        matches!(self.ty(t), Type::Bool | Type::Int { .. })
    }

    pub fn is_float(&self, t: TypeId) -> bool {
        matches!(self.ty(t), Type::Float { .. })
    }

    pub fn is_arith(&self, t: TypeId) -> bool {
        self.is_integer(t) || self.is_float(t)
    }

    pub fn is_ptr(&self, t: TypeId) -> bool {
        matches!(self.ty(t), Type::Ptr(_))
    }

    pub(crate) fn is_vector(&self, t: TypeId) -> bool {
        matches!(self.ty(t), Type::Record(r) if self.records[*r as usize].vector)
    }

    /// The size in bytes of a lane of the vector type `t`.
    pub(crate) fn vector_lane_size(&self, t: TypeId) -> Option<u32> {
        let Type::Record(r) = self.ty(t) else { return None };
        let rec = &self.records[*r as usize];
        let Type::Array(lane, _) = *self.ty(rec.fields.first().filter(|_| rec.vector)?.ty) else {
            return None;
        };
        self.size_of(lane)
    }

    /// Why a value of the vector type `t` cannot be followed through a call under
    /// either variant of the procedure call standard, if so: GCC packs 8- and
    /// 16-bit lanes into the words of a containerized vector, clang without
    /// Advanced SIMD passes each lane as a word of its own (and returns more than
    /// four lanes through memory).
    pub(crate) fn vector_call_refused(&self, t: TypeId) -> Option<&'static str> {
        if !self.vector_lane_size(t).is_some_and(|n| n < 4) {
            return None;
        }
        match self.vector_calls {
            VectorCalls::Gcc => None,
            VectorCalls::Clang => Some(
                "vector of 8- or 16-bit lanes in a call: clang passes each lane as a word of its own, which is not modelled",
            ),
            VectorCalls::Unknown => Some(
                "vector of 8- or 16-bit lanes in a call: GCC and clang pass it differently and the compiler is not known",
            ),
        }
    }

    /// Size of the caller's result buffer if base AAPCS32 requires a hidden
    /// address in r0. A vector itself travels in r0-r1 or r0-r3. A struct
    /// holding one uses a result buffer.
    pub(crate) fn base_result_buffer(&self, t: TypeId) -> Option<u32> {
        match self.ty(t) {
            Type::Record(r) if !self.records[*r as usize].vector => self.size_of(t).filter(|&n| n > 4),
            _ => None,
        }
    }

    pub fn is_scalar(&self, t: TypeId) -> bool {
        self.is_arith(t) || self.is_ptr(t)
    }

    /// May records `a` and `b` be one structure type?  Each translation unit reads the
    /// headers afresh and so has records of its own for the types it shares with the others:
    /// the same tag (or none) and the same layout, or a declaration left incomplete.
    pub fn records_may_match(&self, a: u32, b: u32) -> bool {
        if a == b {
            return true;
        }
        let (ra, rb) = (&self.records[a as usize], &self.records[b as usize]);
        if ra.name != rb.name || ra.is_union != rb.is_union {
            return false;
        }
        !ra.complete
            || !rb.complete
            || (ra.size == rb.size
                && ra.fields.len() == rb.fields.len()
                && ra
                    .fields
                    .iter()
                    .zip(&rb.fields)
                    .all(|(x, y)| x.name == y.name && x.offset == y.offset))
    }

    /// May `a` and `b` be compatible types?  False only for types that certainly are not:
    /// used to rule a function out as the target of a call through a pointer, which is
    /// sound only when the call would be undefined.  Integer types of one size, pointers
    /// to `void` and to anything, unprototyped functions and incomplete types all count as
    /// possibly compatible.
    pub fn may_be_compatible(&self, a: TypeId, b: TypeId, depth: u32) -> bool {
        self.may_be_compatible_as(a, b, depth, true)
    }

    /// `may_be_compatible`, with `void_any` false: a pointer to `void` and a pointer to
    /// another type are not compatible either (C11 6.7.6.1p2: two pointer types are
    /// compatible only if they point to compatible types, and `void` is compatible with no
    /// other type, 6.2.7p1).  What stays lenient is what the program's types do not tell
    /// apart: integer types of one size (plain `char`, enumerations and their underlying
    /// types), qualifiers other than `volatile`, unprototyped functions and incomplete types.
    pub fn may_be_compatible_strict(&self, a: TypeId, b: TypeId, depth: u32) -> bool {
        self.may_be_compatible_as(a, b, depth, false)
    }

    fn may_be_compatible_as(&self, a: TypeId, b: TypeId, depth: u32, void_any: bool) -> bool {
        let (a, b) = (self.unqual(a), self.unqual(b));
        if a == b || depth > 8 {
            return true;
        }
        match (self.ty(a), self.ty(b)) {
            (Type::Void, Type::Void) => true,
            (Type::Bool | Type::Int { .. }, Type::Bool | Type::Int { .. }) => self.size_of(a) == self.size_of(b),
            (Type::Float { size: x }, Type::Float { size: y }) => x == y,
            (Type::Ptr(x), Type::Ptr(y)) => {
                let void = |t: TypeId| matches!(self.ty(self.unqual(t)), Type::Void);
                (void_any && (void(*x) || void(*y))) || self.may_be_compatible_as(*x, *y, depth + 1, void_any)
            }
            (Type::Array(x, n), Type::Array(y, m)) => {
                (n.is_none() || m.is_none() || n == m) && self.may_be_compatible_as(*x, *y, depth + 1, void_any)
            }
            (Type::Func(x), Type::Func(y)) => self.funcs_may_be_compatible_as(x, y, depth + 1, void_any),
            (Type::Record(x), Type::Record(y)) => self.records_may_match(*x, *y),
            _ => false,
        }
    }

    pub fn funcs_may_be_compatible(&self, a: &FuncType, b: &FuncType, depth: u32) -> bool {
        self.funcs_may_be_compatible_as(a, b, depth, true)
    }

    /// `funcs_may_be_compatible` by `may_be_compatible_strict`: what rules a function out as
    /// the target of a call through a pointer of type `a` (C11 6.5.2.2p9).
    pub fn funcs_may_be_compatible_strict(&self, a: &FuncType, b: &FuncType, depth: u32) -> bool {
        self.funcs_may_be_compatible_as(a, b, depth, false)
    }

    fn funcs_may_be_compatible_as(&self, a: &FuncType, b: &FuncType, depth: u32, void_any: bool) -> bool {
        self.may_be_compatible_as(a.ret, b.ret, depth, void_any)
            && (!a.proto
                || !b.proto
                || (a.variadic == b.variadic
                    && a.params.len() == b.params.len()
                    && a.params
                        .iter()
                        .zip(&b.params)
                        .all(|(&x, &y)| self.may_be_compatible_as(x, y, depth, void_any))))
    }

    pub fn is_signed(&self, t: TypeId) -> bool {
        matches!(self.ty(t), Type::Int { signed: true, .. })
    }

    pub fn pointee(&self, t: TypeId) -> Option<TypeId> {
        match self.ty(t) {
            Type::Ptr(p) => Some(*p),
            _ => None,
        }
    }

    /// Size in bytes; None for incomplete types.
    pub fn size_of(&self, t: TypeId) -> Option<u32> {
        Some(match self.ty(t) {
            Type::Void | Type::Func(_) => 1,
            Type::Bool => 1,
            Type::Int { size, .. } | Type::Float { size } => *size as u32,
            Type::Ptr(_) => 4,
            Type::Array(e, n) => self.size_of(*e)?.checked_mul((*n)?)?,
            Type::Record(r) => {
                let r = &self.records[*r as usize];
                if !r.complete {
                    return None;
                }
                r.size
            }
        })
    }

    pub fn align_of(&self, t: TypeId) -> u32 {
        if let Some(&(_, a)) = self.aligned_types.get(&self.unqual(t)) {
            return a;
        }
        match self.ty(t) {
            Type::Void | Type::Func(_) | Type::Bool => 1,
            Type::Int { size, .. } | Type::Float { size } => *size as u32,
            Type::Ptr(_) => 4,
            Type::Array(e, _) => self.align_of(*e),
            Type::Record(r) => self.records[*r as usize].align.max(1),
        }
    }

    /// Width in bits of a scalar type as a term.
    pub fn bits(&self, t: TypeId) -> u8 {
        match self.ty(t) {
            Type::Bool => 8,
            Type::Int { size, .. } | Type::Float { size } => size * 8,
            _ => 32,
        }
    }

    pub fn type_name(&self, t: TypeId) -> String {
        match self.ty(t) {
            Type::Void => "void".into(),
            Type::Bool => "_Bool".into(),
            Type::Int { size, signed, .. } => {
                format!("{}int{}_t", if *signed { "" } else { "u" }, size * 8)
            }
            Type::Float { size } => if *size == 4 { "float" } else { "double" }.into(),
            Type::Ptr(p) => format!("{}*", self.type_name(*p)),
            Type::Array(e, n) => format!(
                "{}[{}]",
                self.type_name(*e),
                n.map(|n| n.to_string()).unwrap_or_default()
            ),
            Type::Func(f) => format!("{}()", self.type_name(f.ret)),
            Type::Record(r) => {
                let r = &self.records[*r as usize];
                format!(
                    "{} {}",
                    if r.is_union { "union" } else { "struct" },
                    r.name.as_deref().unwrap_or("<anon>")
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rewrite_shares_the_reading_plan_and_existing_type_index() {
        let src = "int f(int x) {\n#if __has_builtin(__builtin_widget)\nreturn x;\n#else\nreturn -x;\n#endif\n}";
        let mut p = crate::c::parse_text("widget.c", src, &Default::default()).unwrap();
        assert!(!p.readings.is_empty());
        let byte_ptr = p.ptr_to(UCHAR);
        let mut rewrite = p.clone();
        assert!(Rc::ptr_eq(&p.readings, &rewrite.readings));
        assert_eq!(rewrite.intern(Type::Ptr(UCHAR)), byte_ptr);
        assert!(Rc::ptr_eq(&p.type_map, &rewrite.type_map));

        // Different additions on the two sides can have the same id.
        let next = p.types.len() as TypeId;
        let t = Type::Array(UINT, Some(1973));
        assert_eq!(rewrite.intern(t.clone()), next);
        assert_eq!(p.intern(Type::Array(UINT, Some(1776))), next);
        assert_ne!(p.ty(next), rewrite.ty(next));
        assert_eq!(p.intern(t), next + 1);
    }

    #[test]
    fn rust_char_keeps_c_builtin_ids_and_canonical_unsigned_int() {
        let mut p = Program::new();
        let c = [
            VOID, BOOL, UCHAR, SCHAR, SHORT, USHORT, INT, UINT, LLONG, ULLONG, FLOAT, DOUBLE, LONG, ULONG,
        ];
        for (index, ty) in c.into_iter().enumerate() {
            assert_eq!(ty as usize, index);
            assert_eq!(p.intern(p.ty(ty).clone()), ty);
        }
        assert!(!c.contains(&RUST_CHAR));
        assert_eq!(p.ty(RUST_CHAR), p.ty(UINT));
        assert_eq!(p.intern(p.ty(RUST_CHAR).clone()), UINT);
        assert_eq!(p.size_of(RUST_CHAR), Some(4));
        assert!(!p.is_signed(RUST_CHAR));
        for (index, raw) in RUST_NONZERO_BASES.into_iter().enumerate() {
            let ty = RUST_NONZERO_START + index as TypeId;
            assert_eq!(crate::rust::nonzero::base(ty), Some(raw));
            assert!(!c.contains(&ty));
            assert_ne!(ty, RUST_CHAR);
            assert_eq!(p.ty(ty), p.ty(raw));
            assert_eq!(p.intern(p.ty(ty).clone()), raw);
        }
    }
}
