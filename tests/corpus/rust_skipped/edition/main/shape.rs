use ::shape::SIDES as OTHER;

pub const SIDES: u32 = 3;
pub const LOCAL: u32 = 9;

pub fn scaled(x: u32) -> u32 {
    x.wrapping_mul(OTHER).wrapping_add(SIDES)
}
