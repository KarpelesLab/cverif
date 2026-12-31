//! Calls of a method that the type has itself, where a trait in scope has
//! one of the same name. Each function says in a comment which of the two
//! rustc calls.
#![no_std]
#![allow(dead_code, unused_mut)]

// An iterator with methods of its own under names of `Iterator`.
#[repr(C)]
pub struct It {
    n: u32,
}
impl Iterator for It {
    type Item = u32;
    fn next(&mut self) -> Option<u32> {
        if self.n == 0 {
            None
        } else {
            self.n -= 1;
            Some(self.n)
        }
    }
}
impl It {
    pub fn count(&self) -> usize {
        77
    }
    pub fn last(&self) -> Option<u32> {
        Some(99)
    }
    pub fn nth(&self, n: usize) -> Option<u32> {
        Some(n as u32 + 1000)
    }
    pub fn peek(&self) -> u32 {
        self.n
    }
    pub fn into_iter(&self) -> It {
        It { n: 31 }
    }
}
// `Iterator::count`, which takes the iterator as it is.
#[unsafe(no_mangle)]
pub fn count_value(x: It) -> usize { x.count() }
// `Iterator::count` of `&mut It`.
#[unsafe(no_mangle)]
pub fn count_exclusive(x: &mut It) -> usize { x.count() }
// The type's own: a `&It` is what it takes.
#[unsafe(no_mangle)]
pub fn count_shared(x: &It) -> usize { x.count() }
// `Iterator::last`.
#[unsafe(no_mangle)]
pub fn last_value(x: It) -> u32 { x.last().unwrap_or(5) }
// The type's own: borrowed comes before mutably borrowed.
#[unsafe(no_mangle)]
pub fn nth_value(x: It) -> u32 { x.nth(1).unwrap_or(5) }
// `Iterator::nth`, which takes the `&mut It` as it is.
#[unsafe(no_mangle)]
pub fn nth_exclusive(x: &mut It) -> u32 { x.nth(1).unwrap_or(5) }
// The type's own: no trait has the name.
#[unsafe(no_mangle)]
pub fn peek_value(x: It) -> u32 { x.peek() }
// `IntoIterator::into_iter`, which every iterator has.
#[unsafe(no_mangle)]
pub fn iter_value(x: It) -> u32 { x.into_iter().n }

// A prelude re-export of `Iterator`, with a count method in the impl.
#[repr(C)]
pub struct Counted {
    n: u32,
}
impl core::prelude::v1::Iterator for Counted {
    type Item = u32;
    fn next(&mut self) -> Option<u32> {
        None
    }
    fn count(self) -> usize {
        40
    }
}
impl Counted {
    pub fn count(&self) -> usize {
        41
    }
}
// `Iterator::count`, as the impl has it.
#[unsafe(no_mangle)]
pub fn counted_value(x: Counted) -> usize { x.count() }

// A trait of the crate that the type implements.
#[repr(C)]
pub struct Own(u32);
trait Get {
    fn get(self) -> u32;
}
impl Get for Own {
    fn get(self) -> u32 {
        self.0.wrapping_add(1)
    }
}
impl Own {
    fn get(&self) -> u32 {
        self.0.wrapping_add(2)
    }
}
// `Get::get`.
#[unsafe(no_mangle)]
pub fn get_value(x: Own) -> u32 { x.get() }

// A trait of the crate that every type implements.
#[repr(C)]
pub struct Any(u32);
trait Pick {
    fn pick(self) -> u32;
}
impl<X> Pick for X {
    fn pick(self) -> u32 {
        11
    }
}
impl Any {
    fn pick(&self) -> u32 {
        self.0.wrapping_add(2)
    }
}
// `Pick::pick`.
#[unsafe(no_mangle)]
pub fn pick_value(x: Any) -> u32 { x.pick() }
// The type's own: a `&Any` is what it takes.
#[unsafe(no_mangle)]
pub fn pick_shared(x: &Any) -> u32 { x.pick() }
// `Pick::pick` of `&mut Any`.
#[unsafe(no_mangle)]
pub fn pick_exclusive(x: &mut Any) -> u32 { x.pick() }

// `Ord::max` behind a derive.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rank(u32);
impl Rank {
    fn max(&self, _other: Rank) -> Rank {
        Rank(7)
    }
}
// `Ord::max`.
#[unsafe(no_mangle)]
pub fn max_value(x: Rank, y: Rank) -> u32 { x.max(y).0 }

// A trait's method that borrows, and the type's own that borrows mutably.
#[repr(C)]
pub struct Cell(u32);
trait Read {
    fn read(&self) -> u32;
}
impl Read for Cell {
    fn read(&self) -> u32 {
        self.0.wrapping_add(1)
    }
}
impl Cell {
    fn read(&mut self) -> u32 {
        self.0.wrapping_add(2)
    }
}
// `Read::read`: borrowed comes before mutably borrowed.
#[unsafe(no_mangle)]
pub fn read_value(mut x: Cell) -> u32 { x.read() }

// A trait that the reference implements.
#[repr(C)]
pub struct Token(u32);
trait Take {
    fn take(self) -> u32;
}
impl Take for &Token {
    fn take(self) -> u32 {
        self.0.wrapping_add(1)
    }
}
impl Token {
    fn take(&mut self) -> u32 {
        self.0.wrapping_add(2)
    }
}
// `Take::take` of `&Token`.
#[unsafe(no_mangle)]
pub fn take_value(mut x: Token) -> u32 { x.take() }

// A method of the type that takes it as it is, and a trait's that borrows.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Word(u32);
trait Val {
    fn val(&self) -> u32;
}
impl Val for Word {
    fn val(&self) -> u32 {
        self.0.wrapping_add(1)
    }
}
impl Word {
    fn val(self) -> u32 {
        self.0.wrapping_add(2)
    }
}
// `Val::val`: a `&Word` is what it takes.
#[unsafe(no_mangle)]
pub fn val_shared(x: &Word) -> u32 { x.val() }
// The type's own.
#[unsafe(no_mangle)]
pub fn val_value(x: Word) -> u32 { x.val() }

// A type that implements none of them.
#[repr(C)]
pub struct Plain(u32);
impl Plain {
    fn count(&self) -> u32 {
        self.0.wrapping_add(3)
    }
    fn into_iter(&self) -> u32 {
        self.0.wrapping_add(4)
    }
    fn last(&mut self) -> u32 {
        self.0.wrapping_add(5)
    }
}
// The type's own, all three.
#[unsafe(no_mangle)]
pub fn plain_count(x: Plain) -> u32 { x.count() }
#[unsafe(no_mangle)]
pub fn plain_iter(x: Plain) -> u32 { x.into_iter() }
#[unsafe(no_mangle)]
pub fn plain_last(mut x: Plain) -> u32 { x.last() }

// `Into::into`, which every type has.
#[repr(C)]
pub struct Raw(u32);
impl From<Raw> for u32 {
    fn from(raw: Raw) -> u32 {
        raw.0.wrapping_add(1)
    }
}
impl Raw {
    fn into(&self) -> u32 {
        self.0.wrapping_add(2)
    }
}
// `Into::into`.
#[unsafe(no_mangle)]
pub fn into_value(x: Raw) -> u32 { x.into() }

// `PartialEq` of a reference, which the library implements where the type
// has it.
#[repr(C)]
#[derive(PartialEq)]
pub struct Same(u32);
impl Same {
    fn eq(&self, _other: &Same) -> bool {
        false
    }
}
// The type's own: both borrow, and the type's comes first.
#[unsafe(no_mangle)]
pub fn eq_value(x: Same, y: Same) -> bool { x.eq(&y) }
// `PartialEq::eq` of `&mut Same`.
#[unsafe(no_mangle)]
pub fn eq_exclusive(x: &mut Same, y: &mut Same) -> bool { x.eq(&y) }

// A trait of the library that only an import brings into scope.
#[repr(C)]
pub struct Lent(pub u32);
impl Lent {
    pub fn borrow(&mut self) -> &u32 {
        self.0 = self.0.wrapping_add(1);
        &self.0
    }
}
pub mod imported {
    use super::Lent;
    use core::borrow::Borrow;
    // `Borrow::borrow`.
    #[unsafe(no_mangle)]
    pub fn borrow_imported(mut x: Lent) -> u32 { let r: &Lent = x.borrow(); r.0 }
}
pub mod plain {
    use super::Lent;
    // The type's own: `Borrow` is not in scope.
    #[unsafe(no_mangle)]
    pub fn borrow_plain(mut x: Lent) -> u32 { *x.borrow() }
}

// A trait of the crate that a glob import brings into scope.
#[repr(C)]
pub struct Zapped(pub u32);
impl Zapped {
    pub fn zap(&self) -> u32 {
        22
    }
}
pub mod zap {
    pub trait Zap {
        fn zap(self) -> u32;
    }
    impl Zap for super::Zapped {
        fn zap(self) -> u32 {
            21
        }
    }
}
pub mod globbed {
    use super::Zapped;
    use super::zap::*;
    // `Zap::zap`.
    #[unsafe(no_mangle)]
    pub fn zap_globbed(x: Zapped) -> u32 { x.zap() }
}
pub mod apart {
    use super::Zapped;
    // The type's own: `Zap` is not in scope.
    #[unsafe(no_mangle)]
    pub fn zap_apart(x: Zapped) -> u32 { x.zap() }
}
