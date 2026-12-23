//! Runs of units, out of chunks from the system's allocator.
//!
//! A chunk is [`CHUNK`] bytes obtained from the system's allocator in one piece (one memory
//! mapping), divided into units of [`UNIT`] bytes.  [`Pool::take`] hands out runs of
//! consecutive units of one chunk and [`Pool::give`] takes them back; a chunk left without
//! a unit in use goes back to the system (one such chunk is kept, so that a block freed and
//! allocated again at that edge does not map and unmap a chunk each time).
//!
//! What is kept of each chunk, in its first unit ([`Chunk`]):
//!
//! * `used`: a bit for each unit that is part of a run handed out (or is the first unit);
//! * `first`: a bit for the first unit of each run handed out, so that a run given back is
//!   checked to be one that was handed out, whole;
//! * `dirty`: a bit for each unit handed out since its memory was last given back to the
//!   system: a unit that is free and dirty may still hold resident memory.
//!
//! The memory of the units given back is not returned to the system at once (a block freed
//! is often allocated again): it is when the free dirty units of all chunks pass a mark
//! ([`KEEP`] and an eighth of the units in use), and when [`Pool::trim`] asks for it, with
//! `madvise(MADV_DONTNEED)` on Linux, which leaves the chunk one mapping.
//!
//! Everything is under one lock.  Invariants, which hold whenever the lock is free:
//!
//! 1. `base[..len]` are the addresses of the chunks, ascending; each is a live allocation
//!    of [`LAYOUT`] from the system's allocator, with a [`Chunk`] at its start.
//! 2. The runs handed out of a chunk do not overlap: a unit is in at most one, and its bit
//!    in `used` is set exactly when it is in one (or is unit 0, the chunk's own).
//! 3. `free` is the number of units of the chunk whose bit in `used` is clear, and `stale`
//!    the number of those whose bit in `dirty` is set; `in_use` and `stale` of the table
//!    are their sums over the chunks (`in_use` counts the units in runs).
//! 4. `room[i]` is at least the length of the longest run of free units of chunk `i`.
//! 5. `idle` is the number of chunks with no run handed out, and is at most 1.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::{Mutex, MutexGuard};

/// The bytes of a unit: a multiple of the size of a page of memory on every system (4, 16
/// and 64 KiB are in use), so that what a unit holds can be given back on its own.
pub(super) const UNIT: usize = 64 << 10;
/// The bytes of a chunk.
pub(super) const CHUNK: usize = 32 << 20;
/// The units of a chunk; the first one holds the chunk's own record.
pub(super) const UNITS: usize = CHUNK / UNIT;
const WORDS: usize = UNITS / 64;
/// The alignment of a chunk (so that a run that starts at a multiple of 16 units, as a
/// slab of the larger kind does, is at a multiple of 16 units in memory too).
pub(super) const ALIGN: usize = 16 * UNIT;
/// The most chunks at once (2 TiB): past it [`Pool::take`] fails as if the system had no
/// more memory.
const SLOTS: usize = 1 << 16;
/// The free dirty units kept (64 MiB), and see the module's description.
const KEEP: usize = (64 << 20) / UNIT;

const LAYOUT: Layout = match Layout::from_size_align(CHUNK, ALIGN) {
    Ok(l) => l,
    Err(_) => panic!("a valid layout"),
};

const _: () = assert!(UNITS.is_multiple_of(64) && UNITS <= u16::MAX as usize && size_of::<Chunk>() <= UNIT);

/// The record of a chunk, at its start.
#[repr(C)]
struct Chunk {
    used: [u64; WORDS],
    first: [u64; WORDS],
    dirty: [u64; WORDS],
    free: usize,
    stale: usize,
}

/// The bits `lo..hi` of a word (`lo < hi <= 64`).
fn mask(lo: usize, hi: usize) -> u64 {
    (!0u64 >> (64 - (hi - lo))) << lo
}

/// For each word that has bits of the units `lo..hi`: its index, and those bits.
fn each(lo: usize, hi: usize, mut f: impl FnMut(usize, u64)) {
    let mut at = lo;
    while at < hi {
        let word = at / 64;
        let end = hi.min(word * 64 + 64);
        f(word, mask(at - word * 64, end - word * 64));
        at = end;
    }
}

/// How many of the units `lo..hi` have their bit set.
fn ones(bits: &[u64; WORDS], lo: usize, hi: usize) -> usize {
    let mut n = 0;
    each(lo, hi, |w, m| n += (bits[w] & m).count_ones() as usize);
    n
}

fn bit(bits: &[u64; WORDS], at: usize) -> bool {
    (bits[at / 64] >> (at % 64)) & 1 != 0
}

/// The first unit at or after `at` whose bit is set in the words `word` gives ([`UNITS`]:
/// none).
fn next(word: impl Fn(usize) -> u64, mut at: usize) -> usize {
    while at < UNITS {
        // (The bits shifted in are zeros: what is found is in this word.)
        let rest = word(at / 64) >> (at % 64);
        if rest != 0 {
            return at + rest.trailing_zeros() as usize;
        }
        at = (at / 64 + 1) * 64;
    }
    UNITS
}

impl Chunk {
    /// The first run of `n` free units that starts at a multiple of `align` units; or else
    /// the length of the longest run of free units.
    fn find(&self, n: usize, align: usize) -> Result<usize, usize> {
        let (mut at, mut most) = (0, 0);
        while at < UNITS {
            let start = next(|w| !self.used[w], at);
            if start == UNITS {
                break;
            }
            let end = next(|w| self.used[w], start);
            let fit = start.next_multiple_of(align);
            if fit + n <= end {
                return Ok(fit);
            }
            most = most.max(end - start);
            at = end;
        }
        Err(most)
    }

    /// The free units `lo..hi` become used.
    fn claim(&mut self, lo: usize, hi: usize) {
        debug_assert!(lo < hi && hi <= UNITS && ones(&self.used, lo, hi) == 0);
        self.stale -= ones(&self.dirty, lo, hi);
        each(lo, hi, |w, m| {
            self.used[w] |= m;
            self.dirty[w] |= m;
        });
        self.free -= hi - lo;
    }

    /// The used units `lo..hi` become free (and are dirty: they were handed out).
    fn release(&mut self, lo: usize, hi: usize) {
        debug_assert!(lo < hi && hi <= UNITS);
        debug_assert!(ones(&self.used, lo, hi) == hi - lo && ones(&self.dirty, lo, hi) == hi - lo);
        each(lo, hi, |w, m| self.used[w] &= !m);
        self.free += hi - lo;
        self.stale += hi - lo;
    }

    /// Whether the `n` units from `at` are a run that was handed out, whole.
    fn holds(&self, at: usize, n: usize) -> bool {
        at >= 1
            && n >= 1
            && at + n <= UNITS
            && bit(&self.first, at)
            && ones(&self.used, at, at + n) == n
            && ones(&self.first, at + 1, at + n) == 0
            && (at + n == UNITS || !bit(&self.used, at + n) || bit(&self.first, at + n))
    }

    /// Give what the free dirty units of the chunk at `base` hold back to the system.
    fn purge(&mut self, base: usize) {
        let mut at = 0;
        while at < UNITS {
            let start = next(|w| self.dirty[w] & !self.used[w], at);
            if start == UNITS {
                break;
            }
            let end = next(|w| !(self.dirty[w] & !self.used[w]), start);
            // SAFETY: the units `start..end` of the chunk at `base` are free (invariant 2:
            // in no run handed out), and stay so while the lock of the pool is held.
            unsafe { discard((base + start * UNIT) as *mut u8, (end - start) * UNIT) };
            each(start, end, |w, m| self.dirty[w] &= !m);
            at = end;
        }
        self.stale = 0;
    }
}

/// The chunks, by address.
struct Table {
    len: usize,
    idle: usize,
    in_use: usize,
    stale: usize,
    base: [usize; SLOTS],
    room: [u16; SLOTS],
}

/// The record of the chunk at `base`.
///
/// # Safety
///
/// `base` is one of `Table::base[..len]`, the lock of the pool is held for as long as the
/// reference is used, and no other reference to the record is.
unsafe fn chunk<'a>(base: usize) -> &'a mut Chunk {
    // SAFETY: invariant 1, and the caller's contract.
    unsafe { &mut *(base as *mut Chunk) }
}

impl Table {
    /// The chunk the address `p` is in.
    fn index(&self, p: usize) -> Option<usize> {
        let i = self.base[..self.len].partition_point(|&b| b <= p);
        (i > 0 && p - self.base[i - 1] < CHUNK).then(|| i - 1)
    }

    /// Take chunk `i` out of the table (it is the caller's to give back to the system).
    fn remove(&mut self, i: usize) -> usize {
        let base = self.base[i];
        // SAFETY: a chunk of the table, under the lock.
        self.stale -= unsafe { chunk(base) }.stale;
        self.base.copy_within(i + 1..self.len, i);
        self.room.copy_within(i + 1..self.len, i);
        self.len -= 1;
        base
    }

    fn purge(&mut self) {
        for &base in &self.base[..self.len] {
            // SAFETY: a chunk of the table, under the lock.
            let c = unsafe { chunk(base) };
            if c.stale != 0 {
                c.purge(base);
            }
        }
        self.stale = 0;
    }
}

/// See the module's description.
pub(super) struct Pool(Mutex<Table>);

impl Pool {
    pub(super) const fn new() -> Pool {
        Pool(Mutex::new(Table {
            len: 0,
            idle: 0,
            in_use: 0,
            stale: 0,
            base: [0; SLOTS],
            room: [0; SLOTS],
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Table> {
        // (Nothing panics under the lock but a failed `debug_assert`.)
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A run of `n` units (`1..UNITS`) that starts at a multiple of `align` units (1 or 16)
    /// of its chunk: `n * UNIT` bytes aligned to `align * UNIT`, of unspecified contents.
    /// Null if the system gives no further chunk.
    pub(super) fn take(&self, n: usize, align: usize) -> *mut u8 {
        debug_assert!(n >= 1 && n + align <= UNITS && (align == 1 || align == 16));
        let mut t = self.lock();
        // (The first chunk by address that has the room: the last ones empty first.)
        for i in 0..t.len {
            if (t.room[i] as usize) < n {
                continue;
            }
            // SAFETY: a chunk of the table, under the lock.
            let c = unsafe { chunk(t.base[i]) };
            match c.find(n, align) {
                Ok(at) => return t.hand_out(i, at, n),
                Err(most) if most < n => t.room[i] = most as u16,
                Err(_) => {}
            }
        }
        if t.len == SLOTS {
            return std::ptr::null_mut();
        }
        // SAFETY: the layout has a nonzero size.
        let p = unsafe { System.alloc(LAYOUT) };
        if p.is_null() {
            return p;
        }
        let mut record = Chunk {
            used: [0; WORDS],
            first: [0; WORDS],
            dirty: [0; WORDS],
            free: UNITS - 1,
            stale: 0,
        };
        (record.used[0], record.first[0]) = (1, 1);
        // SAFETY: `p` is `CHUNK` bytes aligned to `ALIGN`, which a `Chunk` fits in, and
        // nothing else has them.
        unsafe { p.cast::<Chunk>().write(record) };
        let base = p as usize;
        let i = t.base[..t.len].partition_point(|&b| b < base);
        let len = t.len;
        t.base.copy_within(i..len, i + 1);
        t.room.copy_within(i..len, i + 1);
        (t.base[i], t.room[i]) = (base, (UNITS - 1) as u16);
        t.len += 1;
        t.idle += 1;
        // (A chunk with every unit but the first free has room for any run asked for.)
        let at = 1usize.next_multiple_of(align);
        t.hand_out(i, at, n)
    }

    /// Give back the run of `n` units at `p`, which [`take`](Self::take) returned (or
    /// [`resize`](Self::resize) made so long).
    ///
    /// # Safety
    ///
    /// `p` is a run of this pool of `n` units that is not given back yet, and nothing uses
    /// its memory any more.
    pub(super) unsafe fn give(&self, p: *mut u8, n: usize) {
        let released = {
            let mut t = self.lock();
            let (i, at) = t.locate(p, n);
            // SAFETY: a chunk of the table, under the lock.
            let c = unsafe { chunk(t.base[i]) };
            c.release(at, at + n);
            c.first[at / 64] &= !(1 << (at % 64));
            t.room[i] = c.free as u16;
            t.in_use -= n;
            t.stale += n;
            let released = if c.free != UNITS - 1 {
                None
            } else if t.idle == 0 {
                t.idle = 1;
                None
            } else {
                Some(t.remove(i))
            };
            if t.stale > KEEP + t.in_use / 8 {
                t.purge();
            }
            released
        };
        if let Some(base) = released {
            // SAFETY: the chunk came from `System.alloc(LAYOUT)`, no run of it is handed
            // out, and it is in the table no more: nothing else has it.
            unsafe { System.dealloc(base as *mut u8, LAYOUT) };
        }
    }

    /// Make the run of `was` units at `p` one of `now` units where it is.  Whether that was
    /// done: always for a shorter one; for a longer one, if the units after it were free.
    ///
    /// # Safety
    ///
    /// As [`give`](Self::give) for `p` and `was`, and nothing uses the memory past the
    /// first `now` units any more.
    pub(super) unsafe fn resize(&self, p: *mut u8, was: usize, now: usize) -> bool {
        debug_assert!(now >= 1);
        let mut t = self.lock();
        let (i, at) = t.locate(p, was);
        // SAFETY: a chunk of the table, under the lock.
        let c = unsafe { chunk(t.base[i]) };
        if now > was {
            if at + now > UNITS || ones(&c.used, at + was, at + now) != 0 {
                return false;
            }
            let stale = c.stale;
            c.claim(at + was, at + now);
            t.stale -= stale - c.stale;
            t.in_use += now - was;
        } else if now < was {
            c.release(at + now, at + was);
            t.room[i] = c.free as u16;
            t.stale += was - now;
            t.in_use -= was - now;
            if t.stale > KEEP + t.in_use / 8 {
                t.purge();
            }
        }
        true
    }

    /// Give back to the system all that can be: what the free units hold, and the chunk
    /// that is kept with no unit in use.
    pub(super) fn trim(&self) {
        let released = {
            let mut t = self.lock();
            t.purge();
            // SAFETY: chunks of the table, under the lock.
            let idle = (0..t.len).find(|&i| unsafe { chunk(t.base[i]) }.free == UNITS - 1);
            idle.map(|i| {
                t.idle -= 1;
                t.remove(i)
            })
        };
        if let Some(base) = released {
            // SAFETY: as in `give`.
            unsafe { System.dealloc(base as *mut u8, LAYOUT) };
        }
    }

    /// The chunks held, the units in runs handed out, and the free units that may still
    /// hold resident memory.
    #[cfg(test)]
    pub(super) fn held(&self) -> (usize, usize, usize) {
        let t = self.lock();
        (t.len, t.in_use, t.stale)
    }

    /// Whether what is recorded is what the invariants of the module say (for tests).
    #[cfg(test)]
    pub(super) fn consistent(&self) -> bool {
        let t = self.lock();
        let (mut idle, mut in_use, mut stale) = (0, 0, 0);
        for i in 0..t.len {
            // SAFETY: a chunk of the table, under the lock.
            let c = unsafe { chunk(t.base[i]) };
            let free = UNITS - ones(&c.used, 0, UNITS);
            let dirty = (0..UNITS).filter(|&u| bit(&c.dirty, u) && !bit(&c.used, u)).count();
            let sorted = i == 0 || t.base[i - 1] + CHUNK <= t.base[i];
            let most = c.find(UNITS, 1).unwrap_err();
            if !sorted || c.free != free || c.stale != dirty || (t.room[i] as usize) < most || !bit(&c.used, 0) {
                return false;
            }
            idle += usize::from(free == UNITS - 1);
            in_use += UNITS - 1 - free;
            stale += dirty;
        }
        idle == t.idle && idle <= 1 && in_use == t.in_use && stale == t.stale
    }
}

impl Table {
    /// Hand out the `n` free units from `at` of chunk `i`.
    fn hand_out(&mut self, i: usize, at: usize, n: usize) -> *mut u8 {
        // SAFETY: a chunk of the table, under the lock.
        let c = unsafe { chunk(self.base[i]) };
        if c.free == UNITS - 1 {
            self.idle -= 1;
        }
        let stale = c.stale;
        c.claim(at, at + n);
        c.first[at / 64] |= 1 << (at % 64);
        self.stale -= stale - c.stale;
        self.in_use += n;
        (self.base[i] + at * UNIT) as *mut u8
    }

    /// The chunk the run of `n` units at `p` is in, and its first unit there.  A run that
    /// was not handed out as such ends the process: the records of the allocator, or the
    /// memory of the program, are not what they must be, and nothing computed from here on
    /// could be trusted.
    fn locate(&self, p: *mut u8, n: usize) -> (usize, usize) {
        let Some(i) = self.index(p as usize) else { corrupt() };
        let offset = p as usize - self.base[i];
        // SAFETY: a chunk of the table, under the lock.
        if !offset.is_multiple_of(UNIT) || !unsafe { chunk(self.base[i]) }.holds(offset / UNIT, n) {
            corrupt();
        }
        (i, offset / UNIT)
    }
}

/// See [`Table::locate`].
#[cold]
pub(super) fn corrupt() -> ! {
    use std::io::Write;
    let _ = std::io::stderr().write_all(
        b"cverif: internal error: a block of memory was freed that was not allocated as such (see cverif::mem); \
          the process stops here, since nothing it computes from here on could be trusted\n",
    );
    std::process::abort()
}

/// Give the memory the `len` bytes at `p` hold back to the system, where that can be asked
/// without unmapping them; their contents are unspecified from then on.
///
/// # Safety
///
/// The bytes are in one allocation, and nothing reads them before writing them again.
#[cfg(target_os = "linux")]
pub(super) unsafe fn discard(p: *mut u8, len: usize) {
    unsafe extern "C" {
        fn madvise(addr: *mut std::ffi::c_void, len: usize, advice: std::ffi::c_int) -> std::ffi::c_int;
        fn getpagesize() -> std::ffi::c_int;
    }
    /// (`MADV_DONTNEED`, 4 on every architecture Rust has a Linux target for.)
    const DONTNEED: std::ffi::c_int = 4;
    // Only a range made of whole pages: the system refuses one that does not start at a
    // page, but rounds the length of one that does up to whole pages, and would take what
    // follows the range in its last page (on a system with pages larger than `UNIT`, the
    // units after it, which may be in use).
    // SAFETY: `getpagesize` of the C library that `std` links, which has no conditions.
    let page = unsafe { getpagesize() } as usize;
    if page == 0 || !(p as usize).is_multiple_of(page) || !len.is_multiple_of(page) {
        return;
    }
    // SAFETY: `madvise` of the same library.  With this advice it changes nothing but the
    // contents of the pages of the range, which the caller gives up.
    unsafe { madvise(p.cast(), len, DONTNEED) };
}

#[cfg(not(target_os = "linux"))]
pub(super) unsafe fn discard(_p: *mut u8, _len: usize) {}

/// Whether [`discard`] gives the memory of a unit back on this system (for tests).
#[cfg(test)]
pub(super) fn gives_units_back() -> bool {
    #[cfg(target_os = "linux")]
    {
        unsafe extern "C" {
            fn getpagesize() -> std::ffi::c_int;
        }
        // SAFETY: as in `discard`.
        UNIT.is_multiple_of(unsafe { getpagesize() } as usize)
    }
    #[cfg(not(target_os = "linux"))]
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() -> Box<Chunk> {
        let mut c = Box::new(Chunk {
            used: [0; WORDS],
            first: [0; WORDS],
            dirty: [0; WORDS],
            free: UNITS - 1,
            stale: 0,
        });
        (c.used[0], c.first[0]) = (1, 1);
        c
    }

    fn take(c: &mut Chunk, at: usize, n: usize) {
        c.claim(at, at + n);
        c.first[at / 64] |= 1 << (at % 64);
    }

    #[test]
    fn masks_and_counts_cover_exactly_their_range() {
        assert_eq!(mask(0, 64), !0);
        assert_eq!(mask(0, 1), 1);
        assert_eq!(mask(63, 64), 1 << 63);
        assert_eq!(mask(4, 12), 0xff0);
        let mut bits = [0u64; WORDS];
        for (lo, hi) in [
            (0, 1),
            (63, 65),
            (64, 128),
            (1, UNITS),
            (130, 131),
            (100, 300),
            (UNITS - 1, UNITS),
        ] {
            each(lo, hi, |w, m| bits[w] |= m);
            for u in 0..UNITS {
                assert_eq!(bit(&bits, u), (lo..hi).contains(&u), "{lo}..{hi}: unit {u}");
            }
            assert_eq!(ones(&bits, 0, UNITS), hi - lo);
            assert_eq!(ones(&bits, lo, hi), hi - lo);
            assert_eq!(next(|w| bits[w], 0), lo);
            assert_eq!(next(|w| !bits[w], lo), if hi == UNITS { UNITS } else { hi });
            each(lo, hi, |w, m| bits[w] &= !m);
            assert_eq!(bits, [0; WORDS]);
        }
        // (An empty range has no word.)
        each(70, 70, |_, _| panic!("no word"));
        assert_eq!(next(|w| bits[w], 0), UNITS);
    }

    #[test]
    fn a_run_is_found_first_fit_and_aligned() {
        let mut c = fresh();
        assert_eq!(c.find(1, 1), Ok(1));
        assert_eq!(c.find(UNITS - 1, 1), Ok(1));
        assert_eq!(c.find(UNITS, 1), Err(UNITS - 1));
        assert_eq!(c.find(16, 16), Ok(16));
        take(&mut c, 1, 3);
        take(&mut c, 6, 10);
        // 4..6 free, 16.. free
        assert_eq!(c.find(2, 1), Ok(4));
        assert_eq!(c.find(3, 1), Ok(16));
        assert_eq!(c.find(1, 16), Ok(16));
        take(&mut c, 17, 1);
        // 16 free, 18.. free: the next multiple of 16 that has 16 free units is 32
        assert_eq!(c.find(16, 16), Ok(32));
        assert_eq!(c.find(1, 16), Ok(16));
        take(&mut c, 18, UNITS - 18);
        assert_eq!(c.find(3, 1), Err(2));
        assert_eq!(c.find(2, 16), Err(2));
        assert_eq!(c.free, 3);
    }

    #[test]
    fn only_a_run_handed_out_whole_is_held() {
        let mut c = fresh();
        take(&mut c, 1, 4);
        take(&mut c, 5, 2);
        take(&mut c, 9, 1);
        assert!(c.holds(1, 4) && c.holds(5, 2) && c.holds(9, 1));
        // The chunk's own unit, a part of a run, two runs as one, a run and what follows it,
        // a free unit, a run from its middle, past the end.
        assert!(!c.holds(0, 1));
        assert!(!c.holds(1, 3));
        assert!(!c.holds(1, 6));
        assert!(!c.holds(5, 3));
        assert!(!c.holds(7, 1));
        assert!(!c.holds(2, 3));
        assert!(!c.holds(9, 0));
        assert!(!c.holds(UNITS - 1, 2));
        take(&mut c, UNITS - 2, 2);
        assert!(c.holds(UNITS - 2, 2) && !c.holds(UNITS - 2, 1));
        // Given back, it is held no more (a second `give` is refused).
        c.release(5, 7);
        c.first[0] &= !(1 << 5);
        assert!(!c.holds(5, 2) && c.holds(1, 4));
        assert_eq!((c.free, c.stale), (UNITS - 1 - 4 - 1 - 2, 2));
    }

    #[test]
    fn free_units_that_were_handed_out_are_stale_until_purged() {
        let mut c = fresh();
        // (Memory for the units, so that `purge` has something it may discard.)
        let l = Layout::from_size_align(8 * UNIT, UNIT).unwrap();
        // SAFETY: a nonzero size; freed below with the same layout.
        let memory = unsafe { System.alloc(l) };
        assert!(!memory.is_null());
        take(&mut c, 1, 4);
        take(&mut c, 5, 2);
        assert_eq!(c.stale, 0);
        c.release(1, 5);
        c.first[0] &= !(1 << 1);
        assert_eq!((c.free, c.stale), (UNITS - 3, 4));
        // Two of them are handed out again: no longer stale; dirty all the same.
        take(&mut c, 2, 2);
        assert_eq!(c.stale, 2);
        c.purge(memory as usize);
        assert_eq!(c.stale, 0);
        assert!(!bit(&c.dirty, 1) && bit(&c.dirty, 2) && bit(&c.dirty, 3) && !bit(&c.dirty, 4) && bit(&c.dirty, 5));
        // SAFETY: allocated above with this layout.
        unsafe { System.dealloc(memory, l) };
    }

    /// Nothing changes outside the bytes `discard` is given.  (The system rounds the length
    /// of a range up to whole pages: a range that ends inside a page, as a unit does where
    /// the pages are larger than one, would take what follows it in that page too.)
    #[test]
    fn nothing_is_discarded_past_the_range() {
        let l = Layout::from_size_align(2 * UNIT, UNIT).unwrap();
        // SAFETY: a nonzero size; freed below with the same layout.
        let memory = unsafe { System.alloc(l) };
        assert!(!memory.is_null());
        // SAFETY: inside the two units allocated above, which are this test's alone.
        unsafe {
            memory.write_bytes(0xa5, 2 * UNIT);
            let whole = |from: usize, to: usize| (from..to).all(|at| memory.add(at).read() == 0xa5);
            // Ranges that end, or start, inside a page (no page has 100 bytes).
            discard(memory, 100);
            assert!(whole(100, 2 * UNIT), "the bytes after a range that ends inside a page");
            discard(memory.add(UNIT - 100), 100);
            discard(memory.add(100), UNIT - 100);
            assert!(whole(0, 2 * UNIT), "a range that is not made of whole pages");
            // A unit: whatever became of what it held, the next one holds what it did.
            discard(memory, UNIT);
            assert!(whole(UNIT, 2 * UNIT), "the unit after the one discarded");
            // (And it is given back, where a unit is whole pages: it reads as zeros.)
            let given_back = (0..UNIT).all(|at| memory.add(at).read() == 0);
            assert_eq!(given_back, gives_units_back());
            System.dealloc(memory, l);
        }
    }

    /// What the first word of each unit of a run is given: its address and the run's number.
    fn fill(p: *mut u8, n: usize, tag: usize) {
        for at in (0..n * UNIT).step_by(UNIT) {
            // SAFETY: inside the run, which the caller holds.
            unsafe { p.add(at).cast::<usize>().write(p as usize + at + tag) };
        }
    }

    fn check(p: *mut u8, n: usize, tag: usize) {
        for at in (0..n * UNIT).step_by(UNIT) {
            // SAFETY: inside the run, which the caller holds and filled.
            assert_eq!(unsafe { p.add(at).cast::<usize>().read() }, p as usize + at + tag);
        }
    }

    #[test]
    fn runs_do_not_overlap_and_empty_chunks_go_back() {
        static POOL: Pool = Pool::new();
        let mut held: Vec<(*mut u8, usize, usize)> = Vec::new();
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut random = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % below as u64) as usize
        };
        let mut most = 0;
        for step in 0..4000 {
            if held.len() < 40 && random(3) != 0 {
                let (n, align) = if random(4) == 0 { (16, 16) } else { (1 + random(130), 1) };
                let p = POOL.take(n, align);
                assert!(!p.is_null());
                assert_eq!(p as usize % (align * UNIT), 0, "aligned");
                fill(p, n, step);
                held.push((p, n, step));
            } else if !held.is_empty() {
                let (p, n, tag) = held.swap_remove(random(held.len()));
                check(p, n, tag);
                if random(3) == 0 {
                    // (Shorter, or longer where there is room: the contents kept stay.)
                    let now = 1 + random(n + 8);
                    // SAFETY: a run of the pool, held; what is past `now` units is not used.
                    if unsafe { POOL.resize(p, n, now) } {
                        check(p, n.min(now), tag);
                        fill(p, now, tag);
                        held.push((p, now, tag));
                        continue;
                    }
                }
                // SAFETY: a run of the pool, given back once.
                unsafe { POOL.give(p, n) };
            }
            for &(p, n, tag) in &held {
                // (One word of each run: a run written over shows at once.)
                // SAFETY: inside a run held.
                assert_eq!(unsafe { p.cast::<usize>().read() }, p as usize + tag, "{n} units");
            }
            assert!(POOL.consistent(), "step {step}");
            most = most.max(POOL.held().0);
        }
        assert!(most >= 2, "more than one chunk was in use: {most}");
        for (p, n, tag) in held {
            check(p, n, tag);
            // SAFETY: as above.
            unsafe { POOL.give(p, n) };
        }
        assert!(POOL.consistent());
        // One chunk is kept; `trim` gives it back too.
        assert_eq!(POOL.held(), (1, 0, POOL.held().2));
        POOL.trim();
        assert_eq!(POOL.held(), (0, 0, 0));
        assert!(POOL.consistent());
    }

    #[test]
    fn a_run_grows_only_into_free_units() {
        static POOL: Pool = Pool::new();
        let a = POOL.take(4, 1);
        let b = POOL.take(4, 1);
        assert_eq!(b as usize, a as usize + 4 * UNIT, "first fit");
        // SAFETY (all below): runs of the pool, held, of the lengths given.
        unsafe {
            assert!(!POOL.resize(a, 4, 5), "the next unit is `b`'s");
            assert!(POOL.resize(a, 4, 2));
            assert!(POOL.resize(a, 2, 4), "its own units, free again");
            assert!(!POOL.resize(a, 4, 5));
            assert!(POOL.resize(b, 4, UNITS - 5), "to the end of the chunk");
            assert!(!POOL.resize(b, UNITS - 5, UNITS - 4), "not past it");
            assert!(POOL.consistent());
            POOL.give(a, 4);
            POOL.give(b, UNITS - 5);
        }
        assert_eq!(POOL.held().1, 0);
        POOL.trim();
        assert_eq!(POOL.held().0, 0);
    }

    #[test]
    fn what_is_freed_is_given_back_past_the_mark() {
        static POOL: Pool = Pool::new();
        // More units than `KEEP` in runs of 100 (five to a chunk), then freed but the first
        // of each chunk, which keeps the chunk: the free dirty units pass the mark, and are
        // purged.
        let n = 100;
        let runs: Vec<*mut u8> = (0..2 * KEEP / n + 2).map(|_| POOL.take(n, 1)).collect();
        assert!(runs.iter().all(|p| !p.is_null()));
        assert_eq!(POOL.held(), (runs.len().div_ceil(5), runs.len() * n, 0));
        let (mut most, mut purged) = (0, false);
        for (i, &p) in runs.iter().enumerate() {
            if i % 5 == 0 {
                continue;
            }
            let before = POOL.held().2;
            // SAFETY: a run of the pool, held.
            unsafe { POOL.give(p, n) };
            let (_, in_use, stale) = POOL.held();
            assert!(stale <= KEEP + in_use / 8, "{stale} of {in_use}");
            purged |= stale < before;
            most = most.max(stale);
        }
        assert!(purged && most > KEEP - n, "units are kept up to the mark: {most}");
        assert!(POOL.consistent());
        for &p in runs.iter().step_by(5) {
            // SAFETY: as above.
            unsafe { POOL.give(p, n) };
        }
        assert!(POOL.consistent());
        POOL.trim();
        assert_eq!(POOL.held(), (0, 0, 0));
    }
}
