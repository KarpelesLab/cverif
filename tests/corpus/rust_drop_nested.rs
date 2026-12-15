#![no_std]
#![allow(unused_assignments, unused_variables)]

#[repr(C)]
struct Guard {
    ptr: *mut u32,
    value: u32,
}

impl Drop for Guard {
    #[inline(always)]
    fn drop(&mut self) {
        unsafe { *self.ptr = (*self.ptr).rotate_left(1) ^ self.value; }
    }
}

#[repr(C)]
struct Pair {
    first: Guard,
    second: Guard,
}

#[repr(C)]
struct Batch {
    head: Guard,
    pair: Pair,
    key: u32,
}

impl Drop for Batch {
    #[inline(always)]
    fn drop(&mut self) {
        self.pair.second.value ^= self.key;
        unsafe { *self.head.ptr ^= 41; }
    }
}

#[unsafe(no_mangle)]
pub fn field_order(x: &mut u32, v: u32) {
    let ptr = x as *mut u32;
    let _pair = Pair {
        second: Guard { ptr, value: 2 },
        first: Guard { ptr, value: v },
    };
}

#[unsafe(no_mangle)]
pub fn nested_moves(x: &mut u32, v: u32) {
    let ptr = x as *mut u32;
    let first = Guard { ptr, value: v };
    let _outside = Guard { ptr, value: 3 };
    let mut both = Pair { first, second: Guard { ptr, value: 4 } };
    both.second.value ^= 5;
    let mut last = both;
    last.first.value ^= 6;
}

#[unsafe(no_mangle)]
pub fn parent_then_children(x: &mut u32, key: u32) -> u32 {
    let ptr = x as *mut u32;
    {
        let pair = Pair { first: Guard { ptr, value: 7 }, second: Guard { ptr, value: 8 } };
        let _batch = Batch { pair, key, head: Guard { ptr, value: 9 } };
    }
    *x
}

#[unsafe(no_mangle)]
pub fn nested_early(x: &mut u32, v: u32, done: bool) -> u32 {
    let ptr = x as *mut u32;
    let mut batch = Batch {
        head: Guard { ptr, value: 10 },
        pair: Pair {
            first: Guard { ptr, value: 11 },
            second: Guard { ptr, value: 12 },
        },
        key: v,
    };
    if done {
        let mut taken = batch;
        taken.key ^= 13;
        return *x;
    }
    batch.head.value ^= 14;
    *x ^ 15
}

#[unsafe(no_mangle)]
pub fn replace_pair(x: &mut u32, v: u32) -> u32 {
    let ptr = x as *mut u32;
    let mut p = Pair { first: Guard { ptr, value: 16 }, second: Guard { ptr, value: v } };
    p = Pair {
        second: Guard { ptr, value: *x },
        first: Guard { ptr, value: p.second.value ^ 17 },
    };
    p.first.value ^= 18;
    *x
}

#[repr(transparent)]
struct Wrapper(Pair);

#[unsafe(no_mangle)]
pub fn wrapped_cleanup(x: &mut u32, v: u32) {
    let ptr = x as *mut u32;
    let _wrapper = Wrapper(Pair {
        first: Guard { ptr, value: 19 },
        second: Guard { ptr, value: v },
    });
}

#[unsafe(no_mangle)]
pub fn replace_field(x: &mut u32, v: u32) -> u32 {
    let ptr = x as *mut u32;
    let mut w = Wrapper(Pair {
        first: Guard { ptr, value: 20 },
        second: Guard { ptr, value: v },
    });
    w.0.first = Guard { ptr, value: *x ^ 21 };
    let next = Guard { ptr, value: *x ^ 22 };
    w.0.second = next;
    *x
}

#[unsafe(no_mangle)]
pub fn temporary_pair(x: &mut u32, v: u32) -> u32 {
    let ptr = x as *mut u32;
    let first = Guard { ptr, value: v };
    let _ = Pair { first, second: Guard { ptr, value: 23 } };
    Guard { ptr, value: *x ^ 24 };
    *x
}
