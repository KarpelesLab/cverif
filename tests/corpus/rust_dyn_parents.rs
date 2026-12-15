#![no_std]

pub trait Root {
    fn new() -> Self where Self: Sized;
    fn base(&self, x: u32) -> u32;
    fn other(&self, x: u32) -> u32;
}

pub mod branches {
    use crate::Root as Source;

    pub trait Left: Source {
        fn generic<T>(&self, arg: T) where Self: Sized;
        fn left(&self, x: u32) -> u32;
    }
    pub trait Right: super::Root {
        fn right(&mut self, x: u32) -> u32;
    }
    pub trait Inherited: Source {}
    pub trait Empty {
        fn hidden(&self) where Self: core::marker::Sized;
    }
}

use branches::Left as First;

pub trait Joint: First + branches::Right + branches::Inherited + branches::Empty {
    fn last(&self, x: u32) -> u32 {
        x
    }
}

pub trait Combined: Extra + Joint {
    fn end(&self, x: u32) -> u32;
}

pub trait Extra {
    fn consume(self);
    fn extra(&self, x: u32) -> u32;
}

#[unsafe(no_mangle)]
pub fn shared(op: &dyn Joint, x: u32) -> u32 {
    op.base(x)
}

#[unsafe(no_mangle)]
pub fn first_branch(op: &dyn Joint, x: u32) -> u32 {
    op.left(x)
}

#[unsafe(no_mangle)]
pub fn second_branch(op: &mut dyn Joint, x: u32) -> u32 {
    op.right(x)
}

#[unsafe(no_mangle)]
pub fn after_parents(op: &dyn Joint, x: u32) -> u32 {
    op.last(x)
}

#[unsafe(no_mangle)]
pub fn nested(op: &dyn Combined, x: u32) -> u32 {
    op.end(x)
}

#[unsafe(no_mangle)]
pub fn nested_parent(op: &dyn Combined, x: u32) -> u32 {
    op.last(x)
}
