#![no_std]

pub mod stream {
    pub trait Input {
        fn read(&self, x: Self::Word) -> Self::Word;
        type Word;
        fn alternate(&self, x: Self::Word) -> Self::Word;
        fn set(&mut self, x: Self::Word);
    }

    pub trait Left: Input {
        fn left(&self, x: Self::Word) -> Self::Word;
    }

    pub trait Right: Input {
        fn right(&self, x: Self::Word) -> Self::Word;
    }

    pub trait Metadata {
        type Key;
    }

    pub trait Codec: Left + Right + Metadata {
        fn hidden(&self)
        where
            Self: Sized;
        fn encode(&self, x: Self::Word, k: Self::Key) -> Self::Word;
    }
}

use stream::{Codec, Input as Reader};
type Index = usize;

#[unsafe(no_mangle)]
pub fn unsigned(op: &dyn Reader<Word = u32>, x: u32) -> u32 {
    op.read(x)
}

#[unsafe(no_mangle)]
pub fn signed(op: &dyn Reader<Word = i32>, x: i32) -> i32 {
    op.read(x) >> 3
}

#[unsafe(no_mangle)]
pub fn set_index(op: &mut dyn Reader<Word = Index>, x: usize) {
    op.set(x)
}

#[unsafe(no_mangle)]
pub fn inherited(op: &mut dyn Codec<Word = u32, Key = i32>, x: u32) {
    op.set(x ^ 17)
}

#[unsafe(no_mangle)]
pub fn branch(op: &dyn Codec<Key = i32, Word = u32>, x: u32) -> u32 {
    op.right(x)
}

#[unsafe(no_mangle)]
pub fn child(op: &dyn Codec<Word = u32, Key = i32>, x: u32, index: i32) -> u32 {
    op.encode(x, index)
}
