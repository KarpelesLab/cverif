#![no_std]

use core::cmp::Ordering;

#[repr(i8)]
pub enum Mode { Low = -5, Off = 0, High = 9 }

#[repr(u16)]
pub enum Sparse { Start = 7, Stop = 65521 }

#[repr(u8)]
pub enum Switch { Off, On }

#[repr(i64)]
pub enum Wide { Low = -4294967297, High = 4294967298 }

#[repr(C)]
pub struct Cell { mode: Mode, n: u32 }

#[repr(C)]
pub struct Small { mode: Mode, order: Ordering, n: u8 }

#[repr(C)]
pub struct Large { n: u32, mode: Mode, code: Sparse }

#[repr(C)]
pub struct Single(Sparse);

#[repr(C)]
pub struct Word(Switch, u32);

#[unsafe(no_mangle)]
pub fn read_cell(cell: Cell) -> u32 {
    match cell.mode {
        Mode::Low => cell.n ^ 3,
        Mode::Off => cell.n,
        Mode::High => cell.n ^ 5,
    }
}

#[unsafe(no_mangle)]
pub fn make_cell(n: u32, low: bool) -> Cell {
    Cell { mode: if low { Mode::Low } else { Mode::High }, n: n ^ 7 }
}

#[unsafe(no_mangle)]
pub fn edit_cell(mut cell: Cell) -> Cell {
    cell.n ^= 11;
    cell.mode = Mode::High;
    cell
}

#[unsafe(no_mangle)]
pub fn shuffle(pair: (Mode, u16)) -> (u16, Mode) {
    (pair.1 ^ 13, pair.0)
}

#[unsafe(no_mangle)]
pub fn ranks(pair: (Ordering, Sparse)) -> (Sparse, Ordering) {
    (pair.1, pair.0.reverse())
}

#[unsafe(no_mangle)]
pub fn stack(a: u32, b: u32, c: u32, p: (u32, Switch)) -> u32 {
    a ^ b ^ c ^ p.0 ^ (p.1 as u32)
}

#[unsafe(no_mangle)]
pub fn switch_word(w: Word) -> Word {
    Word(if w.1 == 0 { Switch::On } else { w.0 }, w.1 ^ 17)
}

#[unsafe(no_mangle)]
pub fn small(mut s: Small) -> Small {
    s.n ^= 19;
    s.order = Ordering::Less;
    s
}

#[unsafe(no_mangle)]
pub fn large(mut s: Large) -> Large {
    s.n ^= 23;
    s.code = Sparse::Stop;
    s
}

#[unsafe(no_mangle)]
pub fn single(s: Single) -> u32 {
    match s.0 { Sparse::Start => 29, Sparse::Stop => 31 }
}

#[unsafe(no_mangle)]
pub fn triple(s: (Mode, Mode, Ordering)) -> (Mode, Mode, Ordering) {
    (s.1, s.0, s.2.reverse())
}

#[unsafe(no_mangle)]
pub fn last(s: (u16, i16, Sparse)) -> (u16, i16, Sparse) {
    (s.0 ^ 37, s.1, s.2)
}

#[unsafe(no_mangle)]
pub fn wide_pair(p: (Mode, u64)) -> (u64, Mode) {
    (p.1 ^ 41, p.0)
}

#[unsafe(no_mangle)]
pub fn wide_tag(p: (Wide, u8)) -> (u8, Wide) {
    (p.1 ^ 43, p.0)
}

#[unsafe(no_mangle)]
pub fn float_pair(p: (Mode, f32)) -> (f32, Mode) {
    (p.1, p.0)
}
