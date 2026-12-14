#![no_std]
use core::ptr::{read_volatile, write_volatile as set_word};

#[unsafe(no_mangle)]
pub unsafe fn via_alias(p: *mut u32) {
    unsafe {
        let x = read_volatile(p);
        set_word(p, x ^ 0x12);
    }
}

#[unsafe(no_mangle)]
pub unsafe fn addressed(p: *mut u16, value: u32) {
    unsafe { core::ptr::write_volatile(p, value as u16) }
}

#[unsafe(no_mangle)]
pub unsafe fn via_slice(p: *const u32, n: usize, i: usize) -> u32 {
    let a = unsafe { core::slice::from_raw_parts(p, n) };
    if i < n { a[i] } else { 19 }
}

#[unsafe(no_mangle)]
pub unsafe fn via_mut_slice(p: *mut u32, n: usize, v: u32) {
    let a = unsafe { core::slice::from_raw_parts_mut(p, n) };
    if n > 0 { a[0] = v; }
}

pub mod inner {
    use core::ptr as memory;

    #[unsafe(no_mangle)]
    pub unsafe fn inner_copy(p: *const u8, q: *mut u8) {
        unsafe {
            let word = memory::read_unaligned(p.cast::<u32>());
            memory::write_unaligned(q.cast::<u32>(), word);
        }
    }
}

#[repr(C)]
pub struct Pair {
    byte: u8,
    word: u32,
}

#[unsafe(no_mangle)]
pub fn object_layout() -> usize {
    core::mem::size_of::<Pair>() ^ core::mem::align_of::<Pair>()
}

#[unsafe(no_mangle)]
pub fn bytes_in_slice(a: &[u16]) -> usize {
    core::mem::size_of_val(a)
}

#[unsafe(no_mangle)]
pub fn element_alignment(a: &[u32]) -> usize {
    core::mem::align_of_val(a)
}

#[unsafe(no_mangle)]
pub fn explicit_array_layout() -> usize {
    core::mem::size_of::<[u16; 7]>()
}

#[unsafe(no_mangle)]
pub unsafe fn explicit_read(p: *const u32) -> u32 {
    unsafe { read_volatile::<u32>(p) ^ 0xfe }
}

#[unsafe(no_mangle)]
pub fn same_address(x: *const u32, y: *const u32) -> u32 {
    core::ptr::eq(x, y) as u32
}

#[unsafe(no_mangle)]
pub fn is_null(x: *const u32) -> u32 {
    core::ptr::addr_eq(x, core::ptr::null::<u32>()) as u32
}

#[unsafe(no_mangle)]
pub fn from_ref(x: &u32) -> u32 {
    let p = core::ptr::from_ref(x);
    unsafe { p.read() }
}

#[unsafe(no_mangle)]
pub fn imported_slice(a: &[u32], i: usize) -> u32 {
    if i < a.len() { a[i] } else { 7 }
}

#[unsafe(no_mangle)]
pub fn imported_array(a: &[u32; 3]) -> u32 {
    let mut x = 1u32;
    for item in a.iter().copied() {
        x ^= item;
    }
    x
}

#[unsafe(no_mangle)]
pub unsafe fn imported_writer(p: *mut u32, value: u32) {
    unsafe { p.write_volatile(value) }
}

#[repr(C)]
struct Header(u16, Pair);

#[repr(transparent)]
struct Wrapped(Header);

type Packet = Wrapped;
use core::mem::offset_of as field;

const WORD_OFFSET: usize = field!(Packet, 0.1.word,);

#[unsafe(no_mangle)]
pub fn offset_constant() -> usize {
    WORD_OFFSET
}

#[unsafe(no_mangle)]
pub fn offset_nested() -> usize {
    core::mem::offset_of!(Header, 1.byte)
}

#[unsafe(no_mangle)]
pub fn offset_borrow(a: &[u8; 12]) -> u8 {
    const INDEX: usize = field!(Pair, word);
    a[INDEX]
}

#[unsafe(no_mangle)]
pub fn layout_prelude() -> usize {
    size_of::<Pair>() + align_of::<Pair>() + size_of::<()>() + align_of::<()>()
}

#[unsafe(no_mangle)]
pub fn explicit_slice(a: &[u32]) -> usize {
    size_of_val::<[u32]>(a) ^ align_of_val::<_>(a)
}

#[unsafe(no_mangle)]
pub fn explicit_string(a: &str) -> usize {
    core::mem::size_of_val::<str>(a)
}

#[unsafe(no_mangle)]
pub fn fixed_view(a: &[u16; 5]) -> usize {
    core::mem::size_of_val::<[u16]>(a)
}

#[unsafe(no_mangle)]
pub fn layout_once(mut n: u32) -> u32 {
    let alignment = align_of_val::<u32>({
        n = n.wrapping_add(1);
        &n
    });
    n ^ alignment as u32
}
