//! The stack of a thread that verifies: how much of it is left, for what recurses to ask.
//!
//! The source is read, and terms, expressions and calls are walked, by functions that call
//! themselves as deep as the input makes them: a hundred thousand parentheses one inside
//! the other are that many frames of the parser.  A thread that runs out of stack cannot be
//! recovered: the process ends there, with no report (issue #273).  So the thread is asked
//! before that happens:
//!
//! * a thread that is started to verify says at its start what stack it was given
//!   ([`Thread`], [`known`]): the address of a local there, less that size, is where its
//!   stack ends, and a [`reserve`] above that is the address under which the stack is
//!   *low*;
//! * what recurses asks at each level whether the stack is low ([`low`]: the address of a
//!   local against that of the thread, one load and one compare), and says so in its
//!   result where it is (the parser: an error at the place that is nested too deep).
//!
//! A thread that did not say what stack it has (the caller of the library on a thread of
//! its own, a test) goes on as it always did: nothing is known of its stack, which is
//! never low.  A recursion that does not ask is not stopped either: the reserve is what
//! such recursions and the work that does not recurse have left once the stack is low, and
//! one of them that needs more than that still ends the process.

use std::cell::Cell;

thread_local! {
    /// The address under which the stack of this thread is low (0: nothing is known of
    /// the stack, which is then never low), and the bytes the thread was given for it.
    static STACK: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

/// What is kept of a stack of `size` bytes for what does not ask how much of it is left:
/// the recursions that do not, and the work under one that does.  A sixteenth of the stack
/// and at least 1 MiB (2 MiB of the 32 of a worker, 8 of 128 asked for with
/// `RUST_MIN_STACK`), but no more than half of a stack smaller than 2 MiB (which only a
/// test asks for).
pub(crate) fn reserve(size: usize) -> usize {
    (size / 16).max(1 << 20).min(size / 2)
}

/// The stack of this thread is known until the value is dropped: see [`known`].
pub(crate) struct Known {
    before: (usize, usize),
}

impl Drop for Known {
    fn drop(&mut self) {
        STACK.with(|f| f.set(self.before));
    }
}

/// This thread starts here, with a stack of `size` bytes: it is [`low`] when no more than
/// the [`reserve`] is left of them (until the value returned is dropped, when the thread is
/// one that says nothing of its stack again, or what it said before).
///
/// The stack is taken to end `size` bytes under a local of this call.  A little of it is
/// in use above that local (the start of the thread, what the system keeps at the top of
/// a stack), and the reserve is many times that.
#[inline(never)]
pub(crate) fn known(size: usize) -> Known {
    let top = 0u8;
    let top = std::hint::black_box(&raw const top) as usize;
    let floor = top.saturating_sub(size).saturating_add(reserve(size));
    Known {
        before: STACK.with(|f| f.replace((floor, size))),
    }
}

/// [`known`], for a thread that could not say its stack as it started (its caller started
/// it: the thread of the run, see `verify::main_thread`) and says it here, some calls
/// further down, which the reserve allows for.  Nothing if the thread has said it.
pub(crate) fn known_late(size: usize) -> Option<Known> {
    (STACK.with(|f| f.get()).0 == 0).then(|| known(size))
}

/// A thread to be started with a stack of a known size, which it says as it starts (see
/// [`known`]): what `verify::verification_thread` makes.
pub(crate) struct Thread {
    builder: std::thread::Builder,
    size: usize,
}

impl Thread {
    /// A thread named `name` with a stack of `size` bytes.
    pub(crate) fn new(name: String, size: usize) -> Thread {
        Thread {
            builder: std::thread::Builder::new().name(name).stack_size(size),
            size,
        }
    }

    /// The thread, to be started by a caller that cannot have it say its stack: nothing is
    /// known of the stack on it.
    pub(crate) fn builder(self) -> std::thread::Builder {
        self.builder
    }

    /// `std::thread::Builder::spawn_scoped`, on a thread whose stack is known.
    pub(crate) fn spawn_scoped<'scope, 'env, F, T>(
        self,
        scope: &'scope std::thread::Scope<'scope, 'env>,
        run: F,
    ) -> std::io::Result<std::thread::ScopedJoinHandle<'scope, T>>
    where
        F: FnOnce() -> T + Send + 'scope,
        T: Send + 'scope,
    {
        let size = self.size;
        self.builder.spawn_scoped(scope, move || {
            let _stack = known(size);
            run()
        })
    }
}

/// Whether the stack of this thread is nearly used up: no more than its [`reserve`] is
/// left under the caller's frame.  Never on a thread that did not say what stack it has.
#[inline(always)]
pub(crate) fn low() -> bool {
    let here = 0u8;
    (&raw const here as usize) < STACK.with(|f| f.get().0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recursion that asks at each level, more than 512 bytes a level: how deep it went
    /// when the stack was low.
    #[inline(never)]
    fn asks(level: usize, frame: &mut [u8; 512]) -> usize {
        if low() {
            return level + frame[0] as usize;
        }
        let mut next = [0u8; 512];
        asks(level + 1, std::hint::black_box(&mut next)) + frame[1] as usize
    }

    /// A thread that says nothing of its stack is never low, and one that has said it does
    /// not say it again.
    #[test]
    fn a_thread_that_says_nothing_is_never_low() {
        assert!(!low());
        // (And no longer once the value of `known` is dropped.)
        let stack = known(1 << 20);
        assert!(known_late(1 << 30).is_none(), "the thread has said what stack it has");
        drop(stack);
        assert!(!low());
        let late = known_late(1 << 30).expect("nothing is known now");
        assert!(!low(), "nearly all of what the thread says it has is left");
        drop(late);
    }

    /// The reserve: a sixteenth, at least 1 MiB, at most half.
    #[test]
    fn the_reserve_of_a_stack() {
        assert_eq!(reserve(32 << 20), 2 << 20);
        assert_eq!(reserve(128 << 20), 8 << 20);
        assert_eq!(reserve(8 << 20), 1 << 20);
        assert_eq!(reserve(1 << 20), 512 << 10);
    }

    /// On a thread started through `Thread` the stack is low when its reserve is what is
    /// left: a recursion that asks stops there, at the depth that the rest allows.
    #[test]
    fn a_recursion_that_asks_stops_at_the_reserve() {
        let levels = std::thread::scope(|s| {
            let thread = Thread::new("stack-test".into(), 1 << 20);
            let run = || asks(0, &mut [0; 512]);
            thread.spawn_scoped(s, run).unwrap().join().expect("it stops")
        });
        // (Half of 1 MiB at more than 512 bytes a level, and at no more than 1 KiB.)
        assert!(levels > 400 && levels < 1024, "{levels}");
    }
}
