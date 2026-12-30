#![no_std]

#[repr(transparent)]
pub struct Word(pub u32);

impl Word {
    pub const fn new(x: u32) -> Self {
        #[allow(dead_code)]
        trait AssertSync: Sync {}
        impl AssertSync for Word {}

        Self(x)
    }

    fn adjusted(&self) -> u32 {
        self.0.wrapping_add(1)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn adjusted(x: u32) -> u32 {
    Word(x).adjusted()
}
