#![no_std]
use core::mem::size_of;

type Word<T = u16> = T;
type Pair<T = u16, U = T> = (T, U);
type Fixed<T = u8, const N: usize = 3, const M: usize = N> = [T; M];
type Nested<T = u8, U = Word<T>> = (T, U);
type Fallible<T, E = u8> = Result<T, E>;

#[unsafe(no_mangle)]
pub fn default_word() -> u32 {
    let y: Word = Default::default();
    (!y) as u32
}

#[unsafe(no_mangle)]
pub fn default_pair() -> u32 {
    let pair: Pair = Default::default();
    (!pair.1) as u32
}

#[unsafe(no_mangle)]
pub fn earlier_type() -> u32 {
    let pair: Pair<u8> = Default::default();
    (!pair.1) as u32
}

#[unsafe(no_mangle)]
pub fn bare_size() -> u32 {
    size_of::<Fixed>() as u32
}

#[unsafe(no_mangle)]
pub fn earlier_const() -> u32 {
    size_of::<Fixed<u16, 6>>() as u32
}

#[unsafe(no_mangle)]
pub fn explicit() -> u32 {
    size_of::<Fixed<u32, 1, 7>>() as u32
}

#[unsafe(no_mangle)]
pub fn nested() -> u32 {
    let pair: Nested<u16> = Default::default();
    (!pair.1) as u32
}

#[unsafe(no_mangle)]
pub fn nested_argument() -> u32 {
    let pair: Pair<Word<u8>> = Default::default();
    (!pair.1) as u32
}

#[unsafe(no_mangle)]
pub fn read(x: &Fixed) -> u32 {
    x[1] as u32
}

#[unsafe(no_mangle)]
pub fn fallible(x: u32) -> Fallible<u32> {
    Ok(x)
}

mod widths {
    const COUNT: usize = 5;
    type Item = u16;
    pub type Array<Item = self::Item, const N: usize = COUNT> = [Item; N];
}

#[unsafe(no_mangle)]
pub fn defining_module() -> u32 {
    use crate::widths::Array as Imported;
    type Item = u8;
    const COUNT: usize = 1;
    (size_of::<Imported>() as u32) ^ ((size_of::<Imported<Item>>() as u32) << 8) ^ COUNT as u32
}

#[unsafe(no_mangle)]
pub fn defining_block() -> u32 {
    type Local<T = Width, const N: usize = LENGTH> = [T; N];
    const LENGTH: usize = 4;
    type Width = u16;
    {
        type Width = u32;
        const LENGTH: usize = 1;
        (size_of::<Local>() as u32) ^ ((size_of::<Local<Width>>() as u32) << 8) ^ LENGTH as u32
    }
}

#[repr(C)]
#[derive(Default)]
struct Cell<T> {
    x: T,
}

type Owned<T = u16> = Cell<T>;
impl Owned {
    fn default() -> Self {
        Self { x: 17 }
    }
}

#[unsafe(no_mangle)]
pub fn overridden() -> u32 {
    Cell::<u16>::default().x as u32
}

#[unsafe(no_mangle)]
pub fn direct_trait() -> u32 {
    <Owned as Default>::default().x as u32
}

#[repr(C)]
#[derive(Default)]
struct Record<A, B> {
    x: A,
    y: B,
}

type Forward<A = u8, B = A> = Record<A, B>;

#[unsafe(no_mangle)]
pub fn default_record() -> u32 {
    let f: Forward = Default::default();
    (!f.y) as u32
}

#[unsafe(no_mangle)]
pub fn partial_record() -> u32 {
    let f: Forward<u16> = Default::default();
    (!f.y) as u32
}

type Element = u16;
type Scoped<T = Element> = Cell<T>;

#[unsafe(no_mangle)]
pub fn scoped_trait() -> u32 {
    type Element = u8;
    let w = <Scoped as Default>::default();
    let other: Cell<u8> = Default::default();
    ((!w.x) as u32) ^ (other.x as u32) ^ Element::BITS
}
