//! An allocator checked against a model of its blocks (issue #241: the allocator of the
//! build for the `musl` targets, `cverif::mem`).
//!
//! Threads allocate, resize and free blocks of every size and alignment in an order that is
//! the same in every run, and free and resize each other's.  Of each block:
//!
//! * its address is a multiple of its alignment, and one asked for zeroed is zero;
//! * what was written to it (from the number of the block and the address of each byte, so
//!   that two blocks never write the same) is still there when it is freed, resized or
//!   passed on, and in what a resized block keeps;
//! * no two blocks that are held at the same time share a byte.  Each thread notes when a
//!   block became its own (after the allocator returned it) and when it gave it back
//!   (before it told the allocator), with a number from one counter; at the end the notes
//!   are replayed in the order of their numbers against a map of the blocks held.  A block
//!   is held at least from one note to the other, so two that overlap in the replay did
//!   overlap.

use std::alloc::Layout;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

/// The four functions of an allocator (those of `std::alloc::GlobalAlloc`, with its
/// contract), and one that asks it to give free memory back to the system.
pub trait Allocator: Sync {
    /// # Safety
    ///
    /// That of `GlobalAlloc::alloc`.
    unsafe fn alloc(&self, l: Layout) -> *mut u8;
    /// # Safety
    ///
    /// That of `GlobalAlloc::alloc_zeroed`.
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8;
    /// # Safety
    ///
    /// That of `GlobalAlloc::realloc`.
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8;
    /// # Safety
    ///
    /// That of `GlobalAlloc::dealloc`.
    unsafe fn dealloc(&self, p: *mut u8, l: Layout);
    fn trim(&self);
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

    /// A size: small mostly; around the sizes where the allocator changes what it does;
    /// up to past the largest block it serves itself.
    fn size(&mut self) -> usize {
        const EDGES: [usize; 12] = [
            16,
            128,
            160,
            4096,
            8 << 10,
            10 << 10,
            64 << 10,
            128 << 10,
            192 << 10,
            1 << 20,
            8 << 20,
            (8 << 20) + (64 << 10),
        ];
        match self.below(100) {
            0..=49 => 1 + self.below(512),
            50..=69 => 1 + self.below(8 << 10),
            70..=81 => 1 + self.below(136 << 10),
            82..=89 => EDGES[self.below(EDGES.len())] - 2 + self.below(5),
            90..=96 => (128 << 10) + self.below(900 << 10),
            97..=98 => (1 << 20) + self.below(7 << 20),
            _ => (8 << 20) - (32 << 10) + self.below(1 << 20),
        }
    }

    /// An alignment: of a word or less mostly, up to more than the allocator serves itself.
    fn align(&mut self) -> usize {
        match self.below(20) {
            0..=11 => 1 << self.below(5),
            12..=16 => 32 << self.below(8),
            17..=18 => 8192 << self.below(4),
            _ => (128 << 10) << self.below(5),
        }
    }
}

/// The bytes of a block of `size` bytes that are written and looked at: all of a small
/// one; of a larger one its first and last 256, and 8 in each 1024 (some of every page).
fn marks(size: usize, mut f: impl FnMut(usize)) {
    if size <= 2048 {
        (0..size).for_each(f);
        return;
    }
    (0..256).for_each(&mut f);
    for at in (1024..size - 256 - 8).step_by(1024) {
        (at..at + 8).for_each(&mut f);
    }
    (size - 256..size).for_each(f);
}

/// What the block numbered `id` holds at the address `at`.
fn byte(id: u64, at: usize) -> u8 {
    ((id ^ at as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 56) as u8
}

/// # Safety
///
/// `p` is a block of `size` bytes that the caller holds.
unsafe fn fill(p: usize, size: usize, id: u64) {
    // SAFETY: inside the block.
    marks(size, |at| unsafe { ((p + at) as *mut u8).write(byte(id, p + at)) });
}

/// Whether the first `kept` bytes of the block of `size` bytes that was filled at `was`
/// with the number `id` are at `p` as they were written.
///
/// # Safety
///
/// `p` is a block of `kept` bytes or more that the caller holds.
unsafe fn same(p: usize, was: usize, size: usize, kept: usize, id: u64) -> bool {
    let mut same = true;
    // SAFETY: inside the block.
    marks(size, |at| {
        same &= at >= kept || unsafe { ((p + at) as *const u8).read() } == byte(id, was + at)
    });
    same
}

/// A block held: its address, its layout, its number.
#[derive(Clone, Copy)]
struct Held(usize, Layout, u64);

/// A note of a thread: the bytes `start..end` became a block of its own (or, `end` 0: the
/// block at `start` is given back), numbered `at` among all notes.
struct Note {
    at: u64,
    start: usize,
    end: usize,
}

/// What a run did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Done {
    pub allocated: usize,
    pub zeroed: usize,
    pub resized: usize,
    pub resized_in_place: usize,
    pub freed: usize,
    pub freed_by_another: usize,
    pub trimmed: usize,
}

struct Thread<'a> {
    allocator: &'a dyn Allocator,
    counter: &'a AtomicU64,
    passed: &'a Mutex<Vec<Held>>,
    random: Random,
    held: Vec<Held>,
    bytes: usize,
    notes: Vec<Note>,
    done: Done,
}

impl Thread<'_> {
    fn note(&mut self, start: usize, end: usize) -> u64 {
        let at = self.counter.fetch_add(1, SeqCst);
        self.notes.push(Note { at, start, end });
        at
    }

    fn allocate(&mut self) {
        let l = Layout::from_size_align(self.random.size(), self.random.align()).unwrap();
        let zeroed = self.random.below(6) == 0;
        // SAFETY: a layout of nonzero size.
        let p = unsafe {
            if zeroed {
                self.allocator.alloc_zeroed(l)
            } else {
                self.allocator.alloc(l)
            }
        } as usize;
        assert!(p != 0, "{l:?}: no memory");
        let id = self.note(p, p + l.size());
        assert!(p.is_multiple_of(l.align()), "{l:?} at {p:#x}");
        if zeroed {
            // SAFETY: the block just allocated, which `alloc_zeroed` wrote.
            let bytes = unsafe { std::slice::from_raw_parts(p as *const u8, l.size()) };
            assert!(bytes.iter().all(|&b| b == 0), "{l:?} at {p:#x}: not zero");
            self.done.zeroed += 1;
        }
        // SAFETY: the block just allocated.
        unsafe { fill(p, l.size(), id) };
        self.bytes += l.size();
        self.held.push(Held(p, l, id));
        self.done.allocated += 1;
    }

    /// Give `b`, which this thread holds, back.
    fn free(&mut self, b: Held) {
        let Held(p, l, id) = b;
        // SAFETY: a block this thread holds.
        assert!(
            unsafe { same(p, p, l.size(), l.size(), id) },
            "{l:?} at {p:#x}, to free"
        );
        self.note(p, 0);
        // SAFETY: allocated with this layout, and freed once.
        unsafe { self.allocator.dealloc(p as *mut u8, l) };
        self.done.freed += 1;
    }

    /// Resize `b`, which this thread holds; the block it is then.
    fn resize(&mut self, b: Held) -> Held {
        let Held(p, l, id) = b;
        // SAFETY: a block this thread holds.
        assert!(
            unsafe { same(p, p, l.size(), l.size(), id) },
            "{l:?} at {p:#x}, to resize"
        );
        let n = match self.random.below(4) {
            // (A little more or less: within a class, to the next one, over an edge.)
            0 => (l.size() + self.random.below(65)).saturating_sub(32).max(1),
            1 if l.size() < 8 << 20 => l.size() + l.size() / 2 + 1,
            _ => self.random.size(),
        };
        let new = Layout::from_size_align(n, l.align()).unwrap();
        self.note(p, 0);
        // SAFETY: a block allocated with `l`, and `n` is the size of a layout.
        let q = unsafe { self.allocator.realloc(p as *mut u8, l, n) } as usize;
        assert!(q != 0, "{l:?} to {n} bytes: no memory");
        let new_id = self.note(q, q + n);
        assert!(q.is_multiple_of(l.align()), "{new:?} at {q:#x}");
        // SAFETY: the block as it is now, of `n` bytes.
        unsafe {
            assert!(
                same(q, p, l.size(), l.size().min(n), id),
                "{l:?} at {p:#x} to {n} bytes at {q:#x}: not what it held"
            );
            fill(q, n, new_id);
        }
        self.done.resized += 1;
        self.done.resized_in_place += usize::from(p == q);
        Held(q, new, new_id)
    }

    fn step(&mut self, most: usize) {
        // (Above what a thread may hold, and with nothing to free, the other steps.)
        let roll = match self.random.below(1000) {
            roll if self.bytes > most => 400 + roll % 600,
            roll if self.held.is_empty() && (400..890).contains(&roll) => roll % 400,
            roll => roll,
        };
        match roll {
            0..=399 => self.allocate(),
            400..=599 => {
                let b = self.held.swap_remove(self.random.below(self.held.len()));
                self.bytes -= b.1.size();
                self.free(b);
            }
            600..=799 => {
                let i = self.random.below(self.held.len());
                self.bytes -= self.held[i].1.size();
                self.held[i] = self.resize(self.held[i]);
                self.bytes += self.held[i].1.size();
            }
            800..=889 => {
                // Passed on: another thread frees it, or resizes it and keeps it.
                let b = self.held.swap_remove(self.random.below(self.held.len()));
                self.bytes -= b.1.size();
                let mut passed = self.passed.lock().unwrap();
                if passed.len() < 64 {
                    passed.push(b);
                } else {
                    drop(passed);
                    self.free(b);
                }
            }
            890..=996 => {
                let b = self.passed.lock().unwrap().pop();
                if let Some(b) = b {
                    self.done.freed_by_another += 1;
                    if self.random.below(3) == 0 {
                        let b = self.resize(b);
                        self.bytes += b.1.size();
                        self.held.push(b);
                    } else {
                        self.free(b);
                    }
                }
            }
            997 => {
                self.allocator.trim();
                self.done.trimmed += 1;
            }
            _ => {
                // All of them at once: much memory is free, and goes back to the system.
                while let Some(b) = self.held.pop() {
                    self.free(b);
                }
                self.bytes = 0;
            }
        }
    }
}

/// `threads` threads take `steps` steps each on `allocator` (see the module), each
/// holding `most` bytes or a little more at most; every block is freed at the end.  What
/// they did, in all.  Panics where the allocator did not do what one must.
pub fn run(allocator: &dyn Allocator, threads: usize, steps: usize, most: usize, seed: u64) -> Done {
    let counter = AtomicU64::new(1);
    let passed = Mutex::new(Vec::new());
    let (mut notes, mut done) = (Vec::new(), Done::default());
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|t| {
                let (counter, passed) = (&counter, &passed);
                scope.spawn(move || {
                    let mut thread = Thread {
                        allocator,
                        counter,
                        passed,
                        random: Random(seed.wrapping_mul(2 * t as u64 + 1) | 1),
                        held: Vec::new(),
                        bytes: 0,
                        notes: Vec::new(),
                        done: Done::default(),
                    };
                    for _ in 0..steps {
                        thread.step(most);
                    }
                    while let Some(b) = thread.held.pop() {
                        thread.free(b);
                    }
                    (thread.notes, thread.done)
                })
            })
            .collect();
        for w in workers {
            let (n, d) = w.join().expect("a thread of the sequence");
            notes.extend(n);
            done.allocated += d.allocated;
            done.zeroed += d.zeroed;
            done.resized += d.resized;
            done.resized_in_place += d.resized_in_place;
            done.freed += d.freed;
            done.freed_by_another += d.freed_by_another;
            done.trimmed += d.trimmed;
        }
    });
    // What was passed on and not taken.
    for Held(p, l, id) in passed.into_inner().unwrap() {
        // SAFETY: a block its thread passed on, held by no other; freed once.
        unsafe {
            assert!(same(p, p, l.size(), l.size(), id), "{l:?} at {p:#x}, at the end");
            notes.push(Note {
                at: counter.fetch_add(1, SeqCst),
                start: p,
                end: 0,
            });
            allocator.dealloc(p as *mut u8, l);
        }
        done.freed += 1;
    }
    // The notes, in order: no block starts in, or reaches into, one that is held.
    notes.sort_by_key(|n| n.at);
    let mut held: BTreeMap<usize, usize> = BTreeMap::new();
    for n in &notes {
        if n.end == 0 {
            assert!(held.remove(&n.start).is_some(), "{:#x} was not held", n.start);
            continue;
        }
        if let Some((&start, &end)) = held.range(..n.end).next_back() {
            assert!(
                end <= n.start,
                "the block {:#x}..{:#x} was handed out while {start:#x}..{end:#x} was held",
                n.start,
                n.end
            );
        }
        held.insert(n.start, n.end);
    }
    assert!(held.is_empty(), "every block was freed");
    assert_eq!(done.allocated, done.freed, "every block was freed once");
    done
}
