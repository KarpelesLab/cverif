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

#[repr(transparent)]
struct Wrapped(Guard);

#[repr(C)]
struct Batch {
    items: [Guard; 2],
    last: Guard,
}

impl Drop for Batch {
    #[inline(always)]
    fn drop(&mut self) {
        self.items[0].value ^= 1;
    }
}

#[unsafe(no_mangle)]
pub fn array_order(x: &mut u32, v: u32) {
    let ptr = x as *mut u32;
    let _guards: [Guard; 2] = [Guard { ptr, value: v }, Guard { ptr, value: 2 }];
}

#[unsafe(no_mangle)]
pub fn array_move(x: &mut u32, v: u32) {
    let ptr = x as *mut u32;
    let first = Guard { ptr, value: 3 };
    let a = [first, Guard { ptr, value: v }];
    let _middle = Guard { ptr, value: 4 };
    let mut b = a;
    b[1].value ^= 5;
}

#[unsafe(no_mangle)]
pub fn array_replace(x: &mut u32, v: u32) -> u32 {
    let ptr = x as *mut u32;
    let mut a = [Guard { ptr, value: v }, Guard { ptr, value: 6 }];
    a = [Guard { ptr, value: *x ^ 7 }, Guard { ptr, value: a[0].value }];
    a[1] = Guard { ptr, value: *x ^ 8 };
    *x
}

#[unsafe(no_mangle)]
pub fn array_field(x: &mut u32, v: u32) -> u32 {
    let ptr = x as *mut u32;
    let mut batch = Batch {
        last: Guard { ptr, value: 9 },
        items: [Guard { ptr, value: 10 }, Guard { ptr, value: v }],
    };
    batch.items = [Guard { ptr, value: *x }, Guard { ptr, value: 11 }];
    drop(batch);
    *x
}

#[unsafe(no_mangle)]
pub fn array_consume(x: &mut u32, v: u32, leak: bool) -> u32 {
    let ptr = x as *mut u32;
    let pair = [Wrapped(Guard { ptr, value: 12 }), Wrapped(Guard { ptr, value: v })];
    if leak {
        core::mem::forget(pair);
    } else {
        drop(pair);
    }
    *x
}

#[unsafe(no_mangle)]
pub fn array_reuse(x: &mut u32, v: u32, leak: bool) -> u32 {
    let ptr = x as *mut u32;
    let mut a = [Guard { ptr, value: v }, Guard { ptr, value: 13 }];
    if leak {
        core::mem::forget(a);
    }
    a = [Guard { ptr, value: *x ^ 14 }, Guard { ptr, value: v }];
    *x
}

#[unsafe(no_mangle)]
pub fn array_temporary(x: &mut u32, v: u32) -> u32 {
    let ptr = x as *mut u32;
    let _ = [Guard { ptr, value: 15 }, Guard { ptr, value: v }];
    core::mem::drop([Guard { ptr, value: *x ^ 16 }; 1]);
    *x
}

#[unsafe(no_mangle)]
pub fn array_return(x: &mut u32, v: u32, done: bool) -> u32 {
    let ptr = x as *mut u32;
    let mut a = [Guard { ptr, value: 17 }, Guard { ptr, value: v }];
    if done {
        let _moved = a;
        return *x;
    }
    a[0].value ^= 18;
    *x ^ 19
}

#[repr(transparent)]
struct Group([Guard; 2]);

#[unsafe(no_mangle)]
pub fn array_group(x: &mut u32, v: u32, pick: bool) {
    let ptr = x as *mut u32;
    let left = [Guard { ptr, value: 20 }, Guard { ptr, value: v }];
    let right = [Guard { ptr, value: 21 }, Guard { ptr, value: *x }];
    let mut group = Group(if pick { left } else { right });
    group.0[1].value ^= 22;
}
