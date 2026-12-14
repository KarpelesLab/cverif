#![no_std]

#[unsafe(no_mangle)]
pub extern "C" fn increment(word: &mut u32, delta: u32) {
    *word = (*word).wrapping_add(delta);
}

#[unsafe(no_mangle)]
pub extern "C" fn local(mut x: u32) -> u32 {
    let r = &mut x;
    *r ^= 0x12;
    x
}

#[unsafe(no_mangle)]
pub fn weighted(a: &[u16; 4]) -> u32 {
    (a[0] as u32).wrapping_add((a[3] as u32).wrapping_mul(7))
}

#[unsafe(no_mangle)]
pub fn select(a: &[u32; 8], i: usize) -> u32 {
    a[i & 7]
}

#[unsafe(no_mangle)]
pub fn guarded(a: &[u32; 4], i: usize) -> u32 {
    if i < a.len() { a[i] } else { 0 }
}

#[unsafe(no_mangle)]
pub fn set(a: &mut [u32; 2], x: u32) {
    a[1] = x;
}

#[unsafe(no_mangle)]
pub fn update(a: &mut [u32; 3], x: u32) -> u32 {
    let r = &mut a[2];
    *r ^= x;
    a[2]
}

#[unsafe(no_mangle)]
pub fn nbytes(a: &[u8]) -> usize {
    a.len()
}

#[unsafe(no_mangle)]
pub fn first(a: &[u32]) -> u32 {
    if a.is_empty() { 0 } else { a[0] }
}

#[unsafe(no_mangle)]
pub fn lookup(a: &[u32], i: usize) -> u32 {
    if i >= a.len() { return 3; }
    a[i]
}

#[unsafe(no_mangle)]
pub fn change(a: &mut [u16], i: usize) {
    if i < a.len() {
        a[i] ^= 0xab;
    }
}

#[unsafe(no_mangle)]
pub fn paired(a: &[u32], b: &[u32]) -> u32 {
    if a.len() > 1 && b.len() > 1 { a[1] ^ b[1] } else { 0 }
}

#[unsafe(no_mangle)]
pub fn pass(a: &[u32; 3]) -> u32 {
    first(a)
}

#[unsafe(no_mangle)]
pub fn scratch(x:u32, y:u32) -> u32 {
    let mut a = [x, y, 7, 9];
    let b = a;
    a[1] = 5;
    a[1].wrapping_add(b[1]) ^ b[0]
}

#[unsafe(no_mangle)]
pub fn fill(x:u32) -> u32 {
    let mut a: [u32; 4] = [x.rotate_left(3);4];
    a[2] = 0;
    a[1] ^ a[2]
}

#[unsafe(no_mangle)]
pub fn inline_array(x:u32, y:u32) -> u32 {
    [x, y][(x & 1) as usize]
}

#[unsafe(no_mangle)]
pub fn literals(x:u32) -> u32 {
    let mut a:[u16;3] = [1,2,3];
    a[1] = x as u16;
    (a[1] as u32) + (a[2] as u32)
}

#[unsafe(no_mangle)]
pub fn packed(x:[u8;4]) -> u32 {
    (x[1] as u32) ^ (x[2] as u32)
}

#[unsafe(no_mangle)]
#[allow(improper_ctypes_definitions)]
pub extern "C" fn pair_words(x:[u32;2]) -> u32 {
    x[0].wrapping_add(x[1])
}

#[unsafe(no_mangle)]
#[allow(improper_ctypes_definitions)]
pub extern "C" fn two_words(x:u32) -> [u32;2] {
    [x, !x]
}

fn bump(p: &mut u32) -> u32 {
    *p = (*p).wrapping_add(1);
    *p
}

#[unsafe(no_mangle)]
pub fn evaluate_once(mut x: u32) -> u32 {
    let a = [bump(&mut x);3];
    a[0].wrapping_add(a[2]).wrapping_add(x)
}

#[unsafe(no_mangle)]
pub fn evaluate_empty(mut x: u32) -> u32 {
    let a = [bump(&mut x);0];
    x.wrapping_add(a.len() as u32)
}

#[unsafe(no_mangle)]
pub fn literal_slice(x:u32) -> u32 {
    let data: &[u32] = &[x, 2, 3];
    data[0]
}

#[unsafe(no_mangle)]
pub fn xor_four(a: &[u32;4]) -> u32 {
    let mut x = 7u32;
    for word in a.iter() {
        x ^= *word;
    }
    x
}

#[unsafe(no_mangle)]
pub fn update_items(a: &mut [u32;4]) {
    for x in a {
        *x ^= 5;
    }
}

#[unsafe(no_mangle)]
pub fn copied(a: &[u32;3]) -> u32 {
    let mut x = 9u32;
    for word in a.iter().copied() {
        x = x.wrapping_add(word);
    }
    x
}

#[unsafe(no_mangle)]
pub fn by_value(x: u32, y:u32) -> u32 {
    let mut a = [x,y,8];
    let mut total = 0u32;
    for word in a {
        a[1] = 0;
        total ^= word;
    }
    a[1] ^ total
}

#[unsafe(no_mangle)]
pub fn mutable_array(mut x: u32, y:u32) -> u32 {
    let mut a = [x,y,9];
    for word in a.iter_mut() {
       *word = (*word).wrapping_add(y);
    }
    x ^= a[0] ^ a[1] ^ a[2];
    x
}

#[unsafe(no_mangle)]
pub fn mutable_index(x: u32) -> u32 {
    let mut a = x;
    for mut i in 0u32..3 {
        i ^= x;
        a = a.wrapping_add(i);
    }
    a
}

#[unsafe(no_mangle)]
pub fn xor_indices(a: &[u32;4]) -> u32 {
    let mut x = 0u32;
    for (i, &word) in a.iter().enumerate() {
        x ^= word ^ (i as u32);
    }
    x
}

#[unsafe(no_mangle)]
pub fn xor_few(a: &[u32]) -> u32 {
    if a.len() >= 5 { return 2; }
    let mut x = 1u32;
    for &word in a {
        x ^= word;
    }
    x
}

#[unsafe(no_mangle)]
pub fn change_few(a: &mut [u32], value: u32) {
    if a.len() >= 5 { return; }
    for word in a.iter_mut() {
        *word ^= value;
    }
}

#[unsafe(no_mangle)]
pub fn reference_loop(x:u32, y:u32)->u32 {
    let mut a = [x, y];
    for word in &mut a {
        *word = (*word).wrapping_add(5);
    }
    a[0] ^ a[1]
}

#[unsafe(no_mangle)]
pub fn offset(a: &[u32; 4]) -> u32 {
    let b = &a[1..3];
    b[0] ^ b[1]
}

#[unsafe(no_mangle)]
pub fn suffix(a: &[u32]) -> u32 {
    if a.len() < 2 { return 7; }
    let b = &a[1..];
    b[0] ^ (b.len() as u32)
}

#[unsafe(no_mangle)]
pub fn segment(a: &[u8], i:usize, j:usize) -> usize {
    if i <= j && j <= a.len() { a[i..j].len() } else { 0 }
}

#[unsafe(no_mangle)]
pub fn closed(a: &mut [u32], i:usize) {
    if i < a.len() {
        let p = &mut a[..=i];
        p[i] ^= 7;
    }
}

#[unsafe(no_mangle)]
pub fn entire(a: &[u32; 5]) -> u32 {
    let b = &a[..];
    b[4]
}

#[unsafe(no_mangle)]
pub fn empty_tail(a: &[u32]) -> usize {
    let b = &a[a.len()..];
    b.len()
}

#[unsafe(no_mangle)]
pub fn immediate(a: &[u32; 5]) -> u32 {
    a[1..4][1]
}

#[unsafe(no_mangle)]
pub fn chained(a: &[u32; 5]) -> u32 {
    a[1..4][1..=2][1]
}

fn start(x: &mut usize) -> usize {
    *x ^= 2;
    *x
}

#[unsafe(no_mangle)]
pub fn side_effect(a: &[u32; 5]) -> u32 {
    let mut i = 0usize;
    let b = &a[start(&mut i)..];
    b[1] ^ (i as u32)
}

#[unsafe(no_mangle)]
pub fn iterate_middle(a: &[u32; 5]) -> u32 {
    let mut x=0u32;
    for &word in &a[1..4] {
        x ^= word;
    }
    x
}

#[unsafe(no_mangle)]
pub fn halves(a: &[u32; 6]) -> u32 {
    let (left, right) = a.split_at(3);
    left[2] ^ right[0]
}

#[unsafe(no_mangle)]
pub fn divide(a: &[u32], i: usize) -> u32 {
    if i >= a.len() || i == 0 { return 0; }
    let (l, r) = a.split_at(i);
    l[i - 1] ^ r[0]
}

#[unsafe(no_mangle)]
pub fn partition(a: &mut [u16; 6], x: u32) {
    let (l, r) = a.split_at_mut(3);
    l[1] = (x as u16) ^ r[0];
    r[2] = l[1].wrapping_add(2);
}

#[unsafe(no_mangle)]
pub fn split_field(a: &[u32; 5]) -> u32 {
    a.split_at(2).1[2] ^ 1
}

#[unsafe(no_mangle)]
pub fn end_parts(a: &[u32]) -> usize {
    let (b, c) = a.split_at(a.len());
    c.len() ^ b.len()
}

fn choose(x: &mut usize) -> usize {
    *x ^= 1;
    *x
}

#[unsafe(no_mangle)]
pub fn side_split(a: &[u32; 5]) -> u32 {
    let mut i = 0usize;
    let (l, r) = a[1..4].split_at(choose(&mut i));
    r[1] ^ l[0] ^ (i as u32)
}

#[unsafe(no_mangle)]
pub fn copy_pair(dst: &mut [u32; 2], src: &[u32; 2]) {
    dst.copy_from_slice(src);
}

#[unsafe(no_mangle)]
pub fn clone_pair(dst: &mut [u16; 3], src: &[u16; 3]) {
    dst.clone_from_slice(src);
}

#[unsafe(no_mangle)]
pub fn copy_halves(a: &mut [u32; 6]) {
    let (l, r) = a.split_at_mut(3);
    r.copy_from_slice(l);
}

#[unsafe(no_mangle)]
pub fn overlap_right(a: &mut [u32; 3]) {
    a.copy_within(0..2, 1);
}

#[unsafe(no_mangle)]
pub fn overlap_left(a: &mut [u32; 3]) {
    a.copy_within(1.., 0);
}

#[unsafe(no_mangle)]
pub fn overlap_closed(a: &mut [u16; 4]) {
    a.copy_within(..=1, 1);
}

#[unsafe(no_mangle)]
pub fn exchange(a: &mut [u32], i: usize, j: usize) {
    if i < a.len() && j < a.len() {
        a.swap(i, j);
    }
}

#[unsafe(no_mangle)]
pub fn reverse_words(a: &mut [u32; 5]) {
    a.reverse();
}

#[unsafe(no_mangle)]
pub fn exchange_halves(a: &mut [u32; 6]) {
    let (l, r) = a.split_at_mut(3);
    r.swap_with_slice(l);
}

#[unsafe(no_mangle)]
pub fn fill_words(a: &mut [u32; 3], v: u32) {
    a.fill(v);
}

#[unsafe(no_mangle)]
pub fn fill_bytes(a: &mut [u8; 4], v: u32) {
    a.fill(v as u8);
}

#[unsafe(no_mangle)]
pub fn copy_prefix(a: &mut [u32], b: &[u32]) {
    if a.len() >= 2 && b.len() >= 3 {
        a[..2].copy_from_slice(&b[1..3]);
    }
}

#[unsafe(no_mangle)]
pub fn local_shift(x:u32,y:u32) -> u32 {
    let mut a=[x,y,2,3];
    a.copy_within(..2,1);
    a[1] ^ a[2]
}

#[unsafe(no_mangle)]
pub fn change_slice(a: &mut [u32], x:u32) {
    if a.len() == 3 {
        a.fill(x);
    }
}

#[unsafe(no_mangle)]
pub fn fill_short(a: &mut [u32], x: u32) {
    if a.len() <= 4 {
        a.fill(x);
    }
}

#[unsafe(no_mangle)]
pub fn get_word(a: &[u32], i: usize) -> u32 {
    a.get(i).copied().unwrap_or(7)
}

#[unsafe(no_mangle)]
pub fn get_byte(a: &[u8; 7], i: usize) -> u32 {
    match a.get(i) {
        Some(&b) => b as u32,
        None => 255,
    }
}

#[unsafe(no_mangle)]
pub fn head(a: &[u32]) -> u32 {
    if let Some(&word) = a.first() { word } else { 3 }
}

#[unsafe(no_mangle)]
pub fn tail(a: &[u32]) -> u32 {
    a.last().cloned().unwrap_or_default()
}

#[unsafe(no_mangle)]
pub fn change_one(a: &mut [u16], i: usize, x: u32) {
    if let Some(word) = a.get_mut(i) {
        *word = x as u16;
    }
}

#[unsafe(no_mangle)]
pub fn head_mut(a: &mut [u32]) {
    if let Some(word) = a.first_mut() {
        *word ^= 42;
    }
}

#[unsafe(no_mangle)]
pub fn tail_mut(a: &mut [u32]) {
    if let Some(word) = a.last_mut() {
        *word ^= 42;
    }
}

#[unsafe(no_mangle)]
pub fn safe_unwrap(a: &[u32], i: usize) -> u32 {
    if i < a.len() { *a.get(i).unwrap() } else { 17 }
}

#[unsafe(no_mangle)]
pub fn item_or_other(a: &[u32], b: &u32, i: usize) -> u32 {
    *a.get(i).unwrap_or(b)
}

#[unsafe(no_mangle)]
pub fn presence(a: &[u32], i: usize) -> u32 {
    a.get(i).is_some() as u32
}

#[unsafe(no_mangle)]
pub fn no_item(a: &[u32; 3]) -> u32 {
    a.get(usize::MAX).copied().unwrap_or(37)
}

#[unsafe(no_mangle)]
pub unsafe fn raw_read(p: *const u32, i:usize) -> u32 {
    unsafe { p.add(i).read() }
}

#[unsafe(no_mangle)]
pub unsafe fn raw_write(p: *mut u32, val:u32) {
    unsafe { p.write(val) }
}

#[unsafe(no_mangle)]
pub unsafe fn signed_offset(p: *const u16, i:isize) -> u32 {
    unsafe { p.offset(i).read() as u32 }
}

#[unsafe(no_mangle)]
pub unsafe fn backward(p: *const u32) -> u32 {
    unsafe { p.sub(2).read() }
}

#[unsafe(no_mangle)]
pub unsafe fn cast_read(p: *const u8) -> u32 {
    unsafe { p.cast::<u32>().read_unaligned() }
}

#[unsafe(no_mangle)]
pub unsafe fn cast_write(p: *mut u8, val:u32) {
    unsafe { (p as *mut u32).write_unaligned(val) }
}

#[unsafe(no_mangle)]
pub unsafe fn null_read(p: *const u32) -> u32 {
    if p.is_null() { 41 } else { unsafe { p.read() } }
}

#[unsafe(no_mangle)]
pub unsafe fn read_register(p: *const u32) -> u32 {
    unsafe { p.read_volatile() }
}

#[unsafe(no_mangle)]
pub unsafe fn write_register(p: *mut u32, v:u32) {
    unsafe { p.write_volatile(v) }
}

#[unsafe(no_mangle)]
pub unsafe fn read_twice(p: *const u32) -> u32 {
    let a = unsafe { p.read_volatile() };
    let b = unsafe { p.read_volatile() };
    a ^ b
}

#[unsafe(no_mangle)]
pub unsafe fn write_twice(p: *mut u16, v: u32) {
    unsafe {
        p.write_volatile(v as u16);
        p.write_volatile((v >> 16) as u16);
    }
}

#[unsafe(no_mangle)]
pub unsafe fn update_register(p: *mut u32) {
    unsafe {
        let v = p.read_volatile();
        p.write_volatile(v ^ 1);
    }
}

#[unsafe(no_mangle)]
pub unsafe fn fixed_read() -> u32 {
    let p = 0x4000_1000usize as *const u32;
    unsafe { p.read_volatile() }
}

#[unsafe(no_mangle)]
pub unsafe fn byte_extract(p: *const u32) -> u32 {
    unsafe { p.byte_add(3).cast::<u8>().read() as u32 }
}

#[unsafe(no_mangle)]
pub unsafe fn raw_address(p: *const u32) -> usize {
    p.addr()
}

#[unsafe(no_mangle)]
pub unsafe fn raw_copy(dst: *mut u32, src: *const u32) {
    unsafe { core::ptr::copy_nonoverlapping(src, dst, 2); }
}

#[unsafe(no_mangle)]
pub unsafe fn raw_move(p: *mut u32) {
    unsafe { core::ptr::copy(p, p.add(1), 2); }
}

#[unsafe(no_mangle)]
pub unsafe fn raw_fill(p: *mut u32, x:u32) {
    unsafe { core::ptr::write_bytes(p, x as u8, 2); }
}

#[unsafe(no_mangle)]
pub unsafe fn raw_swap(p: *mut u32, q:*mut u32) {
    unsafe { core::ptr::swap(p, q); }
}

#[unsafe(no_mangle)]
pub unsafe fn raw_replace(p: *mut u32, v:u32) -> u32 {
    unsafe { core::ptr::replace(p, v) }
}

#[unsafe(no_mangle)]
pub fn swap_references(x: &mut u16, y: &mut u16) {
    core::mem::swap(x, y);
}

#[unsafe(no_mangle)]
pub fn replace_reference(x: &mut u32, v:u32) -> u32 {
    core::mem::replace(x, v ^ 1)
}

#[unsafe(no_mangle)]
pub unsafe fn copy_to(p: *const u16, q:*mut u16) {
    unsafe { p.copy_to_nonoverlapping(q, 3); }
}

#[unsafe(no_mangle)]
pub unsafe fn copy_from(p: *mut u32) {
    unsafe { p.copy_from(p.add(1), 2); }
}

#[unsafe(no_mangle)]
pub unsafe fn set_bytes(p: *mut u16) {
    unsafe { p.write_bytes(0xa5, 2); }
}

#[unsafe(no_mangle)]
pub unsafe fn replace_pointer(p: *mut u32) -> u32 {
    unsafe { p.replace(99) }
}

#[unsafe(no_mangle)]
pub unsafe fn swap_pointer(p: *mut u32) {
    unsafe { p.swap(p.add(1)); }
}

#[unsafe(no_mangle)]
pub fn wrap_words(p: *const u32, n: usize) -> usize {
    p.wrapping_add(n).addr()
}

#[unsafe(no_mangle)]
pub fn wrap_negative(p: *mut u16, n: isize) -> usize {
    p.wrapping_offset(n).wrapping_sub(3).addr()
}

#[unsafe(no_mangle)]
pub fn wrap_bytes(p: *const u32, n: usize) -> usize {
    p.wrapping_byte_add(7).wrapping_byte_sub(n).wrapping_byte_offset(-4).addr()
}

#[unsafe(no_mangle)]
pub fn aligned(p: *const u32) -> u32 {
    p.is_aligned() as u32
}

#[unsafe(no_mangle)]
pub fn earlier(p: *const u32, q: *const u32) -> u32 {
    (p < q) as u32
}

#[unsafe(no_mangle)]
pub fn same_word(p: *const u32, q: *const u32) -> u32 {
    (p == q.wrapping_add(1)) as u32
}

#[unsafe(no_mangle)]
pub fn change_address(p: *mut u16, address: usize) -> *mut u16 {
    p.with_addr(address)
}

#[unsafe(no_mangle)]
pub unsafe fn word_distance(p: *const u32, q: *const u32) -> isize {
    unsafe { q.offset_from(p) }
}

#[unsafe(no_mangle)]
pub unsafe fn byte_distance(p: *mut u16, q: *const u8) -> isize {
    unsafe { p.byte_offset_from(q) }
}

#[unsafe(no_mangle)]
pub unsafe fn forward_distance(p: *const u32, q: *const u32) -> usize {
    unsafe { q.offset_from_unsigned(p) }
}

#[unsafe(no_mangle)]
pub unsafe fn forward_bytes(p: *mut u16, q: *mut u16) -> usize {
    unsafe { p.byte_offset_from_unsigned(q) ^ 1 }
}

#[unsafe(no_mangle)]
pub fn address_equal(p: *const u16, q: *const u8) -> u32 {
    core::ptr::addr_eq(p, q) as u32
}

#[unsafe(no_mangle)]
pub unsafe fn read_address(p: usize) -> u32 {
    unsafe { core::ptr::with_exposed_provenance::<u32>(p).read() }
}

#[unsafe(no_mangle)]
pub unsafe fn write_device(p: usize, v: u32) {
    unsafe { core::ptr::without_provenance_mut::<u32>(p).write_volatile(v) }
}

#[unsafe(no_mangle)]
pub fn numbered_backwards(a: &[u32; 4]) -> u32 {
    let mut x = 0u32;
    for (i, &word) in a.iter().enumerate().rev() {
        x = x.rotate_left(5) ^ word ^ (i as u32).rotate_left(1);
    }
    x
}

#[unsafe(no_mangle)]
pub fn backwards_numbered(a: &[u32; 4]) -> u32 {
    let mut x = 0u32;
    for (i, word) in a.iter().rev().cloned().enumerate() {
        x = x.rotate_left(5) ^ word ^ (i as u32).rotate_left(1);
    }
    x
}

#[unsafe(no_mangle)]
pub fn backward_stores(a: &mut [u32; 5]) {
    for (i, word) in a.iter_mut().rev().skip(1).enumerate().take(3).rev() {
        if i == 1 { continue; }
        *word ^= i as u32 + 7;
    }
}

#[unsafe(no_mangle)]
pub fn window(a: &[u32; 3], first: usize, count: usize) -> u32 {
    let mut x = 1u32;
    for &word in a.into_iter().skip(first).take(count) {
        x = x.rotate_left(5) ^ word;
    }
    x
}

#[unsafe(no_mangle)]
pub fn reversed_slice(a: &[u32]) -> u32 {
    if a.len() > 4 { return 7; }
    let mut x = 3u32;
    for (i, &word) in a.iter().rev().enumerate().skip(1).take(2) {
        x = x.rotate_left(5) ^ word ^ (i as u32);
    }
    x
}

#[unsafe(no_mangle)]
pub fn large_counts(a: &[u32; 3]) -> u32 {
    let mut x = 0u32;
    for word in a.iter().copied().skip(1).take(usize::MAX) {
        x = x.rotate_left(5) ^ word;
    }
    for &word in a.iter().rev().skip(usize::MAX) {
        x ^= word;
    }
    x
}

fn bump_count(p: &mut usize) -> usize {
    *p = (*p).wrapping_add(1);
    *p
}

#[unsafe(no_mangle)]
pub fn count_effects(a: &[u32; 4]) -> u32 {
    let mut n = 0usize;
    let mut x = 0u32;
    for &word in a.iter().skip(bump_count(&mut n)).take(bump_count(&mut n)) {
        x = x.rotate_left(5) ^ word;
    }
    for &word in a.iter().take(0).take(bump_count(&mut n)) {
        x ^= word;
    }
    x ^ (n as u32)
}

#[unsafe(no_mangle)]
pub fn string_bytes(a: &str) -> u32 {
    let mut x = 0u32;
    for byte in a.bytes().take(3).rev() {
        x = x.rotate_left(5) ^ (byte as u32);
    }
    x
}

#[unsafe(no_mangle)]
pub fn inferred_slice() -> u32 {
    let words: &[u16] = &[9, 42, 123];
    words[1] as u32
}

#[unsafe(no_mangle)]
pub fn inferred_mutable(x: u32) -> u32 {
    let words: &mut [u16; 3] = &mut [0xff; 3];
    words[1] ^= x as u16;
    words[1] as u32
}

#[unsafe(no_mangle)]
pub fn inferred_arguments() -> u32 {
    weighted(&[1, 11, 21, 31]) ^ packed([2, 12, 22, 32]) ^ first(&[77, 78]) ^ first(&[])
}

#[unsafe(no_mangle)]
pub fn inferred_copy(out: &mut [u16; 3]) {
    out.copy_from_slice(&[120, 125, 130]);
}

#[unsafe(no_mangle)]
pub fn inferred_empty(mut x: u32) -> u32 {
    let words: &[u32] = &[bump(&mut x); 0];
    x ^ (words.len() as u32)
}

#[unsafe(no_mangle)]
#[allow(improper_ctypes_definitions)]
pub extern "C" fn inferred_return() -> [u8; 4] {
    [41, 42, 43, 44]
}

#[unsafe(no_mangle)]
pub fn inferred_table(i: usize) -> u32 {
    let words: &[u16] = &[19, 72, 137];
    if i >= words.len() { return 17; }
    words[i] as u32
}

#[unsafe(no_mangle)]
pub fn zipped_backwards(a: &[u32; 4], b: &[u16; 2]) -> u32 {
    let mut x = 0u32;
    for (&left, &right) in a.iter().zip(b).rev() {
        x = x.rotate_left(5) ^ left ^ (right as u32);
    }
    x
}

#[unsafe(no_mangle)]
pub fn zipped_windows(a: &[u32; 4], b: &[u32; 4]) -> u32 {
    let mut x = 2u32;
    for (left, &right) in a.iter().rev().skip(1).zip(b.iter().rev()).rev().take(2) {
        x = x.rotate_left(5) ^ *left ^ right;
    }
    x
}

#[unsafe(no_mangle)]
pub fn zipped_update(words: &mut [u32; 7]) {
    let (a, b) = words.split_at_mut(4);
    for (dst, word) in a.iter_mut().zip(b.iter().copied()) {
        *dst ^= word.rotate_left(11);
    }
}

#[unsafe(no_mangle)]
pub fn zipped_slices(a: &[u32], b: &[u32]) -> u32 {
    let mut x = 0u32;
    for (left, right) in a.iter().copied().zip(b.iter().copied()).take(3) {
        x = x.rotate_left(5) ^ left ^ right;
    }
    x
}

#[unsafe(no_mangle)]
pub fn zipped_effects(a: &[u32; 4], b: &[u32; 4]) -> u32 {
    let mut n = 0usize;
    let mut x = 3u32;
    for (&left, &right) in a.iter().skip(bump_count(&mut n)).zip(b.iter().take(bump_count(&mut n))) {
        x = x.rotate_left(5) ^ left ^ right;
    }
    x ^ (n as u32)
}

#[unsafe(no_mangle)]
pub fn stepped_words(a: &[u32; 6]) -> u32 {
    let mut x = 4u32;
    for &word in a.iter().step_by(2).rev() {
        x = x.rotate_left(5) ^ word;
    }
    x
}

#[unsafe(no_mangle)]
pub fn stepped_numbering(a: &[u32; 8]) -> u32 {
    let mut x = 4u32;
    for (i, &word) in a.iter().rev().step_by(2).enumerate().skip(1).step_by(2) {
        x = x.rotate_left(5) ^ word ^ i as u32;
    }
    x
}

#[unsafe(no_mangle)]
pub fn stepped_stores(a: &mut [u32; 5], v: u32) {
    for (i, word) in a.iter_mut().enumerate().step_by(2) {
        *word = v ^ i as u32;
    }
}

#[unsafe(no_mangle)]
pub fn stepped_slice(a: &[u32]) -> u32 {
    let mut x = 3u32;
    for word in a.iter().copied().step_by(2).take(3) {
        x = x.rotate_left(5) ^ word;
    }
    x
}

#[unsafe(no_mangle)]
pub fn stepped_large(a: &[u32; 4]) -> u32 {
    let mut x = 1u32;
    for &word in a.iter().step_by(usize::MAX).step_by(2) {
        x ^= word;
    }
    x
}

#[unsafe(no_mangle)]
pub fn chunk_tails(a: &[u32; 5]) -> u32 {
    let mut x = 0u32;
    for chunk in a.chunks(2) {
        x = x.rotate_left(5) ^ chunk[chunk.len() - 1];
    }
    x
}

#[unsafe(no_mangle)]
pub fn reverse_chunks(a: &[u32; 5]) -> u32 {
    let mut x = 0u32;
    for (i, chunk) in a.rchunks(2).enumerate().rev() {
        x = x.rotate_left(5) ^ chunk[0] ^ i as u32;
    }
    x
}

#[unsafe(no_mangle)]
pub fn exact_groups(a: &[u32; 5]) -> u32 {
    let mut x = 3u32;
    for left in a.chunks_exact(2) {
        x = x.rotate_left(5) ^ left[1];
    }
    for right in a.rchunks_exact(2) {
        x = x.rotate_left(5) ^ right[0];
    }
    x
}

#[unsafe(no_mangle)]
pub fn chunk_updates(a: &mut [u32; 5], v: u32) {
    for chunk in a.chunks_mut(2) {
        chunk[0] ^= v;
    }
}

#[unsafe(no_mangle)]
pub fn reverse_chunk_updates(a: &mut [u32; 5]) {
    for chunk in a.rchunks_mut(3) {
        chunk[0] = chunk.len() as u32;
    }
}

#[unsafe(no_mangle)]
pub fn exact_updates(a: &mut [u32; 5]) {
    for chunk in a.chunks_exact_mut(2) {
        chunk.swap(0, 1);
    }
    for chunk in a.rchunks_exact_mut(2) {
        chunk[1] ^= chunk[0];
    }
}

#[unsafe(no_mangle)]
pub fn windows_of_three(a: &[u32; 6]) -> u32 {
    let mut x = 7u32;
    for group in a.windows(3).rev() {
        x = x.rotate_left(5) ^ group[0] ^ group[2];
    }
    x
}

#[unsafe(no_mangle)]
pub fn windows_slice(a: &[u32]) -> u32 {
    let mut x = 3u32;
    for group in a.windows(2).take(3) {
        x = x.rotate_left(5) ^ group[0] ^ group[1];
    }
    x
}

#[unsafe(no_mangle)]
pub fn wide_groups(a: &[u32; 4]) -> u32 {
    let mut x = 9u32;
    for chunk in a.chunks(usize::MAX) {
        x ^= chunk[chunk.len() - 1];
    }
    for window in a.windows(usize::MAX) {
        x ^= window[0];
    }
    x
}
