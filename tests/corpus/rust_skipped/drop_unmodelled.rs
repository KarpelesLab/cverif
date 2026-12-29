//! A destructor of a type the front end has no model of. No function
//! that is read holds a value of such a type, so the destructor runs in
//! none of them, and the rest of the crate is read. The functions that do
//! let one go are not read: each of them names the type.
#![no_std]

use core::cell::Cell;

// Not modelled: a cell is not a type the front end reads.
pub struct Counter {
    slot: *mut u32,
    seen: Cell<u32>,
}

impl Drop for Counter {
    fn drop(&mut self) {
        unsafe { *self.slot = self.seen.get().wrapping_add(7) }
    }
}

#[repr(transparent)]
pub struct Guard(pub *mut u32);

impl Drop for Guard {
    fn drop(&mut self) {
        unsafe { *self.0 = 5 }
    }
}

// A destructor of a type that is modelled runs as before.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn held(p: *mut u32, x: u32) -> u32 {
    let _guard = Guard(p);
    x.wrapping_add(1)
}

#[unsafe(no_mangle)]
pub extern "C" fn plain(x: u32) -> u32 {
    x.wrapping_mul(3)
}

#[inline(never)]
fn make(p: *mut u32, x: u32) -> Counter {
    Counter {
        slot: p,
        seen: Cell::new(x),
    }
}

// Each of these lets a `Counter` go, and runs its destructor.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn counted(p: *mut u32, x: u32) -> u32 {
    let counter = Counter {
        slot: p,
        seen: Cell::new(x),
    };
    counter.seen.get()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn in_place(p: *mut Counter) {
    unsafe { core::ptr::drop_in_place(p) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn through(p: *mut u8, x: u32) -> u32 {
    unsafe { core::ptr::drop_in_place(p.cast::<Counter>()) };
    x
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn inferred(p: *mut u8, x: u32) -> u32 {
    let counter: *mut Counter = p.cast();
    unsafe { core::ptr::drop_in_place(counter) };
    x
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn discards(p: *mut u32, x: u32) -> u32 {
    let _ = make(p, x);
    x
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dropped(p: *mut u32, x: u32) -> u32 {
    core::mem::drop(make(p, x));
    x
}
