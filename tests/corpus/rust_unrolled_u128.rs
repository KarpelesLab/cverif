#![no_std]

#[unsafe(no_mangle)]
pub fn write_u128_into(src: &[u128], dst: &mut [u8]) {
    assert_eq!(src.len() * 16, dst.len());
    for (n, chunk) in src.iter().zip(dst.chunks_exact_mut(16)) {
        chunk.copy_from_slice(&n.to_le_bytes());
    }
}
