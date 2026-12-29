//! A temporary of the last expression of a block is dropped at the end of
//! that expression from Rust 2024 on, before the variables of the block.
//! Before, it is dropped after them. Here the temporary is the value a
//! `match` takes apart, and each drop leaves its trace in `*x`.
#![no_std]

#[repr(C)]
pub struct Guard {
    p: *mut u32,
    value: u32,
}

impl Drop for Guard {
    #[inline(always)]
    fn drop(&mut self) {
        unsafe { *self.p = (*self.p).wrapping_mul(3).wrapping_add(self.value) }
    }
}

/// The arm leaves the guard in the temporary, and `_local` is dropped at
/// the same end: the order is the edition's.
#[unsafe(no_mangle)]
pub fn kept(x: &mut u32, c: u32) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 2 });
    let _local = Guard { p, value: 1 };
    match slot.take() {
        Some(_) => c,
        None => 5,
    }
}

/// The same where the arm returns, and where the match ends a block that
/// ends the block of the function.
#[unsafe(no_mangle)]
pub fn returned(x: &mut u32, c: u32) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 2 });
    let _local = Guard { p, value: 1 };
    match slot.take() {
        None => 5,
        _ => return c,
    }
}

#[unsafe(no_mangle)]
pub fn nested(x: &mut u32) {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 2 });
    let _local = Guard { p, value: 1 };
    {
        match slot.take() {
            Some(_) => (),
            None => (),
        }
    }
}

/// The arm binds the guard: nothing is left in the temporary.
#[unsafe(no_mangle)]
pub fn bound(x: &mut u32, c: u32) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 2 });
    let _local = Guard { p, value: 1 };
    match slot.take() {
        Some(guard) => c ^ guard.value,
        None => 5,
    }
}

/// A statement: its temporaries are dropped at its end in every edition.
#[unsafe(no_mangle)]
pub fn statement(x: &mut u32, c: u32) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 2 });
    let _local = Guard { p, value: 1 };
    match slot.take() {
        Some(_) => *x = c,
        None => *x = 5,
    };
    7
}

/// The body of an `if` is a scope for temporaries in every edition, and
/// nothing is declared in this one.
#[unsafe(no_mangle)]
pub fn scoped(x: &mut u32, c: u32) -> u32 {
    let p = x as *mut u32;
    let mut slot = Some(Guard { p, value: 2 });
    let _outer = Guard { p, value: 1 };
    if c > 3 {
        match slot.take() {
            Some(_) => c,
            None => 5,
        }
    } else {
        9
    }
}
