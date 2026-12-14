#![no_std]

pub trait Op {
    fn first(&self, a:u32) -> u32;
    fn second(&self, a:u32) -> u32;
    fn count(&self) -> u32 { 6 }
    fn set(&mut self, value:u32);
}

#[unsafe(no_mangle)]
pub fn first_slot(op:&dyn Op, x:u32) -> u32 { op.first(x) }

#[unsafe(no_mangle)]
pub fn second_slot(op:&dyn Op, x:u32) -> u32 { op.second(x) }

#[unsafe(no_mangle)]
pub fn default_slot(op:&dyn Op, x:u32) -> u32 { x ^ op.count() }

#[unsafe(no_mangle)]
pub fn store_slot(op:&mut dyn Op, x:u32) { op.set(x) }

pub mod device {
    pub trait Codec {
        fn encode(&self, a:u32, b:u32) -> u32;
    }
}

#[unsafe(no_mangle)]
pub fn reorder(op:&dyn device::Codec, a:u32, b:u32) -> u32 { op.encode(b,a) }

#[unsafe(no_mangle)]
pub fn select_slot(op:&dyn Op, x:u32) -> u32 {
    if x < 42 { op.first(x) } else { op.second(x) }
}
