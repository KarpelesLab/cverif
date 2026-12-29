//! What the type model of [`super::ast`] does not keep of a C type, and the comparison of two
//! types that needs it.
//!
//! The model has no `const` and no `restrict`, reads plain `char` as the `signed char` or
//! `unsigned char` it behaves as, `long double` as `double` and an enumerated type as its
//! integer type: none of them changes what an access reads or writes.  They do change which
//! types are compatible (C11 6.2.7, 6.7.3p10, 6.7.6.1p2), and with that the association
//! `_Generic` selects and the value of `__builtin_types_compatible_p`.  So the parser keeps,
//! beside the model's type of what a declaration declares and of the expressions whose type
//! it can follow, an [`Exact`]: the missing facts, in the shape of the type.  Where it did
//! not follow them the fact is unknown, and a comparison that depends on it answers
//! [`Tri::Maybe`], which the parser refuses to decide.

use super::ast::{DOUBLE, Program, Type, TypeId};
use std::sync::Arc as Rc; // (as in `parse`)

pub(crate) const CONST: u8 = 1;
pub(crate) const RESTRICT: u8 = 2;

/// What the model does not say of a type that is no pointer, array or function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Leaf {
    /// The type the model has: `int`, `unsigned char`, `double`, a structure...
    Plain,
    /// Plain `char` (the model has `unsigned char`, or `signed char` under -fsigned-char).
    Char,
    /// `long double` (the model has `double`).
    LongDouble,
    /// An enumerated type (the model has its integer type).  Which one is not kept.
    Enum,
}

/// The facts the model does not keep, in the shape of the type they are about.
#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) enum Exact {
    /// Not followed: nothing is known of the type beyond the model's.
    #[default]
    Unknown,
    Leaf(Leaf),
    /// A pointer: the `const` and `restrict` of the type it points to, and that type.
    Ptr(u8, Rc<Exact>),
    /// An array: the qualifiers of its element type, and that type.
    Array(u8, Rc<Exact>),
    /// A function: the type it returns (`Unknown` where that is qualified), and the types
    /// of its parameters as adjusted (C11 6.7.6.3p7, p8), without their own qualifiers.
    Func(Rc<Exact>, Rc<[Exact]>),
}

impl Exact {
    /// Is all of the type followed, and which type it is known with it: nothing in it is
    /// unknown, and no part of it is an enumerated type (which one is not kept).
    pub(crate) fn settled(&self) -> bool {
        match self {
            Exact::Unknown | Exact::Leaf(Leaf::Enum) => false,
            Exact::Leaf(_) => true,
            Exact::Ptr(_, e) | Exact::Array(_, e) => e.settled(),
            Exact::Func(r, ps) => r.settled() && ps.iter().all(Exact::settled),
        }
    }
}

/// A type with its own `const` and `restrict`: `None` where they are not known.
#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct Xq {
    pub quals: Option<u8>,
    pub x: Exact,
}

impl Xq {
    pub(crate) fn leaf(leaf: Leaf) -> Xq {
        Xq {
            quals: Some(0),
            x: Exact::Leaf(leaf),
        }
    }

    pub(crate) fn of(x: Exact) -> Xq {
        Xq { quals: Some(0), x }
    }

    /// The type with the qualifiers `q` added.  Qualifying an array type qualifies its
    /// element type, not the array (C11 6.7.3p9).
    pub(crate) fn qualified(self, q: u8) -> Xq {
        fn element(x: &Exact, q: u8) -> Exact {
            match x {
                Exact::Array(eq, e) if matches!(**e, Exact::Array(..)) => Exact::Array(*eq, Rc::new(element(e, q))),
                Exact::Array(eq, e) => Exact::Array(eq | q, e.clone()),
                other => other.clone(),
            }
        }
        if q == 0 {
            return self;
        }
        match self.x {
            Exact::Array(..) => Xq {
                quals: self.quals,
                x: element(&self.x, q),
            },
            x => Xq {
                quals: self.quals.map(|own| own | q),
                x,
            },
        }
    }

    /// The type with the qualifiers of `outer` added, where those are known: the type of a
    /// member of an object that has them (C11 6.5.2.3p3).
    pub(crate) fn within(self, outer: Option<u8>) -> Xq {
        match outer {
            Some(q) => self.qualified(q),
            None => Xq::default(),
        }
    }

    pub(crate) fn pointer_to(self) -> Xq {
        match self.quals {
            Some(q) => Xq::of(Exact::Ptr(q, Rc::new(self.x))),
            None => Xq::default(),
        }
    }

    pub(crate) fn array_of(self) -> Xq {
        match self.quals {
            Some(q) => Xq::of(Exact::Array(q, Rc::new(self.x))),
            None => Xq::default(),
        }
    }

    /// The type of the value: an array is a pointer to its first element and a function a
    /// pointer to it (C11 6.3.2.1p3, p4), anything else loses its qualifiers (p2).
    pub(crate) fn value(self) -> Xq {
        Xq::of(match self.x {
            Exact::Array(q, e) => Exact::Ptr(q, e),
            f @ Exact::Func(..) => Exact::Ptr(0, Rc::new(f)),
            x => x,
        })
    }

    /// The type a pointer value of this type points to.
    pub(crate) fn pointee(&self) -> Xq {
        match &self.x {
            Exact::Ptr(q, e) => Xq {
                quals: Some(*q),
                x: (**e).clone(),
            },
            _ => Xq::default(),
        }
    }

    /// The type of a call of a function, or of a pointer to a function, of this type.
    pub(crate) fn result(&self) -> Xq {
        match &self.x {
            Exact::Func(r, _) => Xq::of((**r).clone()),
            Exact::Ptr(_, f) => match &**f {
                Exact::Func(r, _) => Xq::of((**r).clone()),
                _ => Xq::default(),
            },
            _ => Xq::default(),
        }
    }

    /// The type of a parameter declared with this type, as adjusted, in the type of its
    /// function: without its own qualifiers (C11 6.7.6.3p15).
    pub(crate) fn parameter(self) -> Exact {
        self.value().x
    }

    /// The type of the object a parameter declared with this type is, as adjusted (C11
    /// 6.7.6.3p7, p8): its own qualifiers stay, and those of a pointer made of an array are
    /// the ones written between the brackets, which `quals` holds for such a declarator.
    pub(crate) fn adjusted(self) -> Xq {
        match self.x {
            Exact::Array(q, e) => Xq {
                quals: self.quals,
                x: Exact::Ptr(q, e),
            },
            f @ Exact::Func(..) => Xq::of(Exact::Ptr(0, Rc::new(f))),
            x => Xq { quals: self.quals, x },
        }
    }

    /// The type of a function returning this type, with the parameters `params`.
    pub(crate) fn returned_by(self, params: Vec<Exact>) -> Xq {
        let ret = if self.quals == Some(0) { self.x } else { Exact::Unknown };
        Xq::of(Exact::Func(Rc::new(ret), params.into()))
    }
}

/// The answer to whether two types are compatible: `Maybe` where it depends on a fact that
/// was not followed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Tri {
    No,
    Maybe,
    Yes,
}

/// The `volatile` and `_Atomic` of the type `t` as a pointed-to or element type.  (Those
/// of an array type are its elements', which the comparison of the elements sees.)
fn model_quals(p: &Program, t: TypeId) -> (bool, bool) {
    match p.ty(t) {
        Type::Array(..) => (false, false),
        _ => (p.is_volatile(t), p.is_atomic(t)),
    }
}

/// Are the types `a` and `b` compatible (C11 6.2.7), their own qualifiers left aside: `xa`
/// and `xb` say of each what the model does not.  `top`: the two are compared as a whole,
/// not as what a pointer points to or a function takes, so the qualifiers of the elements
/// of an array are left aside too (they are the array's own).
///
/// Measured on GCC 16.2.1 and clang 22.1.8, which agree on all of it: a pointer to a
/// `const` type is compatible with no pointer to the type without it, plain `char` with
/// neither `signed char` nor `unsigned char`, `long double` not with `double`, an
/// enumerated type with its integer type and not with another enumerated type, an array of
/// unknown size with one of any size, and a function without a prototype with one whose
/// parameters are of types the default promotions leave alone.
pub(crate) fn compatible(p: &Program, a: TypeId, xa: &Exact, b: TypeId, xb: &Exact, top: bool) -> Tri {
    if p.is_vector(a) || p.is_vector(b) {
        return if a == b { Tri::Yes } else { Tri::Maybe };
    }
    // (A type marked `may_alias` and the same type without the mark: not measured.)
    let cap = if p.is_may_alias(a) != p.is_may_alias(b) {
        Tri::Maybe
    } else {
        Tri::Yes
    };
    let unknown = Exact::Unknown;
    // The qualifiers of what the two point to, or are arrays of, and its two types.
    let inside = |pa: TypeId, pb: TypeId, qa: Option<u8>, qb: Option<u8>, ia: &Exact, ib: &Exact, top: bool| {
        if !top && model_quals(p, pa) != model_quals(p, pb) {
            return Tri::No;
        }
        // (The qualifiers of an array of arrays are those of the innermost elements, and
        // an array type has none of its own: what is said here of one is not about it.)
        let array = matches!(p.ty(pa), Type::Array(..)) || matches!(p.ty(pb), Type::Array(..));
        let inner = compatible(p, pa, ia, pb, ib, top && matches!(p.ty(pa), Type::Array(..)));
        match (qa, qb) {
            _ if array => inner,
            _ if top => inner,
            (Some(x), Some(y)) if x != y => Tri::No,
            (Some(_), Some(_)) => inner,
            _ => inner.min(Tri::Maybe),
        }
    };
    let r = match (p.ty(a), p.ty(b)) {
        (Type::Ptr(pa), Type::Ptr(pb)) => {
            let (qa, ia) = match xa {
                Exact::Ptr(q, i) => (Some(*q), &**i),
                _ => (None, &unknown),
            };
            let (qb, ib) = match xb {
                Exact::Ptr(q, i) => (Some(*q), &**i),
                _ => (None, &unknown),
            };
            inside(*pa, *pb, qa, qb, ia, ib, false)
        }
        (Type::Array(ea, na), Type::Array(eb, nb)) => {
            if matches!((na, nb), (Some(x), Some(y)) if x != y) {
                return Tri::No;
            }
            let (qa, ia) = match xa {
                Exact::Array(q, i) => (Some(*q), &**i),
                _ => (None, &unknown),
            };
            let (qb, ib) = match xb {
                Exact::Array(q, i) => (Some(*q), &**i),
                _ => (None, &unknown),
            };
            inside(*ea, *eb, qa, qb, ia, ib, top)
        }
        (Type::Func(fa), Type::Func(fb)) => {
            let parts = |x: &'_ Exact, n: usize| match x {
                Exact::Func(r, ps) if ps.len() == n => Some(((**r).clone(), ps.clone())),
                _ => None,
            };
            let (pxa, pxb) = (parts(xa, fa.params.len()), parts(xb, fb.params.len()));
            let ret = |x: &Option<(Exact, Rc<[Exact]>)>| x.as_ref().map_or(Exact::Unknown, |x| x.0.clone());
            let param =
                |x: &Option<(Exact, Rc<[Exact]>)>, i: usize| x.as_ref().map_or(Exact::Unknown, |x| x.1[i].clone());
            let mut r = compatible(p, fa.ret, &ret(&pxa), fb.ret, &ret(&pxb), false);
            // (Qualifiers on the type returned, and `cmse_nonsecure_call`: not measured.)
            if model_quals(p, fa.ret) != model_quals(p, fb.ret) || fa.nonsecure != fb.nonsecure {
                r = r.min(Tri::Maybe);
            }
            match (fa.proto, fb.proto) {
                (true, true) => {
                    if fa.variadic != fb.variadic || fa.params.len() != fb.params.len() {
                        return Tri::No;
                    }
                    for i in 0..fa.params.len() {
                        r = r.min(compatible(
                            p,
                            fa.params[i],
                            &param(&pxa, i),
                            fb.params[i],
                            &param(&pxb, i),
                            true,
                        ));
                    }
                }
                // (An old-style definition has parameters of its own: not compared.)
                (false, false) => {
                    if !(fa.params.is_empty() && fb.params.is_empty()) {
                        r = r.min(Tri::Maybe);
                    }
                }
                _ => {
                    let (f, px) = if fa.proto { (fa, &pxa) } else { (fb, &pxb) };
                    let other = if fa.proto { fb } else { fa };
                    if f.variadic {
                        return Tri::No;
                    }
                    if !other.params.is_empty() {
                        r = r.min(Tri::Maybe);
                    }
                    for (i, &t) in f.params.iter().enumerate() {
                        match p.ty(t) {
                            Type::Bool | Type::Float { size: 4 } => return Tri::No,
                            Type::Int { size, .. } if *size < 4 => return Tri::No,
                            // (An enumerated type of the size of `int`: is it the type its
                            // promotion gives?  Not measured.)
                            Type::Int { .. } if !matches!(param(px, i), Exact::Leaf(Leaf::Plain)) => {
                                r = r.min(Tri::Maybe);
                            }
                            _ => {}
                        }
                    }
                }
            }
            r
        }
        (Type::Record(x), Type::Record(y)) => {
            if x == y {
                Tri::Yes
            } else {
                Tri::No
            }
        }
        (Type::Void, Type::Void) | (Type::Bool, Type::Bool) => Tri::Yes,
        (ta @ (Type::Int { .. } | Type::Float { .. }), tb @ (Type::Int { .. } | Type::Float { .. })) => {
            if ta != tb {
                return Tri::No;
            }
            let plain_char = p.ty(p.plain_char()) == ta;
            let double = p.ty(DOUBLE) == ta;
            let integer = matches!(ta, Type::Int { .. });
            // What is known of each, where it can be true of this type at all.
            let known = |x: &Exact| match x {
                Exact::Leaf(Leaf::Char) if !plain_char => None,
                Exact::Leaf(Leaf::LongDouble) if !double => None,
                Exact::Leaf(Leaf::Enum) if !integer => None,
                Exact::Leaf(l) => Some(*l),
                _ => None,
            };
            match (known(xa), known(xb)) {
                (Some(Leaf::Enum), Some(Leaf::Enum)) => Tri::Maybe,
                (Some(Leaf::Enum), Some(Leaf::Plain)) | (Some(Leaf::Plain), Some(Leaf::Enum)) => Tri::Yes,
                (Some(x), Some(y)) if x == y => Tri::Yes,
                (Some(_), Some(_)) => Tri::No,
                // One is the type the model has, the other that type or one the model reads
                // as it: an enumerated type is compatible with it, plain `char` and `long
                // double` are not.
                (Some(Leaf::Plain), None) | (None, Some(Leaf::Plain)) if !plain_char && !double => Tri::Yes,
                // Two types of which nothing more is known: two enumerated types, at worst.
                (None, None) if !integer && !double => Tri::Yes,
                _ => Tri::Maybe,
            }
        }
        _ => return Tri::No,
    };
    r.min(cap)
}
