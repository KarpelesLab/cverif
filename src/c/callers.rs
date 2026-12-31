//! What the callers of a function with internal linkage pass to it.
//!
//! A `static` function whose address is never taken can only be entered from the calls
//! written in its translation unit, and compilers specialise its code for them: an argument
//! that is 0, 1, 2 or 3 at every call lets `flags & 2` become `flags >= 2`.  Such a function is
//! verified for the argument values its callers can pass, not for every value of the
//! parameter's type.
//!
//! The values are read off the source: a parameter has a known set when every call passes
//! a constant, or one of the caller's own parameters that has a known set.  Anything else
//! (one call with a computed argument, the address taken anywhere, a function of the unit
//! the front end could not read that names the function) leaves the parameter unconstrained.
//!
//! A parameter is also known to be nonzero when every call passes a nonzero constant, a
//! local of the caller known to be nonzero at the call by `results::nonzero_locals` (a test
//! against zero on every way there, nothing assigning it since: the local is plain, its
//! address never taken, and a caller that calls a function that may return twice is not
//! followed), or a nonzero parameter of the caller passed on unchanged.  Locals the
//! statement making the call assigns anywhere are not counted, whatever the order of
//! evaluation.  The same argument as for the values applies: the caller's code is verified
//! to pass what its source passes, which on that path is the tested value.
//!
//! A pointer parameter is known to be nonzero, too, when a call passes the address of an
//! object (`&x`, an array that decays, a string literal, a function) or of a member at a
//! constant offset other than zero into whatever a pointer points to (`&msg->field`, the
//! array `msg->buf` that decays to a pointer to its first element, `&msg->tab[2]`): see
//! `address_nonzero`.  A null pointer compares unequal to a pointer to any object or
//! function (C11 6.3.2.3p3), and `p->m` with `p` null designates no object (6.5.2.3p4,
//! 6.5.3.2p4) while `p + k` that leaves an object, or would come back round to address zero,
//! is undefined (6.5.6p8).  These are the reasons compilers give for treating the argument as
//! nonzero (gcc drops the callee's `!value` test where the caller passes
//! `msg->ibc_transfer.revision_height` of a `msg` it has read through, issue #79).  What
//! cverif's own model of the caller computes for such an argument is the same value: the
//! object's address, or `p + k` for `k` other than zero, which is zero only for the one value
//! of `p` that puts the member at the end of the address space (an object there would wrap
//! round past the last address, which no implementation allocates).  A member at offset zero
//! (`&p->first`, which is `p` itself) counts only where `p` is known to be nonzero: compilers
//! do not drop a null test for it, and code passing `&p->first` for a null `p` is common
//! enough that assuming it away would hide a difference.  The verdict says so: `value != 0
//! (an object's address)`.  The address of a symbol that may be weak does not count either
//! (`Program::may_be_weak`): it is null where the link leaves the symbol undefined, and
//! compilers keep the callee's test for it.
//!
//! Soundness.  The claim made for the function is "for these argument values" and is
//! reported as such.  It is the whole truth because the binary's callers are verified
//! against the same source calls: a caller's proof shows that the binary passes what the
//! source passes (the argument of the call event, or the callee followed with the actual
//! value), and code of the binary that is not a verified function is not counted as proved
//! anyway.
//!
//! A function with external linkage can be entered from anywhere, and is verified for every
//! value.  What the calls of it in the sources that were read pass is worked out all the
//! same (`source_calls`), for a function that differs from its source: a link-time
//! optimised link compiles an external function that only its own objects refer to for
//! what its callers pass, as it does a static.  The function is then verified once more for
//! those values, which changes no verdict: where that is a proof, the result says that the
//! difference lies outside what the calls of the sources pass, and that whether anything
//! else calls the function is not known.  Nothing here says that nothing else does.

use super::ast::{EK, Expr, OpKind, Program, Term, Type};
use std::collections::{BTreeSet, HashSet};

/// Most distinct values a parameter may take and still be described by enumeration.
const MAX_VALUES: usize = 16;

/// For every function, per parameter: the values its callers pass, when known.
pub type Given = Vec<Vec<Option<BTreeSet<u64>>>>;

/// What is known about who calls each function.
#[derive(Default, Clone, Debug)]
#[non_exhaustive]
pub struct Callers {
    pub given: Given,
    /// Where the values are not few enough to list: a bound every call's argument is below,
    /// when each call passes a constant, a value of a narrower unsigned type (which the
    /// conversion to the parameter's type extends with zeros) or a parameter of the caller
    /// that has such a bound.  Compilers use it like the listed values (`n > 0` becomes
    /// `n != 0` for a parameter that only receives `uint8_t` values).
    pub below: Vec<Vec<Option<u64>>>,
    /// The function has internal linkage, its address is never taken and every function of
    /// its translation unit was read: it is only entered from `callers`.  How such a
    /// function is called is the compiler's business (it may drop an unused argument or a
    /// result nobody uses), so it is only meaningful together with its callers.
    pub private: Vec<bool>,
    /// Per parameter: every call passes a value other than zero, a nonzero constant, a
    /// local of the caller that a test on the way to the call told from zero (and nothing
    /// assigned since: `if (level != 0) f(level)`, see `results::nonzero_locals`), or a
    /// parameter of the caller that is itself nonzero.  Compilers use it like the listed
    /// values (gcc drops `level &&` from a loop's test in the callee).
    pub nonzero: Vec<Vec<bool>>,
    /// Per parameter: `nonzero`, and some call passes the address of an object or of a member
    /// of one (see `address_nonzero`), which is said in the verdict.
    pub nonzero_address: Vec<Vec<bool>>,
    /// Alignment in bytes of a local whose address every call passes for this
    /// parameter. One if a call might pass anything else.
    pub alignment: Vec<Vec<u32>>,
    /// The functions with a direct call to it.
    pub callers: Vec<Vec<u32>>,
    /// Among the functions that were read, only those of `callers` can enter it, by their
    /// direct calls: the source never takes its address (an attribute saying it is entered
    /// from code the source does not show counts as such), and no function the front end
    /// could not read may call it (one of its unit, for a function with internal linkage;
    /// any, otherwise).  (A global symbol of the image at its address does not count: code
    /// that is not the source's may call it, which is not one of these functions.)
    pub called_directly: Vec<bool>,
    /// Eligible for the pointer facts recorded at checked direct calls. The
    /// source never takes the address or marks a hidden entry, and assembly
    /// and unread bodies do not name the function. Unlike `called_directly`,
    /// this does not rule out other callers outside the checked code.
    pub(crate) direct_in_read: Vec<bool>,
    /// A `private` function none of whose calls uses the result: every call is an
    /// expression statement.  The compiler need not compute the result at all (clang
    /// removes it), so it is not compared, and the binary's callers are verified with an
    /// unknown value in the result register after the call.
    pub result_unused: Vec<bool>,
    /// Per parameter of a `private` function: the body never mentions it, but for
    /// discarding it (`(void)p;`).  Its value makes no difference to what the function does,
    /// so the compiler need not pass it (clang drops such an argument, and a caller then
    /// leaves whatever it had in that register or stack slot).  The function is verified
    /// for any value of it (no caller's value is assumed), and a call to it compared as a
    /// call does not compare the argument.
    pub unused_params: Vec<Vec<bool>>,
}

/// Whether the expression mentions local `l` other than in `(void)l`.
fn mentions(e: &Expr, l: u32) -> bool {
    match &e.kind {
        EK::Local(x) => *x == l,
        EK::Cast(x) if e.ty == super::ast::VOID && matches!(&x.kind, EK::Load(y) if matches!(y.kind, EK::Local(_))) => {
            false
        }
        EK::Compound { var, .. } | EK::Alloca(_, _, Some(var)) if *var == l => true,
        _ => e.children().into_iter().any(|c| mentions(c, l)),
    }
}

/// The parameters of function `f` that its body never mentions (see `Callers::unused_params`).
fn unused_params(prog: &Program, f: usize) -> Vec<bool> {
    let func = &prog.funcs[f];
    let Some(body) = &func.body else {
        return vec![false; func.nparams];
    };
    if !func.asm_blocks.is_empty() || func.variadic_def {
        return vec![false; func.nparams];
    }
    (0..func.nparams as u32)
        .map(|l| {
            !body.exprs().any(|e| mentions(e, l))
                && !body.blocks.iter().any(|b| {
                    b.ops
                        .iter()
                        .any(|op| matches!(&op.kind, OpKind::Init { var, .. } if *var == l))
                })
        })
        .collect()
}

#[derive(Clone, Debug)]
enum Arg {
    Const(u64),
    /// The caller's own parameter, passed on unchanged.
    Param(u32),
    /// A value of an unsigned type of this many bits, extended with zeros.
    Narrow(u32),
    /// Address of a local with the given alignment in bytes.
    LocalAddress(u32),
    Unknown,
}

/// What is known of an argument's value at a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Nz {
    Unknown,
    /// Nonzero: a nonzero constant or a local tested against zero (`results::nonzero`).
    Value,
    /// Nonzero: the address of an object or of a member of one (`address_nonzero`).
    Address,
}

/// Is `e`, a pointer, the address of an object or of a member of one, and so not null (see
/// the module documentation)?  `facts`: the caller's locals known to be nonzero there.
///
/// Soundness of each case, for the value cverif's model of the source computes (which the
/// caller's proof shows the binary passes):
/// - `&x` of a local, a global, a string literal, a compound literal or a function: the
///   address of an object or function, which is not null (C11 6.3.2.3p3); but for a global
///   or function that some declaration makes weak (`Program::may_be_weak`), whose address is
///   zero where the link leaves it undefined: compilers keep the callee's test for it;
/// - a member, or an element at a constant index of at least zero, of such an object:
///   inside it, so not null either;
/// - a member at a total constant offset `k` other than zero into `*p`: the model computes
///   `p + k`, zero only for `p == -k`, where the object `*p` would wrap round past the end of
///   the address space; with offset zero, only if `p` is itself known to be nonzero;
/// - a pointer conversion keeps the bits, so the address.
///
/// A constant base is worked out exactly (`&((T *)0x40000000)->reg`).
pub(crate) fn address_nonzero(prog: &Program, e: &Expr, facts: &HashSet<u32>) -> bool {
    pointer_nonzero(prog, e, 0, facts)
}

/// Offsets beyond this are not counted: they are offsets of nothing but huge objects, and a
/// negative offset written as a huge one could reach zero.
const MAX_OFFSET: u64 = 1 << 24;

/// Is pointer `e` plus `off` bytes known to be nonzero?
fn pointer_nonzero(prog: &Program, e: &Expr, off: u64, facts: &HashSet<u32>) -> bool {
    if off >= MAX_OFFSET || !prog.is_ptr(e.ty) || prog.bits(e.ty) != 32 {
        return false;
    }
    match &e.kind {
        EK::Const(c) => (c.wrapping_add(off)) & 0xffff_ffff != 0,
        EK::Addr(lv) => lvalue_nonzero(prog, lv, off, facts),
        // A conversion from another pointer keeps the bits; one from an integer of the same
        // width does too, for a constant.
        EK::Cast(x) if prog.bits(x.ty) == 32 && (prog.is_ptr(x.ty) || matches!(x.kind, EK::Const(_))) => {
            match &x.kind {
                EK::Const(c) => (c.wrapping_add(off)) & 0xffff_ffff != 0,
                _ => pointer_nonzero(prog, x, off, facts),
            }
        }
        // `&a[i]` for a constant index of at least zero.
        EK::PtrAdd(x, i, size) => match i.kind {
            EK::Const(c) if (c as u32 as i32) >= 0 => pointer_nonzero(
                prog,
                x,
                off.saturating_add((c as u32 as u64).saturating_mul(*size as u64)),
                facts,
            ),
            _ => false,
        },
        // A pointer the caller knows to be nonzero (tested), not moved.
        _ => off == 0 && super::results::nonzero(prog, e, facts),
    }
}

/// Is the address of lvalue `lv` plus `off` bytes known to be nonzero?
fn lvalue_nonzero(prog: &Program, lv: &Expr, off: u64, facts: &HashSet<u32>) -> bool {
    if off >= MAX_OFFSET {
        return false;
    }
    match &lv.kind {
        EK::Local(_) | EK::Str(_) | EK::Compound { .. } => true,
        // (Not one that may be weak: left undefined by the link, it is at address zero.)
        EK::Global(g) => !prog.may_be_weak(&prog.globals[*g as usize].name),
        EK::Func(f) => !prog.may_be_weak(&prog.funcs[*f as usize].name),
        EK::Member(x, k) => lvalue_nonzero(prog, x, off + *k as u64, facts),
        EK::Deref(p) => off != 0 || pointer_nonzero(prog, p, 0, facts),
        _ => false,
    }
}

struct Scan<'a> {
    prog: &'a Program,
    /// Functions referred to other than as the callee of a direct call.
    taken: Vec<bool>,
    /// Direct calls: (caller, callee, arguments, which arguments are nonzero there).
    calls: Vec<(u32, u32, Vec<Arg>, Vec<Nz>)>,
    /// The caller's locals known to be nonzero where the expression being visited is
    /// evaluated, whatever it assigns (see `results::nonzero_locals`).
    facts: HashSet<u32>,
    caller: u32,
    /// Parameters of the caller that it assigns to or takes the address of.
    dirty: Vec<BTreeSet<u32>>,
    /// Functions with a call whose result is used.
    used: Vec<bool>,
    /// The expression being visited is a whole expression statement.
    statement: bool,
    /// The words of the assembly statements visited: what their text may name.
    asm_words: HashSet<String>,
    /// Functions with a call made through another type than the one they are defined with:
    /// a conversion of the function, or the declaration of a unit that does not agree with
    /// the definition (see `as_defined`).
    retyped: Vec<bool>,
}

/// The words of the text of an assembly statement or body: a symbol it names is one of
/// them, and so is each part of a name such as `foo.isra.0` or `.text.foo`.
pub(crate) fn asm_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|word| !word.is_empty())
}

fn direct(e: &Expr) -> Option<u32> {
    match &e.kind {
        EK::Func(f) => Some(*f),
        EK::Addr(f) | EK::Cast(f) => direct(f),
        _ => None,
    }
}

/// Is `e`, the function called at a direct call, the function under the type it is defined
/// with?  Not through a conversion (`((int (*)(int))f)(x)`), and not through the
/// declaration of a unit that gives a parameter another representation than the definition
/// does (another width, signedness or kind), another number of parameters or no prototype
/// where the definition has one: the call then passes its arguments as that type says, not
/// as values of the definition's parameters (C11 6.5.2.2p9 leaves it undefined).
fn as_defined(p: &Program, e: &Expr, def: &super::ast::FuncType) -> bool {
    match &e.kind {
        EK::Addr(f) => as_defined(p, f, def),
        EK::Func(_) => {
            let Type::Func(ft) = p.ty(e.ty) else { return false };
            let kind = |t| {
                let scalar = p.is_scalar(t);
                (
                    scalar,
                    scalar.then(|| (p.bits(t), p.is_signed(t), p.is_float(t), p.is_ptr(t))),
                    matches!(p.ty(p.unqual(t)), Type::Bool),
                    (!scalar).then(|| p.size_of(t)),
                )
            };
            ft.proto == def.proto
                && ft.variadic == def.variadic
                && ft.params.len() == def.params.len()
                && ft
                    .params
                    .iter()
                    .zip(&def.params)
                    .all(|(&a, &b)| a == b || kind(a) == kind(b))
        }
        _ => false,
    }
}

/// The value `v` of integer type `from` converted to integer type `to`, as bits of `to`.
fn convert(p: &Program, v: u64, from: super::ast::TypeId, to: super::ast::TypeId) -> u64 {
    let mask = |w: u8| if w >= 64 { u64::MAX } else { (1u64 << w) - 1 };
    let (wf, wt) = (p.bits(from), p.bits(to));
    let mut v = v & mask(wf);
    if matches!(p.ty(p.unqual(to)), Type::Bool) {
        return (v != 0) as u64;
    }
    if p.is_signed(from) && wf < 64 && v >> (wf - 1) & 1 == 1 {
        v |= !mask(wf);
    }
    v & mask(wt)
}

impl Scan<'_> {
    /// The value of a constant integer expression of at most 32 bits, in its own type.
    fn konst(&self, e: &Expr) -> Option<u64> {
        let p = self.prog;
        let int = |t| matches!(p.ty(p.unqual(t)), Type::Int { .. } | Type::Bool);
        if !int(e.ty) || p.bits(e.ty) > 32 {
            return None;
        }
        let w = p.bits(e.ty);
        let mask = (1u64 << w) - 1;
        match &e.kind {
            EK::Const(c) => Some(convert(p, *c, e.ty, e.ty)),
            EK::Cast(inner) => Some(convert(p, self.konst(inner)?, inner.ty, e.ty)),
            // (`-1`: the operand is already of the type of the result.)
            EK::Neg(a) if p.bits(a.ty) == w => Some(self.konst(a)?.wrapping_neg() & mask),
            EK::BitNot(a) if p.bits(a.ty) == w => Some(!self.konst(a)? & mask),
            // Operations that commute with truncation, on operands already converted to
            // the type of the result.
            EK::Bin(op, a, b) if p.bits(a.ty) == w && p.bits(b.ty) == w => {
                use super::ast::BinOp as B;
                let (x, y) = (self.konst(a)?, self.konst(b)?);
                let v = match op {
                    B::Add => x.wrapping_add(y),
                    B::Sub => x.wrapping_sub(y),
                    B::Mul => x.wrapping_mul(y),
                    B::And => x & y,
                    B::Or => x | y,
                    B::Xor => x ^ y,
                    // (`sizeof (a) / sizeof (a)[0]`, the length of an array.)  Division by
                    // zero and the quotient of the most negative value by -1 are undefined:
                    // no value.
                    B::Div | B::Rem if p.is_signed(e.ty) => {
                        let s = |v: u64| ((v << (64 - w)) as i64) >> (64 - w);
                        let (x, y) = (s(x), s(y));
                        if y == 0 || (y == -1 && x == s(1 << (w - 1))) {
                            return None;
                        }
                        (if *op == B::Div { x / y } else { x % y }) as u64
                    }
                    B::Div | B::Rem => {
                        if y == 0 {
                            return None;
                        }
                        if *op == B::Div { x / y } else { x % y }
                    }
                    _ => return None,
                };
                Some(v & mask)
            }
            _ => None,
        }
    }
}

impl Scan<'_> {
    fn arg(&self, e: &Expr, to: super::ast::TypeId) -> Arg {
        let p = self.prog;
        // A local is aligned as its declaration requires. The caller's proof
        // checks the actual stack slot against that alignment (verify::aligned).
        // A pointer cast keeps the address, but neither the destination type
        // nor the type of a possibly packed member gives such a guarantee.
        if p.is_ptr(to) {
            let mut a = e;
            while p.is_ptr(a.ty)
                && let EK::Cast(x) = &a.kind
            {
                a = x;
            }
            if p.is_ptr(a.ty)
                && let EK::Addr(lv) = &a.kind
                && let EK::Local(i) = lv.kind
            {
                let local = &p.funcs[self.caller as usize].locals[i as usize];
                let align = p.align_of(local.ty).clamp(1, 8);
                if align.is_power_of_two() {
                    return Arg::LocalAddress(align);
                }
            }
            return Arg::Unknown;
        }
        let int = |t| matches!(p.ty(p.unqual(t)), Type::Int { .. } | Type::Bool);
        if !int(to) || !int(e.ty) || p.bits(to) > 32 || p.bits(e.ty) > 32 {
            return Arg::Unknown;
        }
        // A constant expression: its value in its own type, then converted to the
        // parameter's type as the call converts it (a `_Bool` parameter receives 0 or 1,
        // a narrow signed value is sign-extended).
        if let Some(c) = self.konst(e) {
            return Arg::Const(convert(p, c, e.ty, to));
        }
        // A value of a narrower unsigned type, whatever computes it: the conversions up to
        // the parameter's type (each to a type at least as wide) leave it below 2^bits.
        let narrow = |e: &Expr| {
            let mut x = e;
            loop {
                let unsigned = matches!(p.ty(p.unqual(x.ty)), Type::Bool)
                    || (matches!(p.ty(p.unqual(x.ty)), Type::Int { .. }) && !p.is_signed(x.ty));
                let bits = if matches!(p.ty(p.unqual(x.ty)), Type::Bool) {
                    1
                } else {
                    p.bits(x.ty) as u32
                };
                if unsigned && bits < p.bits(to) as u32 && bits <= 16 {
                    return Some(bits);
                }
                match &x.kind {
                    EK::Cast(inner)
                        if int(inner.ty)
                            && p.bits(x.ty) >= p.bits(inner.ty)
                            && !matches!(p.ty(p.unqual(x.ty)), Type::Bool) =>
                    {
                        x = inner
                    }
                    _ => return None,
                }
            }
        };
        let fallback = || narrow(e).map_or(Arg::Unknown, Arg::Narrow);
        match &e.kind {
            // A conversion that keeps the value: to a type at least as wide.
            EK::Cast(inner) => match self.arg(inner, to) {
                Arg::Param(i)
                    if p.bits(e.ty) >= p.bits(inner.ty)
                        && !p.is_signed(inner.ty)
                        && !matches!(p.ty(p.unqual(e.ty)), Type::Bool) =>
                {
                    Arg::Param(i)
                }
                _ => fallback(),
            },
            EK::Load(l) => match &l.kind {
                EK::Local(i)
                    if (*i as usize) < p.funcs[self.caller as usize].nparams
                        && p.bits(e.ty) == p.bits(to)
                        && matches!(p.ty(p.unqual(e.ty)), Type::Bool) == matches!(p.ty(p.unqual(to)), Type::Bool) =>
                {
                    Arg::Param(*i)
                }
                _ => fallback(),
            },
            _ => fallback(),
        }
    }

    fn lvalue_root(&mut self, e: &Expr) {
        match &e.kind {
            EK::Local(i) => {
                self.dirty[self.caller as usize].insert(*i);
            }
            EK::Member(b, _) | EK::BitField(b, ..) | EK::Bits(b, ..) => self.lvalue_root(b),
            _ => {}
        }
    }

    fn expr(&mut self, e: &Expr) {
        let statement = std::mem::take(&mut self.statement);
        match &e.kind {
            // `(void)f(x);`
            EK::Cast(a) if statement && matches!(a.kind, EK::Call(..)) => {
                self.statement = true;
                self.expr(a);
            }
            EK::Func(f) => self.taken[*f as usize] = true,
            EK::Const(_)
            | EK::FConst(_)
            | EK::EntryReg(_)
            | EK::LabelAddr(_)
            | EK::Str(_)
            | EK::Local(_)
            | EK::Global(_)
            | EK::Prev
            | EK::VlaLive(_)
            | EK::ScopeEnd(_)
            | EK::RoundEnd(_) => {}
            EK::Addr(a) => {
                self.lvalue_root(a);
                self.expr(a);
            }
            EK::VaStart(a) | EK::VaArg(a) => {
                self.lvalue_root(a);
                self.expr(a);
            }
            EK::Deref(a)
            | EK::Member(a, _)
            | EK::BitField(a, ..)
            | EK::Bits(a, ..)
            | EK::Load(a)
            | EK::Cast(a)
            | EK::Neg(a)
            | EK::BitNot(a)
            | EK::Alloca(a, ..)
            | EK::LogNot(a) => self.expr(a),
            EK::Asm(a) => {
                self.asm_words.extend(asm_words(&a.template).map(String::from));
                for o in a.outputs.iter().chain(&a.inputs) {
                    self.expr(&o.expr);
                }
            }
            EK::AsmBlock(a) => {
                self.asm_words.extend(asm_words(&a.name).map(String::from));
                if let Some(x) = &a.input {
                    self.expr(x);
                }
            }
            EK::Assign(a, b) | EK::AssignOp(a, b, _) => {
                self.lvalue_root(a);
                self.expr(a);
                self.expr(b);
            }
            EK::Bin(_, a, b)
            | EK::PtrAdd(a, b, _)
            | EK::PtrDiff(a, b, _)
            | EK::LogAnd(a, b)
            | EK::LogOr(a, b)
            | EK::Comma(a, b) => {
                self.expr(a);
                self.expr(b);
            }
            EK::Cond(a, b, c) => {
                self.expr(a);
                self.expr(b);
                self.expr(c);
            }
            EK::Compound { items, .. } => items.iter().for_each(|(_, x)| self.expr(x)),
            EK::Call(f, args) => {
                match direct(f) {
                    Some(callee) => {
                        if !statement {
                            self.used[callee as usize] = true;
                        }
                        let def = &self.prog.funcs[callee as usize].ty;
                        if !as_defined(self.prog, f, def) || args.len() != def.params.len() {
                            self.retyped[callee as usize] = true;
                        }
                        let params = &self.prog.funcs[callee as usize].ty.params;
                        let vals = (args.iter().enumerate())
                            .map(|(i, a)| params.get(i).map_or(Arg::Unknown, |&t| self.arg(a, t)))
                            .collect();
                        let p = self.prog;
                        // (A conversion to the parameter's type that keeps every bit, or
                        // one to `_Bool`, keeps a value nonzero.)
                        let nz = (args.iter().enumerate())
                            .map(|(i, a)| {
                                let Some(&t) = params.get(i) else { return Nz::Unknown };
                                if !p.is_scalar(t)
                                    || p.is_float(t)
                                    || !(matches!(p.ty(p.unqual(t)), Type::Bool) || p.bits(t) >= p.bits(a.ty))
                                {
                                    Nz::Unknown
                                } else if super::results::nonzero(p, a, &self.facts) {
                                    Nz::Value
                                } else if p.is_ptr(a.ty) && address_nonzero(p, a, &self.facts) {
                                    Nz::Address
                                } else {
                                    Nz::Unknown
                                }
                            })
                            .collect();
                        self.calls.push((self.caller, callee, vals, nz));
                    }
                    None => self.expr(f),
                }
                args.iter().for_each(|x| self.expr(x));
            }
        }
    }
}

/// See the module documentation.
pub fn callers(prog: &Program) -> Callers {
    callers_except(prog, &[])
}

/// The same, when some functions can be entered in ways the source does not show
/// (`exported[f]`: the image has a global symbol at the function's address, as an `alias`
/// attribute or a linker script makes one).
///
/// A path of a caller ends at a call of a function the source declares `noreturn`, and at
/// no other: nothing is taken from the name of a function (`callers_read` is told which
/// calls do not return).
pub fn callers_except(prog: &Program, exported: &[bool]) -> Callers {
    callers_read(prog, exported, &super::results::noreturn_calls(prog, &[]))
}

/// `callers_except`, with the functions whose calls do not return marked in `noreturn`
/// (`results::noreturn_calls`): a call a caller makes after a test that ends in one of them
/// is made with what the test left (`if (!n) abort(); f(n);` passes a nonzero `n`).  Whoever
/// marks a function says that its call is read so where the caller is verified: a function
/// the program defines under the name of the library's `abort` returns where its body does,
/// and the call after it is then made with a zero too.
pub(crate) fn callers_read(prog: &Program, exported: &[bool], noreturn: &[bool]) -> Callers {
    facts(prog, exported, false, noreturn)
}

/// What the calls of the sources that were read pass to each function with external linkage
/// all of whose calls there are known: `given`, `below`, `nonzero`, `nonzero_address` and
/// `alignment` say it as they do for a function with internal linkage, and say nothing of
/// any other function with external linkage.  (For the functions with internal linkage
/// everything is as `callers_except` has it.)
///
/// The calls are all known where the function is defined and not variadic, and the sources
/// reach it by its direct calls in the functions that were read and in no other way:
///
/// - nothing takes its address (an expression, the initial value of an object), and no
///   attribute says that it is entered from elsewhere;
/// - no body the front end could not read names it, in any unit (such a body may call it
///   with anything), nor does assembly text of the program, nor a string of an attribute
///   (`alias("f")`, an asm label: a call by that other name is a call of it).  (The
///   assembly files given as sources are not part of the program: the caller of this
///   looks at their words, `asm_words`);
/// - it is not weak, nor named by a `#pragma weak` (`Program::may_be_weak`): the link may
///   put another definition in its place, and `#pragma weak g = f` makes `g` a name of it;
/// - no other function of the program has its name: an inline definition of it in another
///   unit (C11 6.7.4p7: a call there may use either), the compiler's built-in of the name
///   (`__builtin_memcpy` calls the program's `memcpy`), or a static, whose calls are not
///   told from its own here;
/// - every call is made through the type it is defined with (`as_defined`), so that what
///   the call passes are values of its parameters;
/// - there is a call.
///
/// What a call passes is then what it passes to a function with internal linkage: a
/// constant, the address of an object, a value its caller tested.  One of the caller's own
/// parameters handed on counts only where the caller has internal linkage and is itself
/// only entered by the calls of its unit (`private`): a caller with external linkage may
/// be given anything.
///
/// This is a statement about the sources that were read, in executions the language
/// defines, and about nothing else: the image may hold other calls of the function
/// (objects without source, assembly files, which the caller of this has to look at;
/// calls the compiler makes of a function of that name on its own), and so may a source
/// that was not read.  Nothing is to be assumed of the function's arguments on the
/// strength of it.
pub(crate) fn source_calls(prog: &Program, exported: &[bool], noreturn: &[bool]) -> Callers {
    facts(prog, exported, true, noreturn)
}

/// `callers_read`, or with `sources` what `source_calls` says besides.
fn facts(prog: &Program, exported: &[bool], sources: bool, noreturn: &[bool]) -> Callers {
    let n = prog.funcs.len();
    let mut scan = Scan {
        prog,
        // (Also one an attribute says is entered from code the source does not show; and
        // one the image exports, below.)
        taken: (0..n)
            .map(|i| prog.entered_elsewhere.contains(&prog.funcs[i].name))
            .collect(),
        calls: Vec::new(),
        facts: HashSet::new(),
        caller: 0,
        dirty: vec![BTreeSet::new(); n],
        used: vec![false; n],
        statement: false,
        asm_words: HashSet::new(),
        retyped: vec![false; n],
    };
    for g in &prog.globals {
        if let Some(init) = &g.init {
            for (_, sym, _) in &init.relocs {
                if let super::ast::SymRef::Func(f) = sym {
                    scan.taken[*f as usize] = true;
                }
            }
        }
    }
    // A unit with a function the front end could not read may do anything with the statics
    // that function names (see `named`, below).
    let mut unread = BTreeSet::new();
    let mut unread_funcs = Vec::new();
    for (i, f) in prog.funcs.iter().enumerate() {
        if f.unsupported.is_some() || f.opaque {
            unread_funcs.push(i);
        }
        let Some(body) = &f.body else { continue };
        scan.caller = i as u32;
        let known = super::results::nonzero_locals(prog, i as u32, noreturn, super::exec::RETURNS_TWICE);
        // What is known before point `k` of block `b`, less what the expression there assigns
        // (it may do so before it makes a call).
        let facts_at = |b: usize, k: usize, e: &Expr| {
            let mut f = (known.as_ref()).and_then(|kn| kn[b][k].clone()).unwrap_or_default();
            super::results::kill_assigned(e, &mut f);
            f
        };
        for (bi, b) in body.blocks.iter().enumerate() {
            for (k, op) in b.ops.iter().enumerate() {
                match &op.kind {
                    OpKind::Eval(e) => {
                        scan.facts = facts_at(bi, k, e);
                        scan.statement = true;
                        scan.expr(e);
                    }
                    OpKind::Init { var, items, .. } => items.iter().for_each(|(_, e)| {
                        let mut f = facts_at(bi, k, e);
                        f.remove(var);
                        items.iter().for_each(|(_, x)| super::results::kill_assigned(x, &mut f));
                        scan.facts = f;
                        scan.expr(e)
                    }),
                }
            }
            match &b.term {
                Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => {
                    scan.facts = facts_at(bi, b.ops.len(), e);
                    scan.expr(e)
                }
                Term::Jump(_) | Term::Ret(None) | Term::Unreachable => {}
            }
        }
        scan.facts.clear();
    }
    // ... unless it cannot run at all: a function with internal linkage that no function
    // that was read calls or mentions, in a unit where the same holds for every unread
    // function (an unused `static inline` of a header, typically).  Code only reachable
    // from such functions is dead: whatever starts executing one of them is itself one of
    // them, and none can be entered from outside the unit or from what was read.  (One that
    // a function that was read does call counts as able to run, whether or not that
    // function ever runs itself: which of the read functions are dead is not worked out.)
    // (Taken by the source, or entered from code it does not show: see `called_directly`.)
    let by_source = scan.taken.clone();
    // Unrelated skipped functions need not erase the facts of checked
    // calls (#74). Keep the restriction for symbols a skipped body or
    // assembly names. Split assembler words as in parse::unread_names,
    // including the parts of names such as foo.isra.0 and .text.foo.
    let assembly: HashSet<&str> = prog
        .funcs
        .iter()
        .filter_map(|f| f.asm.as_deref())
        .chain(prog.funcs.iter().flat_map(|f| f.asm_blocks.iter().map(|b| &*b.text)))
        .chain(prog.file_asm.iter().map(|(_, text)| text.as_str()))
        .flat_map(asm_words)
        .collect();
    for (i, t) in scan.taken.iter_mut().enumerate() {
        *t |= exported.get(i).copied().unwrap_or(false);
    }
    // Index the incoming edges once, also for the eligibility checks below.
    // We scan one function at a time, so all its calls to a given function
    // are consecutive in that function's list of callers.
    let mut callers = vec![Vec::new(); n];
    for (caller, callee, _, _) in &scan.calls {
        let incoming = &mut callers[*callee as usize];
        if incoming.last() != Some(caller) {
            incoming.push(*caller);
        }
    }
    let mentioned = |i: usize| scan.taken[i] || !callers[i].is_empty();
    // The units such a function's body may be in: the one that defines it, where that is
    // recorded, and the one that first declared it.  For a function with internal linkage
    // these are one unit.  One with external linkage whose body was skipped has no unit
    // recorded for it, and the unit that first declared it may be another than the one
    // with the body (a header's prototype, in a unit read before): the body may be in any.
    let mut unread_anywhere = false;
    for &i in &unread_funcs {
        if !prog.funcs[i].is_static || mentioned(i) {
            unread.insert(prog.func_unit[i]);
            match prog.func_def_unit.get(i).copied().flatten() {
                Some(unit) => {
                    unread.insert(unit);
                }
                None => unread_anywhere |= !prog.funcs[i].is_static,
            }
        }
    }
    // What a body that was not read can do with a function with internal linkage, it does
    // by the function's name: no other unit can refer to the function (C11 6.2.2p3), and
    // within its unit a call of it, or the pointer to it that a call through a pointer
    // needs, is written with its identifier, by that body or by code that was read (whose
    // calls and uses are all in `scan`).  The names such bodies mention are recorded with
    // the program (`Program::unread_names`: every identifier and every word of a string
    // literal of a skipped body, after preprocessing, so a macro cannot hide one);
    // `assembly` has those of the bodies in assembly that were read and kept as text, and
    // `scan.asm_words` those of the assembly statements that were read one by one (a
    // `naked` function's with operands).  A function none of them names is entered by the
    // calls that were read and no others, also in a unit with such bodies (the inline
    // functions of a header that use a built-in the front end does not know: a unit that
    // includes it keeps the callers of its own statics, #262).
    let named = |i: usize| {
        let name = &*prog.funcs[i].name;
        prog.unread_names.contains(name) || assembly.contains(name) || scan.asm_words.contains(name)
    };
    // Assembly that was read enters the functions it names whatever the unit's other
    // functions are: a file-scope `asm` whose label branches to one calls it with whatever
    // its own caller left in the registers.  So does another name an attribute gives the
    // function (`alias("f")`: `Program::attr_names`): a call of that name is a call of
    // the function that the calls read here do not count.
    let by_text = |i: usize| {
        let name = &*prog.funcs[i].name;
        assembly.contains(name) || scan.asm_words.contains(name) || prog.attr_names.contains(name)
    };
    let eligible: Vec<bool> = (0..n)
        .map(|i| {
            let f = &prog.funcs[i];
            f.is_static
                && f.body.is_some()
                && !f.variadic_def
                && !scan.taken[i]
                && !((unread_anywhere || unread.contains(&prog.func_unit[i])) && named(i))
                && !by_text(i)
                && !callers[i].is_empty()
        })
        .collect();
    // With `sources`, the functions with external linkage all of whose calls in the sources
    // are among `scan.calls` (see `source_calls`).
    let mut names: std::collections::HashMap<&str, u32> = std::collections::HashMap::new();
    if sources {
        for f in &prog.funcs {
            *names.entry(&*f.name).or_default() += 1;
        }
    }
    let external = |i: usize| {
        let f = &prog.funcs[i];
        sources
            && !f.is_static
            && f.body.is_some()
            && !f.variadic_def
            && !by_source[i]
            && !named(i)
            && !by_text(i)
            && !prog.may_be_weak(&f.name)
            && names.get(&*f.name) == Some(&1)
            && !scan.retyped[i]
            && !callers[i].is_empty()
    };
    let fitted: Vec<bool> = (0..n).map(|i| eligible[i] || external(i)).collect();
    // Start from "no value at all" and add what each call passes until nothing changes; a
    // parameter that receives something unknown is given up for good.
    // (A caller hands on what its own callers pass only where those are all known to be
    // the calls of its unit, `eligible`: of a function with external linkage they are not.)
    let mut sets: Given = (0..n)
        .map(|i| vec![fitted[i].then(BTreeSet::new); prog.funcs[i].ty.params.len()])
        .collect();
    loop {
        let mut changed = false;
        for (caller, callee, args, _) in &scan.calls {
            let (caller, callee) = (*caller as usize, *callee as usize);
            if !fitted[callee] {
                continue;
            }
            for k in 0..sets[callee].len() {
                if sets[callee][k].is_none() {
                    continue;
                }
                let add: Option<BTreeSet<u64>> = match args.get(k) {
                    Some(Arg::Const(c)) => Some([*c].into()),
                    Some(Arg::Param(i)) if eligible[caller] && !scan.dirty[caller].contains(i) => {
                        sets[caller].get(*i as usize).cloned().flatten()
                    }
                    _ => None,
                };
                let cur = sets[callee][k].as_mut().unwrap();
                match add {
                    Some(vals) if cur.len() + vals.len() <= 2 * MAX_VALUES => {
                        for v in vals {
                            changed |= cur.insert(v);
                        }
                        if cur.len() > MAX_VALUES {
                            sets[callee][k] = None;
                            changed = true;
                        }
                    }
                    _ => {
                        sets[callee][k] = None;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    // The bounds, the same way: the least bound every call stays below, growing until
    // nothing changes; one unknown argument and there is none.
    let mut below: Vec<Vec<Option<u64>>> = (0..n)
        .map(|i| vec![fitted[i].then_some(0); prog.funcs[i].ty.params.len()])
        .collect();
    loop {
        let mut changed = false;
        for (caller, callee, args, _) in &scan.calls {
            let (caller, callee) = (*caller as usize, *callee as usize);
            if !fitted[callee] {
                continue;
            }
            for k in 0..below[callee].len() {
                let Some(cur) = below[callee][k] else { continue };
                let add: Option<u64> = match args.get(k) {
                    Some(Arg::Const(c)) if *c < 1 << 16 => Some(*c + 1),
                    Some(Arg::Narrow(bits)) => Some(1 << *bits),
                    Some(Arg::Param(i)) if eligible[caller] && !scan.dirty[caller].contains(i) => {
                        below[caller].get(*i as usize).copied().flatten()
                    }
                    _ => None,
                };
                let next = add.map(|a| a.max(cur));
                if next != Some(cur) {
                    below[callee][k] = next;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    // Nonzero, from "every parameter is" down until nothing changes (a greatest fixpoint: by
    // induction on the calls in the order they are made, every one passes a nonzero value,
    // since a private function is only entered by these calls and a caller's parameter it
    // passes on unchanged was nonzero on entry).
    let mut nonzero: Vec<Vec<bool>> = (0..n).map(|i| vec![fitted[i]; prog.funcs[i].ty.params.len()]).collect();
    loop {
        let mut changed = false;
        for (caller, callee, args, nz) in &scan.calls {
            let (caller, callee) = (*caller as usize, *callee as usize);
            for k in 0..nonzero[callee].len() {
                if !nonzero[callee][k] {
                    continue;
                }
                let ok = nz.get(k).is_some_and(|z| *z != Nz::Unknown)
                    || match args.get(k) {
                        Some(Arg::Const(c)) => *c != 0,
                        Some(Arg::Param(i)) if eligible[caller] && !scan.dirty[caller].contains(i) => {
                            nonzero[caller].get(*i as usize).copied().unwrap_or(false)
                        }
                        _ => false,
                    };
                if !ok {
                    nonzero[callee][k] = false;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    // Which of those rest on an address at some call, the same way (least fixpoint: an
    // address at a call, or a parameter passed on that rests on one).
    let mut nonzero_address: Vec<Vec<bool>> = (0..n).map(|i| vec![false; prog.funcs[i].ty.params.len()]).collect();
    loop {
        let mut changed = false;
        for (caller, callee, args, nz) in &scan.calls {
            let (caller, callee) = (*caller as usize, *callee as usize);
            for k in 0..nonzero[callee].len() {
                if !nonzero[callee][k] || nonzero_address[callee][k] {
                    continue;
                }
                let addr = match nz.get(k) {
                    Some(Nz::Address) => true,
                    Some(Nz::Value) => false,
                    _ => match args.get(k) {
                        Some(Arg::Param(i)) if eligible[caller] => {
                            nonzero_address[caller].get(*i as usize).copied().unwrap_or(false)
                        }
                        _ => false,
                    },
                };
                if addr {
                    nonzero_address[callee][k] = true;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    for f in &mut below {
        for b in f.iter_mut() {
            if *b == Some(0) {
                *b = None;
            }
        }
    }
    // A set still empty belongs to a function only called from callers that are themselves
    // never called with known values: nothing is known.
    for f in &mut sets {
        for s in f.iter_mut() {
            if s.as_ref().is_some_and(|s| s.is_empty()) {
                *s = None;
            }
        }
    }
    if std::env::var_os("CVERIF_DEBUG").is_some() {
        for (i, f) in prog.funcs.iter().enumerate() {
            if (f.is_static || fitted[i]) && f.body.is_some() {
                eprintln!(
                    "callers of {}: eligible={} taken={} calls={:?} sets={:?}",
                    f.name,
                    fitted[i],
                    scan.taken[i],
                    scan.calls
                        .iter()
                        .filter(|c| c.1 == i as u32)
                        .map(|c| &c.2)
                        .collect::<Vec<_>>(),
                    sets[i]
                );
            }
        }
    }
    // Every eligible function has at least one call. Meet the local
    // alignments there, dropping to one for even one unknown argument.
    let mut alignment: Vec<Vec<u32>> = (0..n)
        .map(|i| vec![if fitted[i] { 8 } else { 1 }; prog.funcs[i].ty.params.len()])
        .collect();
    for (_, callee, args, _) in &scan.calls {
        for (k, a) in alignment[*callee as usize].iter_mut().enumerate() {
            *a = match args.get(k) {
                Some(Arg::LocalAddress(n)) => (*a).min(*n),
                _ => 1,
            };
        }
    }
    let void = |i: usize| prog.funcs[i].ty.ret == super::ast::VOID;
    Callers {
        given: sets,
        below,
        nonzero,
        nonzero_address,
        alignment,
        result_unused: (0..n).map(|i| eligible[i] && !scan.used[i] && !void(i)).collect(),
        unused_params: (0..n)
            .map(|i| {
                if eligible[i] {
                    unused_params(prog, i)
                } else {
                    Vec::new()
                }
            })
            .collect(),
        private: eligible,
        callers,
        direct_in_read: prog
            .funcs
            .iter()
            .enumerate()
            .map(|(i, f)| !by_source[i] && !prog.unread_names.contains(&f.name) && !assembly.contains(&*f.name))
            .collect(),
        called_directly: (0..n)
            .map(|i| {
                !by_source[i]
                    && if prog.funcs[i].is_static {
                        !unread_anywhere && !unread.contains(&prog.func_unit[i])
                    } else {
                        unread.is_empty()
                    }
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn incoming_edges_are_unique_but_every_call_contributes_facts() {
        let src = r#"
            static int leaf(int x) { return x; }
            static int unused(int x) { return x; }
            int visible(int x) { return x; }
            int first(void) { leaf(1); visible(2); return leaf(3); }
            int second(void) { visible(4); leaf(5); return visible(6); }
        "#;
        let prog = crate::c::parse_text("t.c", src, &crate::c::Options::default()).unwrap();
        let index = |name: &str| prog.funcs.iter().position(|f| &*f.name == name).unwrap();
        let both = [index("first") as u32, index("second") as u32];
        let c = super::callers(&prog);
        assert_eq!(c.callers[index("leaf")], both);
        assert_eq!(c.callers[index("visible")], both);
        assert!(c.callers[index("unused")].is_empty());
        assert!(c.private[index("leaf")]);
        assert!(!c.private[index("unused")]);
        assert_eq!(c.given[index("leaf")][0], Some([1, 3, 5].into()));
        assert_eq!(c.given[index("visible")][0], None);
        let sources = super::source_calls(&prog, &[], &[]);
        assert_eq!(sources.given[index("visible")][0], Some([2, 4, 6].into()));
    }

    #[test]
    fn alignment_requires_a_local_at_every_call() {
        let src = r#"
            struct __attribute__((packed)) pair { char pad; unsigned n; };
            static void both(const void *p) {}
            static void mixed(const unsigned *p) {}
            static void member(const unsigned *p) {}
            static void bytes(const unsigned *p) {}
            void visible(const unsigned *p) {}
            void caller(const unsigned *p) {
                unsigned x;
                unsigned long long y;
                struct pair pair;
                char buf[8];
                both(&x);
                both(&y);
                mixed(&x);
                mixed(p);
                member(&pair.n);
                bytes((const unsigned *)&buf);
                visible(&x);
            }
        "#;
        let prog = crate::c::parse_text("t.c", src, &crate::c::Options::default()).unwrap();
        let index = |name: &str| prog.funcs.iter().position(|f| &*f.name == name).unwrap();
        let mut exported = vec![false; prog.funcs.len()];
        let c = super::callers_except(&prog, &exported);
        assert_eq!(c.alignment[index("both")], [4]);
        for name in ["mixed", "member", "bytes", "visible"] {
            assert_eq!(c.alignment[index(name)], [1], "{name}");
        }
        exported[index("both")] = true;
        assert_eq!(super::callers_except(&prog, &exported).alignment[index("both")], [1]);
    }

    /// A body the front end could not read reaches the internal functions it names, by an
    /// identifier (one a macro expands to as well) or by a word of a string literal, and
    /// those a function it names passes its own parameter to; no other internal function
    /// of its unit (#262).  One that nothing mentions reaches nothing: it cannot run.
    #[test]
    fn an_unread_body_reaches_what_it_names() {
        let src = |used: &str| {
            format!(
                "static int called(int x) {{ return x; }}\n\
                 static int by_macro(int x) {{ return x; }}\n\
                 static int by_text(int x) {{ return x; }}\n\
                 static int target(int x) {{ return x; }}\n\
                 static int passes(int x) {{ return target(x); }}\n\
                 static int other(int x) {{ return x; }}\n\
                 #define VIA by_macro\n\
                 static void *unread(int v) {{\n\
                     __asm__(\"bl by_text\");\n\
                     called(v); VIA(v); passes(v);\n\
                     return __builtin_frame_address(0);\n\
                 }}\n\
                 void *live(int v) {{\n\
                     called(1); by_macro(2); by_text(3); passes(4); target(5); other(6);\n\
                     return {used};\n\
                 }}\n"
            )
        };
        let private = |used: &str| {
            let prog = crate::c::parse_text("t.c", &src(used), &crate::c::Options::default()).unwrap();
            let c = super::callers_except(&prog, &vec![false; prog.funcs.len()]);
            let unread = prog.funcs.iter().position(|f| &*f.name == "unread").unwrap();
            assert!(prog.funcs[unread].unsupported.is_some());
            let of = |name: &str| {
                let i = prog.funcs.iter().position(|f| &*f.name == name).unwrap();
                (
                    c.private[i],
                    c.given[i][0].clone().map(|s| s.into_iter().collect::<Vec<_>>()),
                )
            };
            ["called", "by_macro", "by_text", "passes", "target", "other"].map(of)
        };
        // In use: what it names is entered with anything, and so is what that passes on.
        assert_eq!(
            private("unread(v)"),
            [
                (false, None),
                (false, None),
                (false, None),
                (false, None),
                (true, None),
                (true, Some(vec![6]))
            ]
        );
        // Nothing calls it, nothing takes its address: it does not run.
        assert_eq!(
            private("(void *)0"),
            [
                (true, Some(vec![1])),
                (true, Some(vec![2])),
                (true, Some(vec![3])),
                (true, Some(vec![4])),
                (true, Some(vec![4, 5])),
                (true, Some(vec![6]))
            ]
        );
    }

    /// What the calls of the sources pass to a function with external linkage (#259): known
    /// where every call of it is read and made by the type it is defined with, and nothing
    /// else of the sources reaches it.  `callers_except` says nothing of such a function.
    #[test]
    fn the_calls_of_the_sources_of_an_external_function() {
        let facts = |uses: &str| {
            let src = format!(
                "char a[16], b[32];\n\
                 int f(char *p, unsigned n) {{ return p[n - 1]; }}\n\
                 int g(unsigned n) {{ return f(a, sizeof a) + f(b, sizeof b) + n; }}\n\
                 {uses}\n"
            );
            let prog = crate::c::parse_text("t.c", &src, &crate::c::Options::default()).unwrap();
            let f = prog.funcs.iter().position(|f| &*f.name == "f").unwrap();
            let exported: Vec<bool> = prog.funcs.iter().map(|f| !f.is_static).collect();
            let plain = super::callers_except(&prog, &exported);
            assert!(!plain.private[f], "{uses}");
            assert_eq!(
                (&plain.given[f], &plain.nonzero[f]),
                (&vec![None, None], &vec![false, false]),
                "{uses}"
            );
            let c = super::source_calls(&prog, &exported, &[]);
            // (Never a function only its callers enter, and the statics are as they were.)
            assert_eq!(
                (&c.private, &c.result_unused, &c.unused_params),
                (&plain.private, &plain.result_unused, &plain.unused_params)
            );
            for (i, g) in prog.funcs.iter().enumerate().filter(|g| g.1.is_static) {
                assert_eq!(
                    (&c.given[i], &c.nonzero[i], &c.below[i]),
                    (&plain.given[i], &plain.nonzero[i], &plain.below[i]),
                    "{}",
                    g.name
                );
            }
            (
                c.nonzero[f][0] && c.nonzero_address[f][0],
                c.given[f][1].clone().map(|s| s.into_iter().collect::<Vec<_>>()),
            )
        };
        let nothing = (false, None);
        assert_eq!(facts(""), (true, Some(vec![16, 32])));
        // One more call, with another constant.
        assert_eq!(facts("int h(void) { return f(a, 8); }"), (true, Some(vec![8, 16, 32])));
        // A caller's own parameters: of a function with external linkage they are anything,
        assert_eq!(facts("int h(char *p, unsigned n) { return f(p, n); }"), nothing);
        // of one only its unit calls, what those calls pass.
        assert_eq!(
            facts("static int s(unsigned n) { return f(a, n); }\nint h(void) { return s(4); }"),
            (true, Some(vec![4, 16, 32]))
        );
        // A null pointer, a length that is computed.
        assert_eq!(facts("int h(void) { return f(0, 16); }"), (false, Some(vec![16, 32])));
        assert_eq!(facts("int h(unsigned n) { return f(a, n + 1); }"), (true, None));
        // Its address taken: by an object, by an expression.
        assert_eq!(facts("int (*t)(char *, unsigned) = f;"), nothing);
        assert_eq!(facts("void *h(void) { return (void *)f; }"), nothing);
        // A call through another type.
        assert_eq!(
            facts("int h(void) { return ((int (*)(char *, int))f)(a, 16); }"),
            nothing
        );
        // Assembly that names it, a body that was not read and names it, another name for it,
        // an attribute that says it is entered from elsewhere.
        assert_eq!(facts("void h(void) { __asm__(\"bl f\"); }"), nothing);
        assert_eq!(
            facts("void *h(void) { f(a, 16); return __builtin_frame_address(0); }"),
            nothing
        );
        assert_eq!(
            facts("int f2(char *, unsigned) __attribute__((alias(\"f\")));"),
            nothing
        );
        assert_eq!(facts("int f(char *, unsigned) __attribute__((used));"), nothing);
        assert_eq!(facts("#pragma weak f2 = f\nint f2(char *, unsigned);"), nothing);
        assert_eq!(facts("int f(char *, unsigned) __attribute__((weak));"), nothing);
        // A body that was not read and does not name it changes nothing.
        assert_eq!(
            facts("void *h(void) { return __builtin_frame_address(0); }"),
            (true, Some(vec![16, 32]))
        );
        // The call that a variable's `cleanup` attribute makes is one of the calls that are
        // read: it passes the variable's address.
        let src = "void w(int *p) { *p = 0; }\n\
                   int h(void) { int x __attribute__((cleanup(w))) = 1; return x; }\n";
        let prog = crate::c::parse_text("t.c", src, &crate::c::Options::default()).unwrap();
        let at = |name: &str| prog.funcs.iter().position(|f| &*f.name == name).unwrap();
        let exported: Vec<bool> = prog.funcs.iter().map(|f| !f.is_static).collect();
        let c = super::source_calls(&prog, &exported, &[]);
        assert_eq!(c.callers[at("w")], [at("h") as u32]);
        assert!(c.nonzero[at("w")][0] && c.nonzero_address[at("w")][0]);
    }

    /// Quotients and remainders of constants are constants, with C's rounding towards zero;
    /// a division by zero is no value.
    #[test]
    fn quotients_of_constants() {
        let src = "static int f(int a, unsigned b, int c) { return a + b + c; }\n\
                   int g(void) { int t[6]; return f(sizeof t / sizeof t[0], 7u % 4u, -7 / 2); }\n\
                   int h(void) { return f(1, 1u / 0u, 1); }\n";
        let prog = crate::c::parse_text("t.c", src, &crate::c::Options::default()).unwrap();
        let c = super::callers_except(&prog, &vec![false; prog.funcs.len()]);
        let f = prog.funcs.iter().position(|f| &*f.name == "f").unwrap();
        let set = |k: usize| c.given[f][k].as_ref().map(|s| s.iter().copied().collect::<Vec<_>>());
        assert_eq!(set(0), Some(vec![1, 6]));
        assert_eq!(set(1), None);
        assert_eq!(set(2), Some(vec![1, 0xffff_fffd]));
    }
}
