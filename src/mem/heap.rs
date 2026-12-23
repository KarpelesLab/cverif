//! An allocator of the process's own, for where the system's costs a memory mapping for
//! every few blocks.
//!
//! The C library of the `musl` targets gives each group of a few blocks of one size a
//! memory mapping of its own, and each block of 128 KiB or more one too, and unmaps them as
//! they empty.  A run over a large image, which holds millions of blocks freed in no
//! order, is then left with tens of thousands of mappings, and Linux gives a process only
//! so many (`vm.max_map_count`, 65530 by default): past that an allocation fails with
//! gigabytes of memory free (issue #241).  It is the small blocks that cost them: with the
//! blocks of 128 KiB and more taken out of that library's hands a run had as many mappings
//! as before, and with every block taken out, a fortieth.  And all blocks go through one
//! lock of that library, which a run on four threads spent nine tenths of its time
//! waiting for.
//!
//! A [`Heap`] takes memory from the system in chunks of 32 MiB only, one mapping each (see
//! [`pool`](super::pool)), and serves from them every block of up to [`LARGEST`] bytes:
//!
//! * A block of up to 128 KiB has one of [`CLASSES`] sizes (16 to 128 bytes by 16, then
//!   four to each doubling), and comes from a *slab*: 64 KiB, or 1 MiB for the classes above
//!   8 KiB, of blocks of one class, behind a record ([`Slab`]).  A slab is aligned to its
//!   size, so the slab of a block is found from the block's address.
//! * The slabs belong to [`SHARDS`] *shards*, each under a lock of its own; a thread
//!   allocates from the shard it was given when it first allocated, so threads seldom wait
//!   for each other.  A block is freed into its slab, whichever thread frees it.
//! * A slab with no block in use goes back to the pool (a shard keeps one of each size, so
//!   that a block freed and allocated again at that edge does not take the pool's lock).
//! * A larger block is a run of 64 KiB units of the pool.
//!
//! A block of more than [`LARGEST`] bytes, or aligned to more than 64 KiB, is the system's.
//! Which of the three a block is depends on its layout alone ([`kind`]), which is the same
//! when it is freed: no block is ever given to the wrong owner.
//!
//! Invariants, for each shard, whenever its lock is free:
//!
//! 1. `slabs[c]` is a doubly linked list of slabs of class `c` of this shard, each with
//!    `listed` set: exactly those of its slabs of that class that have a block to hand out
//!    (a freed one in `free`, or room for one more at `fresh`).
//! 2. In a slab, the blocks are at `START[c]`, `START[c] + SIZES[c]`, ... below `fresh`;
//!    each is either handed out or in the list `free` (through the address kept in its
//!    first bytes), never both and never twice; `live` counts those handed out.
//! 3. A slab with `live == 0` is in no list: it is the shard's spare of its size, or went
//!    back to the pool.  Its record is not read then, but under the lock to set it up.
//! 4. `class` and `shard` of a slab's record are written before any of its blocks is handed
//!    out and not while one is: they are read without the lock, by the thread that frees a
//!    block, to find the lock to take.  Every other field is read and written under the
//!    lock of the slab's shard, through the address of the record (never through a
//!    reference to the whole record, which would claim `shard` too).

#[cfg(test)]
#[path = "../../tests/support/alloc_model.rs"]
mod model;

use super::pool::{Pool, UNIT};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};

/// The sizes blocks of up to [`MEDIUM`] bytes have.
pub(super) const CLASSES: usize = 48;
/// The largest block of a slab of 64 KiB, and of any slab.
const SMALL: usize = 8 << 10;
const MEDIUM: usize = 128 << 10;
/// The largest block a [`Heap`] serves itself.
pub(super) const LARGEST: usize = 8 << 20;
/// The units of the pool a slab of each of the two sizes takes.
const SLAB_UNITS: [usize; 2] = [1, 16];
/// The bytes at the start of a slab kept for its record.
const HEAD: usize = 64;
/// The largest alignment the blocks of a slab can have.
const PAGE: usize = 4096;
pub(super) const SHARDS: usize = 64;
/// The bytes of a piece of the heap set aside (see [`Heap::set_aside`]): those of a large
/// slab, and placed as one, so that a piece given back has room for a slab of either size.
pub(super) const PIECE: usize = SLAB_UNITS[1] * UNIT;

/// The bytes of a block of each class.
const SIZES: [usize; CLASSES] = {
    let mut sizes = [0; CLASSES];
    let mut c = 0;
    while c < CLASSES {
        sizes[c] = if c < 8 {
            16 * (c + 1)
        } else {
            (5 + (c - 8) % 4) << (5 + (c - 8) / 4)
        };
        c += 1;
    }
    sizes
};

/// Where the first block of a slab of each class is: past the record, and at a multiple of
/// the alignment its blocks have (the largest power of two, [`PAGE`] at most, that divides
/// their size: the slab itself is aligned to more).
const START: [u32; CLASSES] = {
    let mut start = [0; CLASSES];
    let mut c = 0;
    while c < CLASSES {
        let aligned = 1usize << SIZES[c].trailing_zeros();
        let aligned = if aligned > PAGE { PAGE } else { aligned };
        start[c] = if aligned > HEAD { aligned } else { HEAD } as u32;
        c += 1;
    }
    start
};

const _: () = assert!(
    size_of::<Slab>() <= HEAD
        && SHARDS <= 256
        && CLASSES <= 256
        && SIZES[CLASSES - 1] == MEDIUM
        && SIZES[class(SMALL)] == SMALL
        && SLAB_UNITS[1] * UNIT <= u32::MAX as usize
);

/// The smallest class whose blocks have `size` bytes or more (`size <= MEDIUM`).
const fn class(size: usize) -> usize {
    if size <= 128 {
        (if size == 0 { 0 } else { size - 1 }) / 16
    } else {
        let top = (size - 1).ilog2() as usize;
        8 + (top - 7) * 4 + ((size - 1) >> (top - 2)) - 4
    }
}

/// Which size of slab the blocks of class `c` come from (an index of [`SLAB_UNITS`]).
const fn slab_kind(c: usize) -> usize {
    (SIZES[c] > SMALL) as usize
}

const fn slab_bytes(c: usize) -> usize {
    SLAB_UNITS[slab_kind(c)] * UNIT
}

/// Where a block of a layout comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A slab of this class.
    Slab(usize),
    /// A run of this many units of the pool.
    Run(usize),
    System,
}

fn kind(l: Layout) -> Kind {
    let (size, align) = (l.size(), l.align());
    if size <= MEDIUM && align <= PAGE {
        let mut c = class(size);
        // (An alignment above 16: the next class whose size is a multiple of it, which is
        // then the alignment of its blocks, see `START`.  A power of two is one, and the
        // last class is one of at least `PAGE`.)
        while align > 16 && !SIZES[c].is_multiple_of(align) {
            c += 1;
        }
        Kind::Slab(c)
    } else if size <= LARGEST && align <= UNIT {
        // (No block has no bytes, by the contract of an allocator; a run has a unit anyway.)
        Kind::Run(size.div_ceil(UNIT).max(1))
    } else {
        Kind::System
    }
}

/// The record of a slab, at its start (see the invariants of the module).
#[repr(C)]
struct Slab {
    next: *mut Slab,
    prev: *mut Slab,
    /// The blocks freed.
    free: *mut u8,
    /// The offset in the slab of the first block that was never handed out.
    fresh: u32,
    /// The blocks handed out.
    live: u32,
    class: u8,
    shard: u8,
    listed: bool,
}

struct Shard {
    slabs: [*mut Slab; CLASSES],
    spare: [*mut Slab; 2],
}

// SAFETY: the slabs a shard points to are read and written under its lock, by whichever
// thread holds it (invariant 4).
unsafe impl Send for Shard {}

impl Shard {
    /// Put `slab` at the head of the list of class `c`.
    ///
    /// # Safety
    ///
    /// `slab` is a slab of this shard of class `c` that is in no list, and the lock of the
    /// shard is held.
    unsafe fn link(&mut self, slab: *mut Slab, c: usize) {
        let next = self.slabs[c];
        // SAFETY: the caller's contract; `next` is the head of the list, a slab of the shard.
        unsafe {
            (*slab).prev = null_mut();
            (*slab).next = next;
            (*slab).listed = true;
            if !next.is_null() {
                (*next).prev = slab;
            }
        }
        self.slabs[c] = slab;
    }

    /// Take `slab` out of the list of class `c`.
    ///
    /// # Safety
    ///
    /// `slab` is in the list of class `c` of this shard, and the lock of the shard is held.
    unsafe fn unlink(&mut self, slab: *mut Slab, c: usize) {
        // SAFETY: the caller's contract; its neighbours in the list are slabs of the shard.
        unsafe {
            let (prev, next) = ((*slab).prev, (*slab).next);
            if prev.is_null() {
                self.slabs[c] = next;
            } else {
                (*prev).next = next;
            }
            if !next.is_null() {
                (*next).prev = prev;
            }
            (*slab).listed = false;
        }
    }
}

thread_local! {
    /// The shard this thread allocates from (`usize::MAX`: none yet).
    static SHARD: Cell<usize> = const { Cell::new(usize::MAX) };
}

/// The threads that were given a shard.
static THREADS: AtomicUsize = AtomicUsize::new(0);

/// The shard this thread allocates from: the threads take them in turn.
#[inline]
fn shard() -> usize {
    let own = SHARD.try_with(|s| {
        let mut i = s.get();
        if i == usize::MAX {
            i = THREADS.fetch_add(1, Relaxed) % SHARDS;
            s.set(i);
        }
        i
    });
    // (A thread that is ending has no cell any more.)
    own.unwrap_or(0)
}

fn lock(shard: &Mutex<Shard>) -> MutexGuard<'_, Shard> {
    // (Nothing panics under the lock but a failed `debug_assert`.)
    shard.lock().unwrap_or_else(|e| e.into_inner())
}

/// See the module's description.  Its functions have the contract of those of
/// [`GlobalAlloc`] they are named after.
pub(super) struct Heap {
    pool: Pool,
    shards: [Mutex<Shard>; SHARDS],
}

impl Heap {
    pub(super) const fn new() -> Heap {
        Heap {
            pool: Pool::new(),
            shards: [const {
                Mutex::new(Shard {
                    slabs: [null_mut(); CLASSES],
                    spare: [null_mut(); 2],
                })
            }; SHARDS],
        }
    }

    /// # Safety
    ///
    /// That of [`GlobalAlloc::alloc`].
    #[inline]
    pub(super) unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        match kind(l) {
            Kind::Slab(c) => self.block(shard(), c),
            Kind::Run(n) => self.pool.take(n, 1),
            // SAFETY: the caller's contract.
            Kind::System => unsafe { System.alloc(l) },
        }
    }

    /// # Safety
    ///
    /// That of [`GlobalAlloc::alloc_zeroed`].
    pub(super) unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        if kind(l) == Kind::System {
            // SAFETY: the caller's contract.
            return unsafe { System.alloc_zeroed(l) };
        }
        // SAFETY: the caller's contract.
        let p = unsafe { self.alloc(l) };
        if !p.is_null() {
            // (A block of the heap may be one that was freed, or lie in memory that was.)
            // SAFETY: `p` is a block of `l.size()` bytes or more.
            unsafe { p.write_bytes(0, l.size()) };
        }
        p
    }

    /// # Safety
    ///
    /// That of [`GlobalAlloc::dealloc`], for a block of this heap.
    #[inline]
    pub(super) unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        match kind(l) {
            // SAFETY: the block has the layout it was allocated with, so the kind it was
            // allocated as: a block of class `c` of this heap that is handed out.
            Kind::Slab(c) => unsafe { self.unblock(p, c) },
            // SAFETY: likewise a run of `n` units of the pool.
            Kind::Run(n) => unsafe { self.pool.give(p, n) },
            // SAFETY: likewise a block of the system's allocator.
            Kind::System => unsafe { System.dealloc(p, l) },
        }
    }

    /// # Safety
    ///
    /// That of [`GlobalAlloc::realloc`], for a block of this heap.
    pub(super) unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        // SAFETY: the caller's contract: `n`, rounded up to the alignment, is a valid size.
        let new = unsafe { Layout::from_size_align_unchecked(n, l.align()) };
        match (kind(l), kind(new)) {
            // SAFETY: a block of the system's allocator, and the caller's contract.
            (Kind::System, Kind::System) => unsafe { System.realloc(p, l, n) },
            (Kind::Slab(a), Kind::Slab(b)) if a == b => p,
            // SAFETY: a run of `a` units of the pool, of which the caller keeps what fits
            // in `n` bytes.
            (Kind::Run(a), Kind::Run(b)) if a == b || unsafe { self.pool.resize(p, a, b) } => p,
            _ => {
                // SAFETY: `new` has a nonzero size by the caller's contract.
                let q = unsafe { self.alloc(new) };
                if !q.is_null() {
                    // SAFETY: both blocks have `min(l.size(), n)` bytes or more, and the
                    // new one is not the old one; the old one is freed once, with its layout.
                    unsafe {
                        std::ptr::copy_nonoverlapping(p, q, l.size().min(n));
                        self.dealloc(p, l);
                    }
                }
                q
            }
        }
    }

    /// A block of class `c`, from the slabs of shard `s`.  Null if the pool has no slab left
    /// to give.
    fn block(&self, s: usize, c: usize) -> *mut u8 {
        let size = SIZES[c];
        let mut shard = lock(&self.shards[s]);
        let mut slab = shard.slabs[c];
        if slab.is_null() {
            let k = slab_kind(c);
            slab = std::mem::replace(&mut shard.spare[k], null_mut());
            if slab.is_null() {
                slab = self.pool.take(SLAB_UNITS[k], SLAB_UNITS[k]).cast();
                if slab.is_null() {
                    return null_mut();
                }
            }
            let record = Slab {
                next: null_mut(),
                prev: null_mut(),
                free: null_mut(),
                fresh: START[c],
                live: 0,
                class: c as u8,
                shard: s as u8,
                listed: false,
            };
            // SAFETY: `slab` is `slab_bytes(c)` bytes aligned to as much, the spare of this
            // shard or a run of the pool: none of its blocks is handed out, so nothing
            // reads the record (invariants 3 and 4), and it is this shard's from here on.
            unsafe {
                slab.write(record);
                shard.link(slab, c);
            }
        }
        // SAFETY: `slab` is in the list of class `c` of the shard, whose lock is held: it
        // has a freed block, which holds the address of the next one in its first bytes
        // (see `unblock`), or room for one more at `fresh` (invariants 1 and 2).
        unsafe {
            let p = (*slab).free;
            let p = if p.is_null() {
                let p = slab.cast::<u8>().add((*slab).fresh as usize);
                (*slab).fresh += size as u32;
                p
            } else {
                (*slab).free = p.cast::<*mut u8>().read();
                p
            };
            (*slab).live += 1;
            if (*slab).free.is_null() && (*slab).fresh as usize + size > slab_bytes(c) {
                shard.unlink(slab, c);
            }
            p
        }
    }

    /// Take back the block `p` of class `c`.
    ///
    /// # Safety
    ///
    /// `p` is a block of class `c` of this heap that is handed out, and nothing uses it any
    /// more.
    unsafe fn unblock(&self, p: *mut u8, c: usize) {
        let slab = (p as usize & !(slab_bytes(c) - 1)) as *mut Slab;
        // SAFETY: a slab is aligned to its size, so this is the slab of `p`; one of its
        // blocks is handed out, so `shard` is not written (invariant 4).
        let s = unsafe { (*slab).shard } as usize;
        let released = {
            let mut shard = lock(&self.shards[s]);
            // SAFETY: the record of a slab of the shard, under its lock; `p` is a block of
            // it that is the caller's alone, with room for an address (16 bytes or more,
            // aligned to as much).
            unsafe {
                debug_assert!((*slab).class as usize == c && (*slab).live > 0);
                debug_assert!((p as usize - slab as usize) < (*slab).fresh as usize);
                debug_assert!((p as usize - slab as usize - START[c] as usize).is_multiple_of(SIZES[c]));
                p.cast::<*mut u8>().write((*slab).free);
                (*slab).free = p;
                (*slab).live -= 1;
                if (*slab).live != 0 {
                    if !(*slab).listed {
                        shard.link(slab, c);
                    }
                    false
                } else {
                    if (*slab).listed {
                        shard.unlink(slab, c);
                    }
                    let k = slab_kind(c);
                    let kept = shard.spare[k].is_null();
                    if kept {
                        shard.spare[k] = slab;
                    }
                    !kept
                }
            }
        };
        if released {
            // SAFETY: the slab is a run of the pool, none of its blocks is handed out, and
            // it is in no list and no shard's spare: nothing else has it.
            unsafe { self.pool.give(slab.cast(), SLAB_UNITS[slab_kind(c)]) };
        }
    }

    /// Give back to the system all that can be: the slabs the shards keep, what the free
    /// units of the chunks hold, and the chunk kept.
    pub(super) fn trim(&self) {
        for shard in &self.shards {
            let spare = std::mem::replace(&mut lock(shard).spare, [null_mut(); 2]);
            for (k, slab) in spare.into_iter().enumerate() {
                if !slab.is_null() {
                    // SAFETY: as in `unblock`.
                    unsafe { self.pool.give(slab.cast(), SLAB_UNITS[k]) };
                }
            }
        }
        self.pool.trim();
    }

    /// Set [`PIECE`] bytes of the heap aside: no block is served from them until they are
    /// given back with [`take_back`](Self::take_back), and they hold no resident memory.
    /// Null if the pool has no such run of units to give.
    pub(super) fn set_aside(&self) -> *mut u8 {
        let p = self.pool.take(SLAB_UNITS[1], SLAB_UNITS[1]);
        if !p.is_null() {
            // SAFETY: the run just taken, which nothing reads.
            unsafe { super::pool::discard(p, PIECE) };
        }
        p
    }

    /// Give the piece `p` back to the heap, for its blocks.
    ///
    /// # Safety
    ///
    /// `p` came from [`set_aside`](Self::set_aside) of this heap, and is given back once.
    pub(super) unsafe fn take_back(&self, p: *mut u8) {
        // SAFETY: the caller's contract: a run of that many units of the pool.
        unsafe { self.pool.give(p, SLAB_UNITS[1]) };
    }

    /// The chunks held (one memory mapping each), the units of 64 KiB in use (slabs and
    /// runs), and the free units that may still hold resident memory.
    #[cfg(test)]
    pub(super) fn held(&self) -> (usize, usize, usize) {
        self.pool.held()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(size: usize, align: usize) -> Layout {
        Layout::from_size_align(size, align).unwrap()
    }

    /// A sequence of numbers that is the same in every run.
    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }

        /// A size: of a slab's block mostly, of a run or of the system's at times.
        fn size(&mut self) -> usize {
            match self.below(40) {
                0 => 1 + self.below(LARGEST + (1 << 20)),
                1..=3 => 1 + self.below(4 * MEDIUM),
                4..=9 => 1 + self.below(MEDIUM),
                10..=19 => 1 + self.below(SMALL),
                _ => 1 + self.below(300),
            }
        }
    }

    /// Write to the `size` bytes at `p` what [`same`] finds there: the first and last 64
    /// bytes, and bytes between (see `marks`: every byte of a large block would take the
    /// tests' time and memory).
    fn fill(p: *mut u8, size: usize, tag: usize) {
        for at in marks(size) {
            // SAFETY: inside the block, which the caller holds.
            unsafe { p.add(at).write((at ^ tag ^ (tag >> 8)) as u8) };
        }
    }

    fn same(p: *mut u8, size: usize, tag: usize) -> bool {
        // SAFETY: inside the block, which the caller holds and filled.
        marks(size).all(|at| unsafe { p.add(at).read() } == (at ^ tag ^ (tag >> 8)) as u8)
    }

    fn marks(size: usize) -> impl Iterator<Item = usize> {
        let head = 0..size.min(64);
        let tail = size.saturating_sub(64).max(head.end)..size;
        // (A byte of each page; of a large block, of one page in so many.)
        let pages = (head.end..tail.start).step_by(4096 * (1 + size / (256 << 10)));
        head.chain(pages).chain(tail)
    }

    #[test]
    fn every_size_has_the_smallest_class_that_holds_it() {
        for c in 0..CLASSES {
            assert!(SIZES[c].is_multiple_of(16), "class {c}");
            assert!(c == 0 || SIZES[c - 1] < SIZES[c], "class {c}");
            // (A class is at most a quarter above the one before it, past the first ones.)
            assert!(c < 8 || SIZES[c] * 4 <= SIZES[c - 1] * 5, "class {c}");
            assert_eq!(class(SIZES[c]), c);
            let blocks = (slab_bytes(c) - START[c] as usize) / SIZES[c];
            assert!(blocks >= 7, "class {c}: {blocks} blocks to a slab");
            assert!(START[c] as usize >= HEAD && (START[c] as usize).is_power_of_two());
        }
        assert_eq!(SIZES[0], 16);
        let mut c = 0;
        for size in 1..=MEDIUM {
            if size > SIZES[c] {
                c += 1;
            }
            assert_eq!(class(size), c, "{size} bytes");
        }
        assert_eq!(c, CLASSES - 1);
        assert_eq!(class(0), 0);
    }

    #[test]
    fn the_kind_of_a_layout_gives_its_size_and_alignment() {
        let sizes = (1..600)
            .chain((0..CLASSES).flat_map(|c| [SIZES[c] - 1, SIZES[c], SIZES[c] + 1]))
            .chain([
                4095,
                4096,
                4097,
                UNIT - 1,
                UNIT,
                UNIT + 1,
                3 * UNIT,
                LARGEST - 1,
                LARGEST,
                LARGEST + 1,
            ]);
        for size in sizes {
            for shift in 0..=18 {
                let align = 1usize << shift;
                match kind(layout(size, align)) {
                    Kind::Slab(c) => {
                        assert!(size <= MEDIUM && align <= PAGE);
                        assert!(SIZES[c] >= size, "{size}/{align}: class {c}");
                        // Blocks are at `START[c] + i * SIZES[c]` in a slab aligned to
                        // its size, which is more than a page.
                        assert!(SIZES[c].is_multiple_of(align.max(16)) || align <= 16, "{size}/{align}");
                        assert!((START[c] as usize).is_multiple_of(align.max(16)), "{size}/{align}");
                        assert!(slab_bytes(c).is_multiple_of(PAGE));
                        if align <= 16 {
                            assert_eq!(c, class(size));
                        }
                    }
                    Kind::Run(n) => {
                        assert!(size > MEDIUM || align > PAGE);
                        assert!(n * UNIT >= size && (n - 1) * UNIT < size && align <= UNIT && size <= LARGEST);
                    }
                    Kind::System => assert!(size > LARGEST || align > UNIT),
                }
            }
        }
    }

    /// Blocks of every class's sizes and around them, of runs and of the system's, with
    /// every alignment: aligned, apart from each other, and holding what was written.
    #[test]
    fn blocks_are_aligned_and_apart() {
        static HEAP: Heap = Heap::new();
        let mut sizes: Vec<usize> = (0..CLASSES)
            .flat_map(|c| [SIZES[c] - 1, SIZES[c], SIZES[c] + 1])
            .collect();
        sizes.extend([1, 2, 15, UNIT - 1, UNIT, UNIT + 1, 5 * UNIT + 1, LARGEST, LARGEST + 1]);
        let mut held: Vec<(usize, usize, Layout)> = Vec::new();
        for (i, &size) in sizes.iter().enumerate() {
            for align in [1, 2, 8, 16, 32, 64, 256, 4096, 8192, UNIT, 2 * UNIT] {
                // (The largest ones with a few alignments only.)
                if size > MEDIUM && !matches!(align, 8 | 32 | 8192) && i % 3 != 0 {
                    continue;
                }
                let l = layout(size, align);
                // SAFETY: a layout of nonzero size.
                let p = unsafe { HEAP.alloc(l) };
                assert!(!p.is_null());
                assert_eq!(p as usize % align, 0, "{size}/{align}");
                fill(p, size, held.len());
                held.push((p as usize, size, l));
            }
        }
        let mut by_address: Vec<(usize, usize)> = held.iter().map(|&(p, size, _)| (p, size)).collect();
        by_address.sort();
        for pair in by_address.windows(2) {
            assert!(pair[0].0 + pair[0].1 <= pair[1].0, "{pair:x?}");
        }
        for (tag, &(p, size, l)) in held.iter().enumerate() {
            assert!(same(p as *mut u8, size, tag), "{size}/{}", l.align());
            // SAFETY: allocated above with this layout, freed once.
            unsafe { HEAP.dealloc(p as *mut u8, l) };
        }
        HEAP.trim();
        assert_eq!(HEAP.held(), (0, 0, 0));
        assert!(HEAP.pool.consistent());
    }

    /// More blocks of a class than a slab has: further slabs are taken, every block is its
    /// own, and the slabs go back to the pool when their blocks are freed, but one.
    #[test]
    fn a_class_takes_slabs_as_it_needs_them_and_gives_them_back() {
        static HEAP: Heap = Heap::new();
        for c in [0, 7, 20, class(SMALL), class(SMALL) + 1, CLASSES - 1] {
            let (size, units) = (SIZES[c], SLAB_UNITS[slab_kind(c)]);
            let per_slab = (slab_bytes(c) - START[c] as usize) / size;
            let count = 2 * per_slab + per_slab / 2 + 1;
            let blocks: Vec<*mut u8> = (0..count).map(|_| HEAP.block(3, c)).collect();
            assert_eq!(HEAP.held().1, 3 * units, "class {c}: three slabs for {count} blocks");
            for (i, &p) in blocks.iter().enumerate() {
                assert!(!p.is_null());
                let slab = p as usize & !(slab_bytes(c) - 1);
                assert!(p as usize - slab >= START[c] as usize && p as usize - slab + size <= slab_bytes(c));
                assert!((p as usize - slab - START[c] as usize).is_multiple_of(size));
                fill(p, size, i);
            }
            let mut sorted: Vec<usize> = blocks.iter().map(|&p| p as usize).collect();
            sorted.sort();
            assert!(sorted.windows(2).all(|w| w[0] + size <= w[1]), "class {c}");
            // Freed in another order than allocated, from a thread of another shard.
            let mut order: Vec<usize> = (0..count).collect();
            let mut random = Random(0x9e37_79b9 + c as u64);
            for i in (1..count).rev() {
                order.swap(i, random.below(i + 1));
            }
            for (done, &i) in order.iter().enumerate() {
                assert!(same(blocks[i], size, i), "class {c}: block {i}");
                // SAFETY: a block of class `c` handed out above, freed once.
                unsafe { HEAP.unblock(blocks[i], c) };
                if done + 1 == per_slab / 2 {
                    // (As many again fit in the slabs there are, and none is a block that
                    // is still handed out.)
                    let again: Vec<*mut u8> = (0..done + 1).map(|_| HEAP.block(3, c)).collect();
                    assert_eq!(HEAP.held().1, 3 * units);
                    for p in again {
                        assert!(!order[done + 1..].iter().any(|&i| blocks[i] == p));
                        // SAFETY: handed out just above.
                        unsafe { HEAP.unblock(p, c) };
                    }
                }
            }
            assert_eq!(HEAP.held().1, units, "class {c}: one slab is kept");
            // The slab kept serves the next block, of another class of its size too.
            let other = if c == 0 { 1 } else { c - 1 };
            let p = HEAP.block(3, if slab_kind(other) == slab_kind(c) { other } else { c });
            assert_eq!(HEAP.held().1, units);
            // SAFETY: handed out just above, of the class asked for.
            unsafe { HEAP.unblock(p, if slab_kind(other) == slab_kind(c) { other } else { c }) };
            HEAP.trim();
            assert_eq!(HEAP.held(), (0, 0, 0), "class {c}");
        }
    }

    /// A block freed by a thread of another shard goes back to its own slab.
    #[test]
    fn a_block_is_freed_into_its_slab_from_any_thread() {
        static HEAP: Heap = Heap::new();
        let c = class(100);
        let first = HEAP.block(5, c) as usize;
        let second = HEAP.block(5, c) as usize;
        let third = HEAP.block(9, c) as usize;
        assert_ne!(first & !(UNIT - 1), third & !(UNIT - 1), "a slab for each shard");
        std::thread::spawn(move || {
            // SAFETY: a block of class `c`, handed out above and freed once.
            unsafe { HEAP.unblock(first as *mut u8, c) };
        })
        .join()
        .unwrap();
        assert_eq!(HEAP.block(9, c) as usize, third + SIZES[c], "not shard 9's");
        assert_eq!(HEAP.block(5, c) as usize, first, "shard 5's again");
        for p in [first, second, third, third + SIZES[c]] {
            // SAFETY: handed out above, freed once.
            unsafe { HEAP.unblock(p as *mut u8, c) };
        }
        HEAP.trim();
        assert_eq!(HEAP.held(), (0, 0, 0));
    }

    /// A block freed and allocated again where its slab empties takes nothing from the pool.
    #[test]
    fn an_empty_slab_is_kept_for_the_next_block() {
        static HEAP: Heap = Heap::new();
        for size in [24, 5000, 100_000] {
            let l = layout(size, 8);
            // SAFETY: a nonzero size; each block is freed once with its layout.
            unsafe {
                let p = HEAP.alloc(l);
                let held = HEAP.held();
                for _ in 0..100 {
                    HEAP.dealloc(p, l);
                    assert_eq!(HEAP.alloc(l), p);
                    assert_eq!(HEAP.held(), held);
                }
                HEAP.dealloc(p, l);
            }
        }
        HEAP.trim();
        assert_eq!(HEAP.held(), (0, 0, 0));
    }

    /// `realloc` to every kind of block from every kind: the contents are kept up to the
    /// smaller size, a block that stays of its class or grows into free units stays where
    /// it is, and the old block is free again.
    #[test]
    fn a_block_grows_and_shrinks_across_classes_and_kinds() {
        static HEAP: Heap = Heap::new();
        let sizes = [
            1,
            16,
            17,
            100,
            SMALL,
            SMALL + 1,
            MEDIUM - 1,
            MEDIUM,
            MEDIUM + 1,
            3 * UNIT,
            3 * UNIT + 1,
            20 * UNIT,
            LARGEST,
            LARGEST + 1,
            LARGEST + UNIT,
        ];
        for align in [8, 32, 4096] {
            for (i, &from) in sizes.iter().enumerate() {
                for (j, &to) in sizes.iter().enumerate() {
                    let (old, new) = (layout(from, align), layout(to, align));
                    let tag = 1000 * i + j;
                    // SAFETY: layouts of nonzero size; each block is freed once, with the
                    // layout it has then.
                    unsafe {
                        let p = HEAP.alloc(old);
                        assert!(!p.is_null());
                        fill(p, from, tag);
                        let q = HEAP.realloc(p, old, to);
                        assert!(!q.is_null());
                        assert_eq!(q as usize % align, 0);
                        // What `fill` wrote in the bytes that are kept.
                        let kept = from.min(to);
                        assert!(
                            marks(from)
                                .filter(|&at| at < kept)
                                .all(|at| q.add(at).read() == (at ^ tag ^ (tag >> 8)) as u8),
                            "{from} to {to} bytes, aligned to {align}"
                        );
                        match (kind(old), kind(new)) {
                            (Kind::Slab(a), Kind::Slab(b)) => assert_eq!(p == q, a == b, "{from} to {to}"),
                            // (A run grows where it is if the units after it are free,
                            // which a slab that a shard keeps may not be.)
                            (Kind::Run(a), Kind::Run(b)) => assert!(p == q || b > a, "{from} to {to}"),
                            (Kind::System, Kind::System) => {}
                            _ => assert_ne!(p, q, "{from} to {to}"),
                        }
                        fill(q, to, tag + 1);
                        assert!(same(q, to, tag + 1));
                        HEAP.dealloc(q, new);
                    }
                }
            }
        }
        HEAP.trim();
        assert_eq!(HEAP.held(), (0, 0, 0));
        assert!(HEAP.pool.consistent());
    }

    /// A block asked for zeroed is, where the memory was written to before.
    #[test]
    fn a_zeroed_block_is_zero_in_memory_that_was_used() {
        static HEAP: Heap = Heap::new();
        for size in [1, 40, 4096, SMALL, 70_000, MEDIUM, MEDIUM + 1, 10 * UNIT, LARGEST + 1] {
            let l = layout(size, 16);
            // SAFETY: a nonzero size; each block is freed once with its layout.
            unsafe {
                for _ in 0..3 {
                    let dirty: Vec<*mut u8> = (0..4).map(|_| HEAP.alloc(l)).collect();
                    for &p in &dirty {
                        assert!(!p.is_null());
                        p.write_bytes(0xa5, size);
                    }
                    for &p in &dirty {
                        HEAP.dealloc(p, l);
                    }
                    let p = HEAP.alloc_zeroed(l);
                    assert!(!p.is_null());
                    assert!(
                        std::slice::from_raw_parts(p, size).iter().all(|&b| b == 0),
                        "{size} bytes"
                    );
                    p.write_bytes(0x5a, size);
                    HEAP.dealloc(p, l);
                }
            }
        }
        HEAP.trim();
        assert_eq!(HEAP.held(), (0, 0, 0));
    }

    /// Threads that allocate, grow, shrink and free blocks of every kind in an order that
    /// is the same in every run, and free each other's: every block holds what its owner
    /// wrote until it is freed (a block handed out twice, or one that overlaps another,
    /// would not), and when all is freed nothing is held.
    #[test]
    fn threads_allocate_and_free_each_others_blocks() {
        static HEAP: Heap = Heap::new();
        const THREADS: usize = 16;
        // (Blocks passed on: any thread frees them.)
        static PASSED: Mutex<Vec<(usize, Layout, usize)>> = Mutex::new(Vec::new());
        let steps = if cfg!(debug_assertions) { 6_000 } else { 30_000 };
        let workers: Vec<_> = (0..THREADS)
            .map(|t| {
                std::thread::spawn(move || {
                    let mut random = Random(0x1234_5678_9abc_def1u64.wrapping_mul(t as u64 + 1));
                    let mut held: Vec<(*mut u8, Layout, usize)> = Vec::new();
                    let mut bytes = 0usize;
                    for step in 0..steps {
                        let tag = (t << 24) | step;
                        // (Each thread holds some megabytes at most.)
                        let roll = if bytes > 24 << 20 {
                            5 + random.below(5)
                        } else {
                            random.below(10)
                        };
                        match roll {
                            0..=4 => {
                                let align = [1, 8, 8, 16, 32, 64, 4096][random.below(7)];
                                let l = layout(random.size(), align);
                                // SAFETY: a layout of nonzero size.
                                let p = unsafe {
                                    if random.below(8) == 0 {
                                        HEAP.alloc_zeroed(l)
                                    } else {
                                        HEAP.alloc(l)
                                    }
                                };
                                assert!(!p.is_null() && (p as usize).is_multiple_of(align));
                                fill(p, l.size(), tag);
                                bytes += l.size();
                                held.push((p, l, tag));
                            }
                            5..=6 if !held.is_empty() => {
                                let (p, l, was) = held.swap_remove(random.below(held.len()));
                                assert!(same(p, l.size(), was), "thread {t}, step {step}: {l:?}");
                                bytes -= l.size();
                                // SAFETY: a block of the heap held by this thread, freed once.
                                unsafe { HEAP.dealloc(p, l) };
                            }
                            7 if !held.is_empty() => {
                                let i = random.below(held.len());
                                let (p, l, was) = held[i];
                                assert!(same(p, l.size(), was), "thread {t}, step {step}: {l:?}");
                                let n = random.size();
                                // SAFETY: a block of the heap held by this thread.
                                let q = unsafe { HEAP.realloc(p, l, n) };
                                assert!(!q.is_null() && (q as usize).is_multiple_of(l.align()));
                                fill(q, n, tag);
                                bytes = bytes - l.size() + n;
                                held[i] = (q, layout(n, l.align()), tag);
                            }
                            8 if !held.is_empty() => {
                                let (p, l, was) = held.swap_remove(random.below(held.len()));
                                bytes -= l.size();
                                PASSED.lock().unwrap().push((p as usize, l, was));
                            }
                            _ => {
                                let passed = PASSED.lock().unwrap().pop();
                                if let Some((p, l, was)) = passed {
                                    assert!(same(p as *mut u8, l.size(), was), "thread {t}, step {step}: {l:?}");
                                    // SAFETY: a block of the heap that its owner passed on.
                                    unsafe { HEAP.dealloc(p as *mut u8, l) };
                                }
                            }
                        }
                    }
                    for (p, l, was) in held {
                        assert!(same(p, l.size(), was), "thread {t}, at the end: {l:?}");
                        // SAFETY: as above.
                        unsafe { HEAP.dealloc(p, l) };
                    }
                })
            })
            .collect();
        for w in workers {
            w.join().unwrap();
        }
        for (p, l, was) in PASSED.lock().unwrap().drain(..) {
            assert!(same(p as *mut u8, l.size(), was));
            // SAFETY: as above.
            unsafe { HEAP.dealloc(p as *mut u8, l) };
        }
        assert!(HEAP.pool.consistent());
        HEAP.trim();
        assert_eq!(HEAP.held(), (0, 0, 0), "every block was freed");
    }

    /// Pieces set aside are apart from each other and from every block, serve none until
    /// they are given back, and are free memory of the heap from then on.
    #[test]
    fn pieces_set_aside_serve_no_block_until_given_back() {
        static HEAP: Heap = Heap::new();
        let l = layout(3 * UNIT, 8);
        // SAFETY: layouts of nonzero size; each block and piece is given back once.
        unsafe {
            // (Memory that was used: a piece taken from it holds none of it.)
            let used: Vec<*mut u8> = (0..40).map(|_| HEAP.alloc(l)).collect();
            for &p in &used {
                p.write_bytes(0xa5, l.size());
                HEAP.dealloc(p, l);
            }
            let pieces: Vec<*mut u8> = (0..64).map(|_| HEAP.set_aside()).collect();
            assert!(
                pieces
                    .iter()
                    .all(|p| !p.is_null() && (*p as usize).is_multiple_of(PIECE))
            );
            assert_eq!(HEAP.held().1, 64 * PIECE / UNIT);
            let blocks: Vec<*mut u8> = (0..40).map(|_| HEAP.alloc(l)).collect();
            let mut all: Vec<(usize, usize)> = (pieces.iter().map(|&p| (p as usize, PIECE)))
                .chain(blocks.iter().map(|&p| (p as usize, l.size())))
                .collect();
            all.sort();
            assert!(all.windows(2).all(|w| w[0].0 + w[0].1 <= w[1].0), "apart");
            if super::super::pool::gives_units_back() {
                for &p in &pieces {
                    let zero = (0..PIECE).step_by(4096).all(|at| p.add(at).read() == 0);
                    assert!(zero, "a piece holds nothing of what its memory held");
                }
            }
            for &p in &blocks {
                HEAP.dealloc(p, l);
            }
            // Given back, the pieces are free units of the heap like any other.
            for &p in &pieces {
                HEAP.take_back(p);
            }
            assert_eq!(HEAP.held().1, 0);
        }
        assert!(HEAP.pool.consistent());
        HEAP.trim();
        assert_eq!(HEAP.held(), (0, 0, 0));
    }

    impl super::model::Allocator for Heap {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            // SAFETY: the caller's contract.
            unsafe { Heap::alloc(self, l) }
        }

        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            // SAFETY: the caller's contract.
            unsafe { Heap::alloc_zeroed(self, l) }
        }

        unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
            // SAFETY: the caller's contract.
            unsafe { Heap::realloc(self, p, l, n) }
        }

        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            // SAFETY: the caller's contract.
            unsafe { Heap::dealloc(self, p, l) }
        }

        fn trim(&self) {
            Heap::trim(self);
        }
    }

    /// The heap against a model of its blocks (`tests/support/alloc_model.rs`): no two
    /// blocks held at once share a byte, each is aligned and holds what was written to it
    /// until it is freed, by whichever thread, and through every resizing; with a thread
    /// to a shard, and with more threads than shards.
    #[test]
    fn blocks_held_at_once_share_no_byte() {
        static HEAP: Heap = Heap::new();
        let steps = if cfg!(debug_assertions) { 6_000 } else { 30_000 };
        for (threads, steps, most) in [(12, steps, 24 << 20), (SHARDS + 16, steps / 8, 4 << 20)] {
            let done = super::model::run(&HEAP, threads, steps, most, 0x0241_5eed_0000_0001 + threads as u64);
            // (The sequence did what it is for.)
            assert!(
                done.allocated > threads * steps / 4 && done.zeroed > done.allocated / 12,
                "{done:?}"
            );
            assert!(
                done.resized > threads * steps / 8 && done.resized_in_place > done.resized / 20,
                "{done:?}"
            );
            assert!(
                done.freed_by_another > threads * steps / 40 && done.trimmed > 0,
                "{done:?}"
            );
            assert!(HEAP.pool.consistent());
            HEAP.trim();
            assert_eq!(HEAP.held(), (0, 0, 0), "every block was freed");
        }
    }

    /// The lines of `/proc/self/maps`: the memory mappings of this process.
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    fn mappings() -> usize {
        std::fs::read_to_string("/proc/self/maps").unwrap().lines().count()
    }

    /// Tens of thousands of blocks of 130 to 330 KiB, every other one freed: what leaves
    /// the system's allocator with a mapping for each block or so (issue #241) costs the
    /// heap one for each chunk.  (The blocks are not written to: they take address space
    /// only.  Other tests of this process map and unmap memory meanwhile, so the count is
    /// compared with a bound far above theirs and far below the blocks'.)
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    #[test]
    fn live_blocks_cost_a_mapping_for_each_chunk_only() {
        static HEAP: Heap = Heap::new();
        let before = mappings();
        let mut random = Random(0x0241_0241_0241_0241);
        let mut blocks: Vec<(*mut u8, Layout)> = (0..20_000)
            .map(|_| {
                let l = layout((130 << 10) + random.below(200 << 10), 8);
                // SAFETY: a layout of nonzero size.
                (unsafe { HEAP.alloc(l) }, l)
            })
            .collect();
        assert!(blocks.iter().all(|b| !b.0.is_null()));
        for (i, (p, l)) in blocks.iter_mut().enumerate() {
            if i % 2 == 1 {
                // SAFETY: allocated above with this layout, freed once.
                unsafe { HEAP.dealloc(*p, *l) };
                *p = null_mut();
            }
        }
        let (chunks, units, _) = HEAP.held();
        let live = blocks.iter().filter(|b| !b.0.is_null()).count();
        let added = mappings().saturating_sub(before);
        assert_eq!(live, 10_000);
        assert!(units >= live * 3, "{units} units in use");
        assert!(
            added <= chunks + 1000,
            "{added} more mappings for {live} blocks in {chunks} chunks"
        );
        assert!(chunks < live / 20, "{chunks} chunks");
        for (p, l) in blocks {
            if !p.is_null() {
                // SAFETY: as above.
                unsafe { HEAP.dealloc(p, l) };
            }
        }
        HEAP.trim();
        assert_eq!(HEAP.held(), (0, 0, 0));
    }
}
