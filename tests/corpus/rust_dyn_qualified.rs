#![no_std]

pub mod stream {
    pub trait Input<T> {
        fn get(&self, x: T) -> T;
        fn set(&mut self, x: T);
    }

    pub trait Both: Input<u32> + Input<usize> {
        fn complete(&self, x: u32) -> u32;
    }

    pub trait Left {
        fn map(&self, x: u32) -> u32;
    }

    pub trait Right {
        fn map(&self, x: u32) -> u32;
    }

    pub trait Join: Left + Right {
        fn count(&self) -> u32;
    }

    pub trait Stage<T> {
        type Output;
        fn convert(&self, x: T) -> Self::Output;
    }

    pub trait Codec<T>: Stage<T> {
        fn write(&mut self, x: Self::Output);
    }
}

use stream::{Both, Codec, Input as Reader, Join, Left, Stage};
type Count = usize;

#[unsafe(no_mangle)]
pub fn first(op: &dyn Both, x: u32) -> u32 {
    Reader::<u32>::get(op, x)
}

#[unsafe(no_mangle)]
pub fn second(op: &dyn Both, x: usize) -> usize {
    <dyn Both as Reader<Count>>::get(op, x)
}

#[unsafe(no_mangle)]
pub fn set(op: &mut dyn Both, x: usize) {
    Reader::<Count>::set(op, x ^ 3)
}

#[unsafe(no_mangle)]
pub fn after(op: &dyn Both, x: u32) -> u32 {
    Both::complete(op, x)
}

#[unsafe(no_mangle)]
pub fn left(op: &dyn Join, x: u32) -> u32 {
    Left::map(op, x ^ 19)
}

#[unsafe(no_mangle)]
pub fn right(op: &dyn Join, x: u32) -> u32 {
    <dyn Join as stream::Right>::map(op, x ^ 17)
}

#[unsafe(no_mangle)]
pub fn count(op: &dyn Join) -> u32 {
    Join::count(op)
}

#[unsafe(no_mangle)]
pub fn convert(op: &dyn Codec<u32, Output = i32>, x: u32) -> i32 {
    <dyn Codec<u32, Output = i32> as Stage<u32>>::convert(op, x) >> 5
}

#[unsafe(no_mangle)]
pub fn write(op: &mut dyn Codec<u32, Output = i32>, x: i32) {
    Codec::<u32>::write(op, x ^ 6)
}
