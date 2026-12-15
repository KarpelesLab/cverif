#![no_std]
use core::mem::size_of;
type Word = u32;
const COUNT: usize = 1;

#[repr(C)]
#[derive(Default)]
pub struct Rec {
    pub n: u32,
}
impl Rec {
    fn default() -> Self {
        Rec { n: 7 }
    }
}

#[unsafe(no_mangle)]
pub fn forward(x: u32) -> u32 {
    let n: Word = x as Word;
    type Word = Byte;
    type Byte = u8;
    n as u32
}

#[unsafe(no_mangle)]
pub fn nested() -> u32 {
    type Word = u16;
    let capture = || size_of::<Word>() as u32;
    let a = {
        type Word = u8;
        capture() ^ Word::MAX as u32
    };
    a ^ (size_of::<Word>() as u32) ^ (size_of::<self::Word>() as u32)
}

#[unsafe(no_mangle)]
pub fn blocks() -> u32 {
    let x = {
        type Temp = u8;
        size_of::<Temp>() as u32
    };
    let y = {
        type Temp = u32;
        size_of::<Temp>() as u32
    };
    x ^ y
}

#[unsafe(no_mangle)]
pub fn defaults() -> u32 {
    type View = Rec;
    let x: View = Default::default();
    x.n ^ View::default().n
}

#[unsafe(no_mangle)]
pub fn local(x: u32) -> u32 {
    let a = Alias {
        lo: x as Byte,
        ..Alias::default()
    };
    type Alias = Data;
    #[derive(Default)]
    struct Data {
        lo: Byte,
        hi: u32,
    }
    type Byte = u8;
    (a.lo as u32) ^ a.hi
}

#[unsafe(no_mangle)]
pub fn dependencies() -> u32 {
    type Buffer = [Word; COUNT];
    const COUNT: Length = size_of::<Other>();
    type Other = u32;
    type Length = usize;
    type Word = u16;
    let b: Buffer = Default::default();
    (size_of::<Buffer>() as u32) ^ (b[0] as u32) ^ (crate::COUNT as u32)
}

#[unsafe(no_mangle)]
pub fn typed() -> u32 {
    type Number = u32;
    type Pair = (Number, u8);
    type Maybe = Option<Number>;
    let s = Pair::default();
    let m = Maybe::default();
    match m {
        Some(n) => n,
        None => s.0,
    }
}

#[unsafe(no_mangle)]
pub fn import() -> u32 {
    use core::mem::size_of as width;
    type W = Word;
    let n = {
        type W = u16;
        width::<W>()
    };
    (n ^ width::<W>()) as u32
}

#[unsafe(no_mangle)]
pub fn primitive() -> u32 {
    type Item = u32;
    (Item::default() as u32) ^ Item::BITS
}

#[unsafe(no_mangle)]
pub fn reference(a: &u32) -> u32 {
    type WordPtr = *const u32;
    let p: WordPtr = a as *const u32;
    unsafe { *p }
}

#[repr(C)]
#[derive(Default)]
pub struct Cell<T>(T);

#[unsafe(no_mangle)]
pub fn generic() -> u32 {
    type Alias = Cell<u32>;
    Alias::default().0
}

trait HasTy {
    type Ty;
}
impl HasTy for Rec {
    type Ty = u16;
}

#[unsafe(no_mangle)]
pub fn associated() -> u32 {
    type Alias = <Rec as HasTy>::Ty;
    Alias::BITS
}

#[unsafe(no_mangle)]
pub fn via_nested_const() -> u32 {
    type Other = u16;
    const N: usize = 4;
    type Buf = [Other; N];
    let count = {
        type Other = u8;
        const N: usize = 2;
        type Buf = [Other; N];
        size_of::<Buf>()
    };
    (count ^ size_of::<Buf>()) as u32
}

#[unsafe(no_mangle)]
pub fn via_borrow(a: &u32) -> u32 {
    type Word = u32;
    let r: &Word = a;
    *r
}
