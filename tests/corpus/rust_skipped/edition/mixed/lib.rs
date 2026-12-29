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
