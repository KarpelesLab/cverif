#![no_std]

mod states {
    #[derive(core::cmp::PartialEq, core::cmp::Eq, core::cmp::PartialOrd, core::cmp::Ord)]
    #[repr(i8)]
    pub enum Phase {
        Hot = 127,
        Cold = -18,
        Warm,
        Off = -1,
        Idle,
    }
}

use states::Phase as State;
use states::Phase::Cold as First;
type Alias = State;

#[unsafe(no_mangle)]
pub fn signed_lt(a: State, b: Alias) -> bool { a < b }

#[unsafe(no_mangle)]
pub fn signed_ge(a: Alias) -> bool { a >= Alias::Warm }

#[unsafe(no_mangle)]
pub fn signed_ne(a: State) -> bool { a != First }

#[unsafe(no_mangle)]
pub fn equal_refs(a: &Alias, b: &State) -> bool { a == b }

#[unsafe(no_mangle)]
pub fn ordered_refs(a: &State, b: &State) -> bool { a > b }

#[repr(u16)]
#[derive(PartialEq, PartialOrd)]
pub enum Code {
    Reserved = 65535,
    Start = 7,
    Stop,
    Active = 32768,
}

#[unsafe(no_mangle)]
pub fn unsigned_le(a: Code, b: Code) -> bool { a <= b }

#[unsafe(no_mangle)]
pub fn unsigned_gt(a: Code) -> bool { a > Code::Stop }

#[repr(u32)]
#[derive(PartialEq)]
pub enum Flag { Set = 0x8000_0001, Clear = 1 }

#[unsafe(no_mangle)]
pub fn equal_flag(a: Flag) -> bool { a == Flag::Set }

#[repr(u64)]
#[derive(PartialEq, PartialOrd)]
pub enum Wide { Mid = 0x8000_0000_0000_0000, High = 0xffff_ffff_ffff_ffff, Low = 1 }

#[unsafe(no_mangle)]
pub fn wide_gt(a: Wide, b: Wide) -> bool { a > b }

#[repr(i64)]
#[derive(PartialEq, PartialOrd)]
pub enum Big { Neg = -0x1234_5678_0000_0000, Zero = 0, Pos = 0x1000_0000_0000_0000 }

#[unsafe(no_mangle)]
pub fn big_le(a: Big, b: Big) -> bool { a <= b }

#[repr(C)]
#[derive(PartialEq)]
pub struct Entry { phase: State, code: Code }

#[unsafe(no_mangle)]
pub fn nested_eq(a: &Entry, b: &Entry) -> bool { a == b }

#[inline(always)]
fn advance(x: &mut u32) -> State {
    *x = *x ^ 1;
    if *x == 0 { State::Hot } else { State::Off }
}

#[unsafe(no_mangle)]
pub fn evaluate_once(x: &mut u32) -> bool { advance(x) > advance(x) }

#[unsafe(no_mangle)]
pub fn rank(a: &Alias, b: &State) -> core::cmp::Ordering { a.cmp(b) }

#[unsafe(no_mangle)]
pub fn order_code(a: Code, b: Code) -> bool { a.partial_cmp(&b).unwrap().is_ge() }

#[unsafe(no_mangle)]
pub fn order_first(a: State) -> i8 { Ord::cmp(&a, &Alias::Warm) as i8 }
