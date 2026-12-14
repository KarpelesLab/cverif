#![no_std]

#[repr(C)]
pub struct Triple(pub u32, pub u32, pub u32);

#[repr(C)]
pub struct Packet {
    pub triple: Triple,
    pub bytes: [u8; 4],
    pub tag: u32,
}

#[unsafe(no_mangle)]
pub fn borrowed_packet(p: &Packet) -> u32 {
    let Packet { triple: Triple(a, .., z), bytes: [_, b, ..], .. } = p;
    *a ^ *z ^ (*b as u32)
}

#[unsafe(no_mangle)]
pub fn copied_triple(t: &Triple) -> u32 {
    let &Triple(x, y, ..) = t;
    x.rotate_left(3) ^ y
}

#[unsafe(no_mangle)]
pub fn update_packet(p: &mut Packet, x: u8) {
    let Packet { bytes: [ref mut first, .., ref mut last], .. } = *p;
    *first += x;
    *last ^= x;
}

#[unsafe(no_mangle)]
pub fn borrowed_array(a: &mut [u32; 4], k: u32) {
    let [head, .., tail] = a;
    *head = *tail ^ k;
}

#[unsafe(no_mangle)]
pub fn nested_values(x: u32, y: u32, z: u32) -> u32 {
    let ((first, mut second), [a, .., b]) = ((x, y), [z, x, y]);
    second ^= b.rotate_left(5);
    first ^ second ^ a
}

#[unsafe(no_mangle)]
pub fn local_array(x: u32, y: u32) -> u32 {
    let mut values = [x, y, 11];
    let [ref mut a, _, b] = values;
    *a += b;
    values[0] ^ values[1]
}

#[unsafe(no_mangle)]
pub fn tuple_rest(x: u32, y: u32, z: u32) -> u32 {
    let (a, .., b) = (x, y, z);
    a ^ b.rotate_left(7)
}

#[unsafe(no_mangle)]
pub fn rename_member(x: u32, y: u32) -> u32 {
    let Packet { tag: mut a, triple: Triple(_, b, _), .. } =
        Packet { triple: Triple(x, y, 0), bytes: [0; 4], tag: x };
    a += b.rotate_left(11);
    a
}

#[unsafe(no_mangle)]
pub fn typed_array(x: u32) -> u32 {
    let [low, high]: [u8; 2] = [17, 255];
    x + (low as u32) + (high as u32)
}

#[unsafe(no_mangle)]
pub fn rhs_order(mut x: u32) -> u32 {
    let (x, _, y) = (x, { x += 19; x }, x);
    x ^ y
}

#[unsafe(no_mangle)]
pub fn explicit_borrow(x: &mut u32) {
    let ref mut alias = *x;
    *alias ^= 23;
}
