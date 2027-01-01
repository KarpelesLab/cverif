//! Which memory a call of a function can write, read from the function's source.
//!
//! A compiler that sees a callee works out more than whether it writes memory at all
//! (`results::writes_nothing`): it knows through which of its pointer parameters the callee
//! stores (GCC's modref summaries), and keeps a value it loaded before the call in a register
//! across it when the call cannot store there.  secp256k1's `secp256k1_eckey_pubkey_parse`
//! tests `pub[0]` before and after `secp256k1_fe_set_b32_limit(&x, pub + 1)`, which stores
//! only through its first parameter, a local of the caller: GCC reads the byte once.  Where
//! the call is compared as a call, the source side has to know the same thing, or it takes
//! the call to change every byte the callee could reach.
//!
//! The analysis is syntactic and errs towards "may write anything". It identifies a set
//! of pointer parameters for each function. On every defined execution that returns,
//! the function and its callees store only in their own automatic objects (which no
//! longer exist when the function returns) or in the objects these parameters pointed
//! into when the function was entered.
//!
//! A store is to an own object when its lvalue is a local of the function or a member of
//! one.  Otherwise the lvalue is reached through a pointer (`*p`, `p->m`, `p[i]`), and
//! where that pointer points is read from how its value is formed:
//!
//! * the value a pointer parameter was passed, or one of the values a local pointer of the
//!   function was given (every one of them: the analysis is insensitive to the order of the
//!   statements), for a local whose address is never taken and that is not volatile, so that
//!   the assignments to it by name are all the stores it gets;
//! * a pointer formed from another by pointer arithmetic (`p + i`, `p++`), which points
//!   into the same array object or just past it (C11 6.5.6p8: anything else is undefined);
//! * the address of an lvalue reached through a pointer (`&p->m`, `&p[i]`, an array member
//!   `p->a` used as a pointer), which lies in the object `p` points into (C11 6.5.2.3,
//!   6.5.3.2p3: the member is part of the object the access designates, and an access
//!   outside the object is undefined);
//! * a conversion of a pointer to another pointer type, which keeps the address (C11
//!   6.3.2.3p7);
//! * the address of a local of the function, or of a member or element of one: an own
//!   object.
//!
//! Every other value may point anywhere: a pointer loaded from memory or from a local that
//! is not followed, an integer converted to a pointer (a pointer taken through an integer
//! included), a constant, the address of an object with static storage or of a string
//! literal, the result of a call. A function may write anything if it stores through such
//! a pointer, stores to an object with static storage by name, writes a volatile object,
//! uses inline assembly, a variable-length array, `alloca`, a compound literal or variable
//! arguments, or calls through a pointer. The same holds for a call of a function that
//! may write anything, that is not read here in full, that the linker may replace, or
//! that callers may take for the C library's of its name (whose call then stores what
//! the library's function does).
//!
//! A volatile read observes a fresh value and leaves ordinary memory unchanged, just as
//! when the body is followed (`CExec::volatile_read`). A direct call declared `noreturn`
//! cannot occur on a path that returns (C11 6.7.4p8). In either case we still compare
//! every call of the helper with its own result (#306).
//!
//! A call of a function that stores only through some of its parameters stores where the
//! arguments passed for those point: each must be formed as above, and the parameters of
//! the caller it is formed from are stored through by the caller.  The sets are the least
//! ones that satisfy this for every function at once, which holds for recursion too: by
//! induction on the depth of the calls an execution makes, every store it makes is where
//! the sets say.
//!
//! Nothing is said of what the function reads, nor of where the pointers it is given may
//! be kept (see `borrow`).  The claim is about the source; a caller relying on it is correct
//! if the callee's code is its source, which is what comparing a call as a call rests on in
//! any case.

use super::ast::*;

/// Where a pointer value may point: into the objects these parameters of the function
/// pointed into at its entry (bit `i` for parameter `i`), into objects of the function's
/// own, or, with `other`, anywhere.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Roots {
    params: u32,
    other: bool,
}

/// Into an object of the function's own, or nowhere.
const OWN: Roots = Roots {
    params: 0,
    other: false,
};
const ANYWHERE: Roots = Roots { params: 0, other: true };

impl Roots {
    fn or(self, o: Roots) -> Roots {
        Roots {
            params: self.params | o.params,
            other: self.other | o.other,
        }
    }
}

/// The function may write anything.
struct Anything;

/// What a function's body says on its own: the parameters it stores through, and its calls
/// with where each argument may point.
struct Own {
    params: u32,
    calls: Vec<(u32, Vec<Roots>)>,
}

/// For every function: the pointer parameters its source may store through (bit `i` for
/// parameter `i`), where every store on a returning path is to an own object or through
/// one of them (see above); `None` for a function that may write anything. Nothing is said
/// of the functions marked in `unknown`, nor of those the front end could not read in full.
pub(crate) fn written_params(prog: &Program, unknown: &[bool]) -> Vec<Option<u32>> {
    let own: Vec<Option<Own>> = (0..prog.funcs.len())
        .map(|fid| {
            if unknown.get(fid).copied().unwrap_or(false) {
                return None;
            }
            own_writes(prog, fid as u32)
        })
        .collect();
    let mut res: Vec<Option<u32>> = own.iter().map(|o| o.as_ref().map(|o| o.params)).collect();
    loop {
        let mut changed = false;
        for (fid, o) in own.iter().enumerate() {
            let (Some(o), Some(mask)) = (o, res[fid]) else {
                continue;
            };
            let mut all = Some(mask);
            for (callee, args) in &o.calls {
                let Some(mut mask) = all else { break };
                all = res[*callee as usize].and_then(|theirs| {
                    for k in (0..32).filter(|k| theirs >> k & 1 == 1) {
                        match args.get(k) {
                            Some(r) if !r.other => mask |= r.params,
                            _ => return None,
                        }
                    }
                    Some(mask)
                });
            }
            if all != res[fid] {
                res[fid] = all;
                changed = true;
            }
        }
        if !changed {
            return res;
        }
    }
}

/// The function a call calls by name.
fn direct(e: &Expr) -> Option<u32> {
    match &e.kind {
        EK::Func(f) => Some(*f),
        EK::Addr(f) | EK::Cast(f) => direct(f),
        _ => None,
    }
}

fn own_writes(prog: &Program, fid: u32) -> Option<Own> {
    let f = &prog.funcs[fid as usize];
    let body = f.body.as_ref()?;
    if f.opaque
        || f.unsupported.is_some()
        || f.asm.is_some()
        || !f.asm_blocks.is_empty()
        || f.naked
        || !f.nested.is_empty()
        || f.variadic_def
        || !f.ty.proto
        || f.ty.params.len() != f.nparams
        || body.blocks.is_empty()
        || prog.rust.contains_key(&fid)
    {
        return None;
    }
    // The locals followed: pointers that are only ever loaded and assigned by name.
    let mut plain: Vec<bool> = (f.locals.iter())
        .map(|l| !prog.is_volatile(l.ty) && matches!(prog.ty(prog.unqual(l.ty)), Type::Ptr(_)))
        .collect();
    fn scan(e: &Expr, plain: &mut [bool]) {
        match &e.kind {
            EK::Local(j) => plain[*j as usize] = false,
            EK::Load(x) if matches!(x.kind, EK::Local(_)) => {}
            EK::Assign(l, r) | EK::AssignOp(l, r, _) if matches!(l.kind, EK::Local(_)) => scan(r, plain),
            _ => e.children().into_iter().for_each(|c| scan(c, plain)),
        }
    }
    for b in &body.blocks {
        for op in &b.ops {
            match &op.kind {
                OpKind::Eval(e) => scan(e, &mut plain),
                OpKind::Init { items, .. } => items.iter().for_each(|i| scan(&i.1, &mut plain)),
            }
        }
        if let Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) = &b.term {
            scan(e, &mut plain);
        }
    }
    let mut w = Walk {
        prog,
        f,
        held: (0..f.locals.len())
            .map(|j| match j < f.nparams && j < 32 {
                true => Roots {
                    params: 1 << j,
                    other: false,
                },
                // (A parameter past the thirty-second, which has no bit: anywhere.)
                false if j < f.nparams => ANYWHERE,
                false => OWN,
            })
            .collect(),
        plain,
        grew: true,
        params: 0,
        calls: Vec::new(),
    };
    // (Until no local is given a further value: the last round then read every local with
    // all of its values.)
    while w.grew {
        w.grew = false;
        w.params = 0;
        w.calls.clear();
        for b in &body.blocks {
            for op in &b.ops {
                let r = match &op.kind {
                    OpKind::Eval(e) => w.value(e, ANYWHERE).map(|_| ()),
                    OpKind::Init { var, items, .. } => w.init(*var, items),
                };
                if r.is_err() {
                    return None;
                }
            }
            if let Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) = &b.term
                && w.value(e, ANYWHERE).is_err()
            {
                return None;
            }
        }
    }
    Some(Own {
        params: w.params,
        calls: w.calls,
    })
}

struct Walk<'a> {
    prog: &'a Program,
    f: &'a Func,
    /// The locals followed (see `own_writes`).
    plain: Vec<bool>,
    /// For each local followed: where the values it is given may point.
    held: Vec<Roots>,
    grew: bool,
    params: u32,
    calls: Vec<(u32, Vec<Roots>)>,
}

impl Walk<'_> {
    fn hold(&mut self, var: u32, r: Roots) {
        let h = &mut self.held[var as usize];
        let all = h.or(r);
        if all != *h {
            *h = all;
            self.grew = true;
        }
    }

    fn init(&mut self, var: u32, items: &[(u32, Expr)]) -> Result<(), Anything> {
        if self.prog.is_volatile(self.f.locals[var as usize].ty) {
            return Err(Anything);
        }
        for (_, e) in items {
            let r = self.value(e, ANYWHERE)?;
            if self.plain[var as usize] {
                self.hold(var, r);
            }
        }
        Ok(())
    }

    /// Where the lvalue `lv` is: `OWN` for a local of the function or a part of one.
    /// Accept a volatile lvalue only for a load. Its address may itself involve stores.
    fn place(&mut self, lv: &Expr, prev: Roots, load: bool) -> Result<Roots, Anything> {
        if !load && self.prog.is_volatile(lv.ty) {
            return Err(Anything);
        }
        match &lv.kind {
            EK::Local(j) if !load && self.prog.is_volatile(self.f.locals[*j as usize].ty) => Err(Anything),
            EK::Local(_) => Ok(OWN),
            EK::Deref(p) => self.value(p, prev),
            EK::Member(l, _) | EK::BitField(l, ..) => self.place(l, prev, load),
            EK::Global(_) | EK::Str(_) | EK::Func(_) => Ok(ANYWHERE),
            _ => Err(Anything),
        }
    }

    /// Where the value of `e` may point, having looked at every store and call in it.
    /// `prev` is that of `EK::Prev`.
    fn value(&mut self, e: &Expr, prev: Roots) -> Result<Roots, Anything> {
        let p = self.prog;
        let pointer = |t: TypeId| matches!(p.ty(p.unqual(t)), Type::Ptr(_));
        Ok(match &e.kind {
            EK::Const(_) | EK::FConst(_) | EK::VlaLive(_) | EK::ScopeEnd(_) | EK::RoundEnd(_) => ANYWHERE,
            EK::Prev => prev,
            EK::Load(lv) => match &lv.kind {
                EK::Local(j) if self.plain[*j as usize] && !p.is_volatile(e.ty) && !p.is_volatile(lv.ty) => {
                    self.held[*j as usize]
                }
                _ => {
                    self.place(lv, prev, true)?;
                    ANYWHERE
                }
            },
            EK::Addr(lv) => self.place(lv, prev, false)?,
            EK::Cast(a) => {
                let r = self.value(a, prev)?;
                if pointer(e.ty) && pointer(a.ty) { r } else { ANYWHERE }
            }
            EK::Neg(a) | EK::BitNot(a) | EK::LogNot(a) | EK::Bits(a, ..) => {
                self.value(a, prev)?;
                ANYWHERE
            }
            EK::PtrAdd(a, b, _) => {
                let r = self.value(a, prev)?;
                self.value(b, prev)?;
                r
            }
            EK::Bin(_, a, b) | EK::PtrDiff(a, b, _) | EK::LogAnd(a, b) | EK::LogOr(a, b) => {
                self.value(a, prev)?;
                self.value(b, prev)?;
                ANYWHERE
            }
            EK::Cond(c, a, b) => {
                self.value(c, prev)?;
                let r = self.value(a, prev)?;
                r.or(self.value(b, prev)?)
            }
            EK::Comma(a, b) => {
                self.value(a, prev)?;
                self.value(b, prev)?
            }
            EK::Assign(lv, rhs) => {
                let r = self.value(rhs, prev)?;
                self.store(lv, r, prev)?;
                r
            }
            EK::AssignOp(lv, new, _) => {
                let old = match &lv.kind {
                    EK::Local(j) if self.plain[*j as usize] => self.held[*j as usize],
                    _ => ANYWHERE,
                };
                let r = self.value(new, old)?;
                self.store(lv, r, prev)?;
                r.or(old)
            }
            EK::Call(callee, args) => {
                let Some(g) = direct(callee) else {
                    return Err(Anything);
                };
                let mut at = Vec::with_capacity(args.len());
                for a in args {
                    at.push(self.value(a, prev)?);
                }
                // Only stores on a path that returns can reach the caller after its call.
                if !p.is_noreturn(g) {
                    self.calls.push((g, at));
                }
                ANYWHERE
            }
            // (An lvalue where a value is expected: a structure, designated by where it is.)
            EK::Local(_)
            | EK::Global(_)
            | EK::Str(_)
            | EK::Func(_)
            | EK::Deref(_)
            | EK::Member(..)
            | EK::BitField(..) => {
                self.place(e, prev, false)?;
                ANYWHERE
            }
            EK::EntryReg(_)
            | EK::LabelAddr(_)
            | EK::Compound { .. }
            | EK::VaStart(_)
            | EK::VaArg(_)
            | EK::Alloca(..)
            | EK::Asm(_)
            | EK::AsmBlock(_) => return Err(Anything),
        })
    }

    /// A store to the lvalue `lv` of a value that may point to `r`.
    fn store(&mut self, lv: &Expr, r: Roots, prev: Roots) -> Result<(), Anything> {
        if let EK::Local(j) = &lv.kind
            && self.plain[*j as usize]
        {
            self.hold(*j, r);
            return Ok(());
        }
        let at = self.place(lv, prev, false)?;
        if at.other {
            return Err(Anything);
        }
        self.params |= at.params;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    const SRC: &str = r#"
        typedef struct { unsigned n[10]; } fe;
        struct sink { unsigned char *out; fe value; unsigned bits : 3; };
        extern void ext(fe *r);
        extern void *memcpy(void *d, const void *s, unsigned n);
        unsigned g;
        static unsigned s;
        static fe k;

        static void first(fe *r, const unsigned char *a) {
            unsigned i;
            for (i = 0; i < 10; i++) r->n[i] = a[i];
        }
        static int forwards(fe *r, const unsigned char *a) { first(r, a); return r->n[9] == 3; }
        static void swapped(const unsigned char *a, fe *r) { first(r, a); }
        static void member(struct sink *c, const unsigned char *a) { first(&c->value, a); c->bits = 1; }
        static void element(unsigned n[10], unsigned i) { n[i] = 1; }
        static void both(fe *r, unsigned char *a) { r->n[0] = a[0]; a[-1] = 0; }
        static void deep(fe *r, unsigned char *a) { both(r, a); }
        static void walks(fe *r, const unsigned char *a) {
            unsigned *p = r->n, *e = p + 10;
            while (p != e) *p++ = *a++;
        }
        static void either(fe *r, fe *q, int c) { fe *p = r; if (c) p = q; p->n[0] = 1; }
        static void chooses(fe *r, fe *q, int c) { (c ? r : q)->n[0] = 1; }
        static void reassigned(fe *r, fe *q) { r = q; r->n[0] = 1; }
        static void stepped(fe *r, fe *q) { q += 1; (void)q; r[1].n[0] = 1; *(unsigned *)((char *)r + 4) = 2; }
        static void pointer(fe **pp, fe *q) { *pp = q; }
        static int own(const fe *a) {
            fe t;
            unsigned *p = t.n;
            t = *a;
            p[1] = 2;
            first(&t, (const unsigned char *)a);
            return t.n[0];
        }
        static int reads(const fe *a) { return a->n[0] + g + s; }
        static fe makes(const unsigned char *a) { fe t; first(&t, a); return t; }
        static void assigns(fe *r, const unsigned char *a) { *r = makes(a); }
        static void recurses(fe *r, unsigned n) { if (n) { r->n[n % 10] = n; recurses(r, n - 1); } }

        static void counts(fe *r) { r->n[0] = 0; s++; }
        static void global(fe *r) { g = r->n[0]; }
        static void external(fe *r) { r->n[0] = 0; ext(r); }
        static void library(fe *r, const fe *a) { memcpy(r, a, sizeof *r); }
        static void loaded(struct sink *c) { c->out[0] = 1; }
        static void twice(fe **pp) { (*pp)->n[0] = 1; }
        static void integer(fe *r) { unsigned long u = (unsigned long)r; ((fe *)u)->n[0] = 1; }
        static void taken(fe *r, fe *q) { fe **pp = &r; *pp = q; r->n[0] = 1; }
        static void device(volatile unsigned *p) { *p = 1; }
        static unsigned status(fe *r, volatile unsigned *p) { r->n[0] = 1; return *p; }
        static void through(fe *r, void (*f)(fe *)) { f(r); }
        static void fixed(void) { *(unsigned *)0x20000000 = 1; }
        static void statics(const unsigned char *a) { first(&k, a); }
        static void passes_loaded(fe **pp, const unsigned char *a) { first(*pp, a); }
        static void null(fe *r, int c) { fe *p = 0; if (c) p = r; p->n[0] = 1; }
        static void ping(fe *r, unsigned n);
        static void pong(fe *r, unsigned n) { if (n) ping(r, n - 1); else s = 1; }
        static void ping(fe *r, unsigned n) { r->n[0] = n; pong(r, n); }
        static void calls_ping(fe *r) { ping(r, 3); }
        static int sum(int n, ...) { return n; }
        static void counter(fe *r) { static unsigned n; r->n[0] = n++; }
        static unsigned *inner(fe *r) { return r->n + 1; }
        static void returned(fe *r) { *inner(r) = 1; }
    "#;

    fn masks(unknown: &[&str]) -> impl Fn(&str) -> Option<u32> {
        let prog = crate::c::parse_text("t.c", SRC, &crate::c::Options::default()).unwrap();
        let index = |name: &str| prog.funcs.iter().position(|f| &*f.name == name).unwrap();
        let mut marked = vec![false; prog.funcs.len()];
        for name in unknown {
            marked[index(name)] = true;
        }
        let res = super::written_params(&prog, &marked);
        move |name: &str| res[prog.funcs.iter().position(|f| &*f.name == name).unwrap()]
    }

    /// The parameters a function stores through, itself or in what it calls.
    #[test]
    fn stores_through_parameters() {
        let m = masks(&[]);
        for (name, want) in [
            ("first", 0b01),
            ("forwards", 0b01),
            ("swapped", 0b10),
            ("member", 0b01),
            ("element", 0b01),
            ("both", 0b11),
            ("deep", 0b11),
            ("walks", 0b01),
            ("either", 0b11),
            ("chooses", 0b11),
            // (Whatever the order of the statements: every value the local is given.)
            ("reassigned", 0b11),
            ("stepped", 0b01),
            ("pointer", 0b01),
            ("own", 0),
            ("reads", 0),
            ("status", 0b01),
            ("makes", 0),
            ("assigns", 0b01),
            ("recurses", 0b01),
            ("inner", 0),
        ] {
            assert_eq!(m(name), Some(want), "{name}");
        }
    }

    /// Anything else is a function that may write anything, and so is what calls it.
    #[test]
    fn stores_elsewhere() {
        let m = masks(&[]);
        for name in [
            "counts",
            "global",
            "external",
            "library",
            "loaded",
            "twice",
            "integer",
            "taken",
            "device",
            "through",
            "fixed",
            "statics",
            "passes_loaded",
            "null",
            "ping",
            "pong",
            "calls_ping",
            "sum",
            "counter",
            "returned",
            "ext",
            "memcpy",
        ] {
            assert_eq!(m(name), None, "{name}");
        }
    }

    /// Memory preserved across a call does not imply purity. Keep every store in
    /// the address of a volatile load and every call that might return (#306).
    #[test]
    fn stores_on_returning_paths() {
        let source = r#"
            extern _Noreturn void stop(void);
            extern void report(void);
            unsigned count;
            static unsigned sample(volatile unsigned *p) { return *p; }
            static void check(unsigned x) { if (!x) stop(); }
            static void both(volatile unsigned *p) { check(sample(p)); }
            static void store(unsigned *out, volatile unsigned *p) { check(*p); *out = 1; }
            static unsigned index(volatile unsigned *p) { return p[count++]; }
            static void indirect(unsigned *volatile *p) { **p = 1; }
            static void counted(unsigned x) { if (!x) stop(); ++count; }
            static void returns(unsigned x) { if (!x) report(); }
        "#;
        let prog = crate::c::parse_text("t.c", source, &crate::c::Options::default()).unwrap();
        let masks = super::written_params(&prog, &[]);
        let pure = crate::c::results::writes_nothing(&prog, &[]);
        for (name, want) in [
            ("sample", Some(0)),
            ("check", Some(0)),
            ("both", Some(0)),
            ("store", Some(1)),
            ("index", None),
            ("indirect", None),
            ("counted", None),
            ("returns", None),
        ] {
            let i = prog.funcs.iter().position(|f| &*f.name == name).unwrap();
            assert_eq!(masks[i], want, "{name}");
            assert!(!pure[i], "{name}");
        }
    }

    /// Nothing is said of a function the linker may replace, nor of what calls it.
    #[test]
    fn unknown_functions() {
        let m = masks(&["first"]);
        for name in ["first", "forwards", "swapped", "member", "own", "makes", "assigns"] {
            assert_eq!(m(name), None, "{name}");
        }
        assert_eq!(m("both"), Some(0b11));
        assert_eq!(m("walks"), Some(0b01));
    }
}
