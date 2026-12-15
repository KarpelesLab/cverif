#![no_std]

const FACTOR: u32 = gcd(84, 36);

const fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        return a;
    }
    gcd(b, a % b)
}

const fn sum(mut n: u32) -> u32 {
    let mut result = 0;
    while n > 0 {
        n -= 1;
        if n == 6 {
            continue;
        }
        result += n;
        if result > 100 {
            break;
        }
    }
    result
}

const fn pair(a: u32, b: u32) -> u32 {
    a * 10 + b
}

#[unsafe(no_mangle)]
pub extern "C" fn recursive(x: u32) -> u32 {
    x.wrapping_add(FACTOR)
}

#[unsafe(no_mangle)]
pub extern "C" fn sequence() -> u32 {
    const N: u32 = {
        let mut x = 2u32;
        pair(
            {
                x += 1;
                x
            },
            {
                x *= 2;
                x
            },
        )
    };
    N
}

#[unsafe(no_mangle)]
pub extern "C" fn iteration() -> u32 {
    const _: () = assert!(sum(10) == 39);
    const N: u32 = sum(13) + sum(64);
    N
}

#[unsafe(no_mangle)]
pub extern "C" fn bits() -> u32 {
    const N: u32 = {
        let x = 17u8;
        x.wrapping_mul(x).rotate_left(10).count_ones() + (-7i8).unsigned_abs() as u32
    };
    N
}

const fn width(n: usize) -> usize {
    n.next_power_of_two()
}

type Words<const N: usize> = [u16; N];

#[unsafe(no_mangle)]
pub extern "C" fn lengths(x: u16) -> usize {
    let values: Words<{ width(3) + 1 }> = [x; width(3) + 1];
    let bytes: [u8; width(5)] = [3; 2 * width(3)];
    values[4] as usize + bytes.len() + values.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn inline(x: u32) -> u32 {
    const {
        assert!(width(6) == 8);
    }
    let value: u32 = const { 4 + 8 };
    let offset = const { gcd(48, 18) };
    x.wrapping_add(value).wrapping_sub(offset)
}

#[repr(C)]
pub struct Buffer<const N: usize>(pub [u8; N]);

impl<const N: usize> Buffer<N> {
    const fn width() -> usize {
        Self::adjust(N)
    }
    const fn adjust(n: usize) -> usize {
        n + Self::EXTRA
    }
    const EXTRA: usize = 1;
}

type Small = Buffer<3>;
const COUNT: usize = Small::width();

#[unsafe(no_mangle)]
pub extern "C" fn owner_width() -> usize {
    const LARGE: usize = Buffer::<8>::width();
    COUNT + LARGE
}

mod model {
    pub struct Packet;
    impl Packet {
        pub const fn words(n: usize) -> usize {
            Self::bytes(n) / 4
        }
        const fn bytes(n: usize) -> usize {
            n * 8
        }
        pub const SIZE: usize = Self::words(11);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn associated() -> usize {
    const ROOT: usize = model::Packet::words(5);
    ROOT + model::Packet::SIZE
}
