//! A crate that expands a macro of a dependency of another edition.
#![no_std]

#[inline(always)]
fn width<T>(_item: T) -> usize {
    core::mem::size_of::<T>()
}

#[unsafe(no_mangle)]
pub fn widths(a: [u8; 3]) -> usize {
    words::widths!(a, width)
}

/// Written here, by the edition of this crate.
#[unsafe(no_mangle)]
pub fn own(a: [u8; 3]) -> usize {
    let mut total = 0;
    for item in a.into_iter() {
        total += width(item);
    }
    total
}

/// The tokens of the macro are split by the edition of its crate, and
/// those written here by the edition of this one.
#[unsafe(no_mangle)]
pub fn pieces(x: u32) -> u32 {
    x.wrapping_add(words::pieces!())
}

#[unsafe(no_mangle)]
pub fn counted(x: u32) -> u32 {
    x.wrapping_add(words::count!(c"x"))
}

pub mod unit {
    pub const SIZE: u32 = 2;
}

pub mod inner {
    pub mod unit {
        pub const SIZE: u32 = 3;
    }

    // This use is written here, even if an expression comes from a
    // macro of a crate that gives use trees a different starting point.
    use unit::SIZE;

    #[unsafe(no_mangle)]
    pub extern "C" fn own_import(x: u32) -> u32 {
        x.wrapping_add(SIZE).wrapping_add(words::count!(x))
    }
}

#[unsafe(no_mangle)]
pub fn chosen(x: u32) -> u32 {
    x.wrapping_add(words::expression!(_))
}
