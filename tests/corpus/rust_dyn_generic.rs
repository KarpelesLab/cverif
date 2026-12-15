#![no_std]

pub mod stream {
    type Index = usize;

    pub trait Input<T> {
        fn get(&self, x: T) -> T;
        fn other(&self, x: T) -> T;
        fn put(&mut self, x: T);
    }

    pub trait Fixed: Input<Index> {}

    pub trait Frame<V, K>: Input<V> {
        type Output;
        fn frame(&self, value: V, tag: K) -> Self::Output;
    }

    pub trait Left<A, B>: Frame<B, A> {
        fn left(&self, key: A) -> B;
    }

    pub trait Right<A, B>: Frame<A, B> {
        fn right(&self, key: B) -> A;
    }

    pub trait Codec<X, Y>: Left<Y, X> + Right<X, Y> {
        fn hidden<T>(&self, x: T)
        where
            Self: Sized;
        fn encode(&self, a: X, b: X) -> Self::Output;
    }

    pub unsafe trait Raw<T: Copy> {
        unsafe fn fetch(&self, x: T) -> T;
    }
}

use stream::{Codec, Fixed, Input as Reader, Raw};
type Count = usize;

#[unsafe(no_mangle)]
pub fn unsigned(op: &dyn Reader<u32>, x: u32) -> u32 {
    op.get(x) >> 3
}

#[unsafe(no_mangle)]
pub fn signed(op: &dyn Reader<i32>, x: i32) -> i32 {
    op.get(x) >> 4
}

#[unsafe(no_mangle)]
pub fn mutable(op: &mut dyn Reader<Count>, x: usize) {
    op.put(x ^ 5)
}

#[unsafe(no_mangle)]
pub fn fixed(op: &dyn Fixed, x: usize) -> usize {
    op.other(x)
}

#[unsafe(no_mangle)]
pub fn shared(op: &dyn Codec<u32, i32, Output = i32>, x: u32) -> u32 {
    op.get(x ^ 23)
}

#[unsafe(no_mangle)]
pub fn inherited(op: &dyn Codec<u32, i32, Output = i32>, x: u32, tag: i32) -> i32 {
    op.frame(x, tag)
}

#[unsafe(no_mangle)]
pub fn branch(op: &dyn Codec<u32, i32, Output = i32>, key: i32) -> u32 {
    op.right(key)
}

#[unsafe(no_mangle)]
pub fn child(op: &dyn Codec<u32, i32, Output = i32>, x: u32, y: u32) -> i32 {
    op.encode(y, x)
}

#[unsafe(no_mangle)]
pub unsafe fn raw(op: &dyn Raw<isize>, x: isize) -> isize {
    unsafe { op.fetch(x ^ 1) }
}
