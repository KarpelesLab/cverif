//! The allocator of the `cverif` executable, [`cverif::mem::Reserve`], as the allocator of
//! a process: every block this test binary allocates goes through it, and threads that
//! allocate, resize and free blocks of every size and alignment check each one against a
//! model (`tests/support/alloc_model.rs`): aligned, zeroed where asked, holding what was
//! written to it until it is freed, and sharing no byte with another block held.
//!
//! Built for a `musl` target the blocks come from the allocator of `cverif::mem` itself
//! (issue #241; `cargo test --release --target x86_64-unknown-linux-musl --test
//! alloc_model`); elsewhere from the system's, and what is tested is that `Reserve` passes
//! every request on as it is.  The heap itself is tested on every target by the unit
//! tests of `cverif::mem`, with the same sequence.

#[path = "support/alloc_model.rs"]
mod model;

use std::alloc::Layout;

#[global_allocator]
static ALLOCATOR: cverif::mem::Reserve = cverif::mem::Reserve;

struct Global;

impl model::Allocator for Global {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        // SAFETY: the caller's contract.
        unsafe { std::alloc::alloc(l) }
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        // SAFETY: the caller's contract.
        unsafe { std::alloc::alloc_zeroed(l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        // SAFETY: the caller's contract.
        unsafe { std::alloc::realloc(p, l, n) }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // SAFETY: the caller's contract.
        unsafe { std::alloc::dealloc(p, l) }
    }

    fn trim(&self) {
        cverif::mem::release_free();
    }
}

/// The sequence of the model on the allocator of the process, with fewer threads than the
/// allocator has shards and with more; and the bytes `Reserve` counts as allocated are
/// those of the blocks: when all are freed, what was there before.
#[test]
fn the_blocks_of_the_process_are_apart_and_keep_what_they_hold() {
    let steps = if cfg!(debug_assertions) { 6_000 } else { 30_000 };
    for (threads, steps, most) in [(12, steps, 24 << 20), (80, steps / 8, 4 << 20)] {
        let before = cverif::mem::live_bytes();
        let done = model::run(&Global, threads, steps, most, 0x0241_5eed_0000_0002 + threads as u64);
        assert!(
            done.allocated > threads * steps / 4 && done.resized > threads * steps / 8,
            "{done:?}"
        );
        assert!(
            done.freed_by_another > threads * steps / 40 && done.trimmed > 0,
            "{done:?}"
        );
        // (Each thread keeps up to 256 KiB of what it allocated and freed to itself, and
        // the test harness allocates meanwhile.)
        let after = cverif::mem::live_bytes();
        assert!(
            after.abs_diff(before) <= (threads + 8) * (256 << 10),
            "{before} bytes allocated before, {after} after"
        );
    }
}
