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

const fn scale(x: f32, n: i32) -> f32 {
    x * (n as f32) - 0.5
}

const SCALED: f32 = scale(-1.5, -4);
const PRECISION: f32 = (16777217u32 as f32 + 1.0) - 16777216.0;

#[unsafe(no_mangle)]
pub extern "C" fn constant_float(x: u32) -> u32 {
    x ^ (SCALED + PRECISION).to_bits()
}

#[unsafe(no_mangle)]
pub extern "C" fn constant_double() -> u32 {
    const NEG: f64 = -0.0;
    const LIMIT: f64 = SCALED as f64 / 2.0;
    const COUNT: u32 = if NEG == 0.0 && NEG.is_sign_negative() {
        (LIMIT * 12.0) as u32
    } else {
        1
    };
    COUNT
}

struct Offset<const N: usize>;

impl<const N: usize> Offset<N> {
    const fn add(x: u32) -> u32 {
        x + N as u32
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn unit_owners() -> u32 {
    const VALUE: u32 = Offset::<3>::add(1) + Offset::<5>::add(7);
    VALUE
}

const fn local_value() -> u32 {
    13
}

#[unsafe(no_mangle)]
pub extern "C" fn block_items() -> u32 {
    const N: u32 = local_value();
    const fn local_value() -> u32 {
        step(4)
    }
    const fn step(n: Word) -> Word {
        if n == 0 { BASE } else { step(n - 1) + 1 }
    }
    type Word = u32;
    const BASE: Word = 3;
    let inner = {
        const fn local_value() -> u32 {
            20
        }
        const { local_value() }
    };
    N + inner + const { crate::local_value() }
}

const fn nested_calls(n: u32) -> u32 {
    const fn twice(v: u32) -> u32 {
        const fn add(a: u32, b: u32) -> u32 {
            a + b
        }
        add(v, v)
    }
    twice(n) + 1
}

#[unsafe(no_mangle)]
pub extern "C" fn nested_items() -> u32 {
    const { nested_calls(11) }
}

const fn identity<T: Copy>(x: T) -> T {
    x
}

const fn offset<const N: u32>(n: u32) -> u32 {
    if n == 0 { N } else { offset::<N>(n - 1) + 1 }
}

const fn bytes<T, const N: usize>() -> usize {
    core::mem::size_of::<T>() * N
}

#[unsafe(no_mangle)]
pub extern "C" fn generic_values() -> u32 {
    const V: u32 = offset::<{ gcd(18, 27) }>(identity(5u32));
    const S: i8 = identity(-2);
    V + S.unsigned_abs() as u32 + const { offset::<3>(1) }
}

#[unsafe(no_mangle)]
pub extern "C" fn generic_sizes() -> usize {
    let data = [0u8; bytes::<u16, 3>()];
    data.len() + const { bytes::<u32, 7>() }
}

#[unsafe(no_mangle)]
pub extern "C" fn generic_runtime(x: u32) -> u32 {
    let increment = const { identity::<u32>(91) };
    identity(x).wrapping_add(increment)
}

#[unsafe(no_mangle)]
pub extern "C" fn generic_float() -> u32 {
    const S: f32 = identity(-3.5);
    S.to_bits()
}

#[unsafe(no_mangle)]
pub extern "C" fn local_generic() -> u32 {
    const EARLY: u32 = offset::<3>(4);
    const fn offset<const N: u32>(x: Word) -> Word {
        if x == 0 { BASE + N } else { offset::<N>(x - 1) + 1 }
    }
    type Word = u32;
    const BASE: u32 = 7;
    let nested = {
        const BASE: u32 = 11;
        const { offset::<2>(BASE) }
    };
    EARLY + nested + const { crate::offset::<1>(2) }
}

impl<const N: usize> Buffer<N> {
    const fn layout<T, const M: usize>() -> usize {
        Self::entries::<M>() * core::mem::size_of::<T>()
    }

    const fn entries<const M: usize>() -> usize {
        N + M + Self::EXTRA
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn generic_inherent() -> usize {
    const A: usize = Buffer::<4>::layout::<u16, 2>();
    const B: usize = Small::layout::<u8, 1>();
    A + B + const { <Small>::layout::<u32, 5>() }
}
