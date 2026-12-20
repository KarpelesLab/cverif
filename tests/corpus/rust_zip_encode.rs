#![no_std]

macro_rules! encode {
    ($name:ident, $ty:ty, $size:literal) => {
        #[unsafe(no_mangle)]
        pub fn $name(src: &[$ty], dst: &mut [u8]) {
            if src.len() * $size != dst.len() {
                return;
            }
            for (n, chunk) in src.iter().zip(dst.chunks_exact_mut($size)) {
                chunk.copy_from_slice(&n.to_be_bytes());
            }
        }
    };
}
encode!(encode16, u16, 2);
encode!(encode32, u32, 4);
encode!(encode64, u64, 8);
encode!(encode128, u128, 16);
