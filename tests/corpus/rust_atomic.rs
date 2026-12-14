#![no_std]
use core::sync::atomic::{AtomicI8, AtomicU16, AtomicU32 as Word, AtomicI32, Ordering as O, fence, compiler_fence};
use core::sync::atomic::Ordering::{Acquire,Release,Relaxed};

#[unsafe(no_mangle)]
pub fn acquire(x:&Word) -> u32 { x.load(Acquire) }

#[unsafe(no_mangle)]
pub fn release(x:&Word, v:u32) { x.store(v,Release) }

#[unsafe(no_mangle)]
pub fn seq_read(x:&Word) -> u32 { x.load(O::SeqCst) }

#[unsafe(no_mangle)]
pub fn seq_write(x:&Word, v:u32) { x.store(v,O::SeqCst) }

#[unsafe(no_mangle)]
pub fn half(x:&AtomicU16) -> u32 { x.load(Relaxed) as u32 }

#[unsafe(no_mangle)]
pub fn byte(x:&AtomicI8, v:i8) { x.store(v,Relaxed) }

#[unsafe(no_mangle)]
pub fn add(x:&Word, v:u32) -> u32 { x.fetch_add(v,O::AcqRel) }

#[unsafe(no_mangle)]
pub fn subtract(x:&AtomicI32, v:i32) -> i32 { x.fetch_sub(v,Relaxed) }

#[unsafe(no_mangle)]
pub fn toggle(x:&Word, v:u32) -> u32 { x.fetch_xor(v,Acquire) }

#[unsafe(no_mangle)]
pub fn exchange(x:&Word, v:u32) -> u32 { x.swap(v,O::SeqCst) }

#[unsafe(no_mangle)]
pub fn barrier(x:&Word) -> u32 { let old=x.load(Relaxed); fence(O::AcqRel); old }

#[unsafe(no_mangle)]
pub fn compiler_barrier(x:&Word) -> u32 { let old=x.load(Relaxed); compiler_fence(O::SeqCst); old ^ x.load(Relaxed) }
