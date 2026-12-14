#![no_std]

#[repr(C)]
struct Guard { p:*mut u32, value:u32 }
impl Drop for Guard {
    #[inline(always)]
    fn drop(&mut self) {
        unsafe { *self.p = (*self.p).rotate_left(1) ^ self.value; }
    }
}

#[unsafe(no_mangle)]
pub fn on_exit(x:&mut u32,v:u32) {
    let _g = Guard {p:x as *mut u32,value:v};
}

#[unsafe(no_mangle)]
pub fn before_drop(x:&mut u32) -> u32 {
    let _g = Guard {p:x as *mut u32,value:7};
    *x
}

#[unsafe(no_mangle)]
pub fn reverse_order(x:&mut u32,v:u32)->u32 {
    let p = x as *mut u32;
    {
        let _first = Guard {p,value:v};
        let _second = Guard {p,value:2};
    }
    *x
}

#[unsafe(no_mangle)]
pub fn early(x:&mut u32,v:u32)->u32 {
    let p = x as *mut u32;
    let _outer = Guard {p,value:v};
    if v > 10 {
        let _inner = Guard {p,value:9};
        return *x;
    }
    *x ^ v
}

#[unsafe(no_mangle)]
pub fn iterations(x:&mut u32) {
    let p = x as *mut u32;
    for i in 0..4u32 {
        let _g = Guard {p,value:i};
        if i == 0 { continue; }
        if i == 2 { break; }
        *x ^= 42;
    }
}

#[unsafe(no_mangle)]
pub fn changed_field(x:&mut u32, v:u32) {
    let mut g = Guard {p:x as *mut u32, value:v};
    g.value ^= 9;
}

#[repr(C)]
struct Write<T:Copy> { p:*mut T, value:T }

impl<T:Copy> Drop for Write<T> {
    #[inline(always)]
    fn drop(&mut self) {
        unsafe { *self.p = self.value; }
    }
}

#[unsafe(no_mangle)]
pub fn set_word(p:*mut u32,v:u32) {
    let _guard: Write<u32> = Write {p,value:v};
}

#[unsafe(no_mangle)]
pub fn set_byte(p:*mut u8,v:u8) {
    let _guard = Write::<u8> {p,value:v};
}

#[repr(C)]
struct Set<const N:usize> { p:*mut usize }

impl<const N:usize> Drop for Set<N> {
    #[inline(always)]
    fn drop(&mut self) {
        unsafe { *self.p = N; }
    }
}

#[unsafe(no_mangle)]
pub fn set_constant(p:*mut usize) {
    let _guard: Set<17> = Set {p};
}
