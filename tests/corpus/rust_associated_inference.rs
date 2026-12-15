#![no_std]

mod input {
    pub type Index = usize;

    #[repr(C)]
    pub struct Word(pub u32);

    pub trait Read<K> {
        type Item;
        fn read(&self) -> Self::Item;
    }

    pub trait Source<K>: Read<K> {}

    impl Read<usize> for Word {
        type Item = Index;
        fn read(&self) -> Self::Item {
            self.0 as Index ^ 19
        }
    }
    impl Source<usize> for Word {}

    impl Read<u32> for Word {
        type Item = u32;
        fn read(&self) -> Self::Item {
            self.0 ^ 23
        }
    }
    impl Source<u32> for Word {}

    impl Word {
        pub fn read(&self) -> u32 {
            self.0 ^ 29
        }
    }
}

mod operations {
    use crate::input::Source as Access;

    #[inline(never)]
    pub fn index<T, R: Access<usize, Item = T>>(x: &R) -> T {
        x.read()
    }

    #[inline(always)]
    pub fn keyed<K, R, T>(x: &R, _key: K) -> T
    where
        R: Access<K, Item = T>,
    {
        x.read()
    }

    #[inline(always)]
    pub fn anonymous<T>(x: &impl Access<u32, Item = T>) -> T {
        x.read()
    }
}

use input::Word;

#[unsafe(no_mangle)]
pub fn by_index(x: &Word) -> usize {
    operations::index(x)
}

#[unsafe(no_mangle)]
pub fn by_key(x: &Word, key: u32) -> u32 {
    operations::keyed(x, key) ^ key
}

#[unsafe(no_mangle)]
pub fn by_argument(x: &Word) -> u32 {
    operations::anonymous(x)
}

#[unsafe(no_mangle)]
pub fn concrete(x: &Word) -> u32 {
    x.read()
}
