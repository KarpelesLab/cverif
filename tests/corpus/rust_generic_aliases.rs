#![no_std]
use core::mem::size_of;
type Id<T> = T;
type Pair<A, B> = (A, B);
type Fixed<T, const N: usize> = [T; N];
type Rev<A, B> = Pair<B, A>;
type Words<const N: usize> = Fixed<u16, N>;
type Maybe<T> = Option<T>;
type Outcome<T> = Result<T, u8>;
type Pointer<T> = *const T;

#[unsafe(no_mangle)]
pub fn id(x: Id<u32>) -> Id<u32> {
    x
}

#[unsafe(no_mangle)]
pub fn pair(x: u32, y: u32) -> Rev<u32, u32> {
    (y, x)
}

#[unsafe(no_mangle)]
pub fn sum_pair(p: Pair<u32, u32>) -> u32 {
    p.0 ^ p.1
}

#[unsafe(no_mangle)]
pub fn words() -> u32 {
    size_of::<Words<4>>() as u32
}

#[unsafe(no_mangle)]
pub fn read(a: &Fixed<u32, 3>) -> u32 {
    a[1]
}

#[unsafe(no_mangle)]
pub fn opt(x: u32) -> Maybe<u32> {
    Some(x)
}

#[unsafe(no_mangle)]
pub fn result(x: u32) -> Outcome<u32> {
    Ok(x)
}

#[unsafe(no_mangle)]
pub fn pointer(a: Pointer<u32>) -> u32 {
    unsafe { *a }
}

#[unsafe(no_mangle)]
pub fn simple(x: u32) -> u32 {
    let y: Id<u8> = x as u8;
    y as u32
}

#[unsafe(no_mangle)]
pub fn def() -> u32 {
    type LocalId<T> = T;
    LocalId::<u32>::default()
}

#[unsafe(no_mangle)]
pub fn nested(x: u32) -> u32 {
    let y: Id<Id<u8>> = x as u8;
    y as u32
}

#[unsafe(no_mangle)]
pub fn local() -> u32 {
    let a: Local<u16, 3> = Default::default();
    type Local<T, const N: usize> = [T; N];
    a[0] as u32
}

#[unsafe(no_mangle)]
pub fn shadow() -> u32 {
    type Word = u16;
    type Array<const N: usize> = [Word; N];
    {
        type Word = u8;
        let a: Array<3> = Default::default();
        (a[0] as u32) ^ Word::BITS
    }
}
#[repr(C)]
#[derive(Default)]
pub struct Cell<T> {
    x: T,
}
type Wrapped<T> = Cell<T>;
impl Wrapped<u32> {
    fn default() -> Self {
        Self { x: 7 }
    }
}

#[unsafe(no_mangle)]
pub fn by_trait() -> u32 {
    <Wrapped<u32> as Default>::default().x
}

#[unsafe(no_mangle)]
pub fn by_owner() -> u32 {
    Cell::<u32>::default().x
}

#[unsafe(no_mangle)]
pub fn wrapped(x: u32) -> u32 {
    let a: Wrapped<u32> = Wrapped::<u32> { x };
    a.x
}

#[unsafe(no_mangle)]
pub fn blank() -> u32 {
    Wrapped::<u32>::default().x
}

#[unsafe(no_mangle)]
pub fn flipped() -> u32 {
    let p: Rev<u8, u16> = Default::default();
    (!p.0) as u32
}

#[unsafe(no_mangle)]
pub fn lexical() -> u32 {
    type Local<T> = [T; N];
    const N: usize = 3;
    {
        const N: usize = 1;
        (size_of::<Local<u16>>() as u32) ^ N as u32
    }
}
mod aliases {
    type Width = u16;
    pub type Array<const N: usize> = [Width; N];
    pub type With<Width> = (Width, self::Width);
}

#[unsafe(no_mangle)]
pub fn qualified() -> u32 {
    use crate::aliases::Array as Imported;
    type Width = u8;
    let p: aliases::With<Width> = Default::default();
    (!p.0 as u32) ^ ((!p.1 as u32) << 8) ^ (size_of::<Imported<3>>() as u32)
}
#[repr(C)]
struct Tag<T>(T);
impl Tag<u32> {
    fn pick() -> u32 {
        3
    }
}
impl Tag<usize> {
    fn pick() -> u32 {
        7
    }
}
type Owner<T> = Tag<T>;
type Again<T> = Owner<T>;

#[unsafe(no_mangle)]
pub fn nominal() -> u32 {
    Again::<u32>::pick() ^ Again::<usize>::pick()
}

#[unsafe(no_mangle)]
pub fn local_record() -> u32 {
    type Tmp<T> = Cell<T>;
    let x: Tmp<u16> = Default::default();
    x.x as u32
}

#[unsafe(no_mangle)]
pub fn contextual(x: u32) -> u32 {
    let a: Wrapped<u32> = Wrapped { x };
    a.x
}

#[repr(C)]
#[derive(Default)]
struct Plain(u32);

impl Id<Plain> {
    fn default() -> Self {
        Plain(13)
    }
}

#[unsafe(no_mangle)]
pub fn identity_owner() -> u32 {
    Plain::default().0 ^ <Id<Plain> as Default>::default().0
}

impl Id<Cell<u8>> {
    fn default() -> Self {
        Self { x: 11 }
    }
}

#[unsafe(no_mangle)]
pub fn nested_owner() -> u32 {
    Id::<Cell<u8>>::default().x as u32 ^ <Cell<u8> as Default>::default().x as u32
}
