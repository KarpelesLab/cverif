//! The stack of a thread that verifies: how much of it is left, looked at by what recurses.
//!
//! Terms, expressions and calls are walked by functions that call themselves, as deep as
//! the input makes them: a chain of two hundred thousand additions is a term that deep, and
//! a walk over it needs a frame for each.  A thread that runs out of stack cannot be
//! recovered: the process ends there, with no report (issue #273).  So the thread is asked
//! before that happens:
//!
//! * a thread that is started to verify says at its start what stack it was given
//!   ([`Thread`], [`known`]): the address of a local there, less that size, is where its
//!   stack ends, and a [`reserve`] above that is the address under which the stack is
//!   *low*;
//! * what recurses looks at each call whether the stack is low ([`check`], [`low`]: the
//!   address of a local against that of the thread, one load and one compare);
//! * if it is, the verification gives up: [`check`] unwinds with [`Exhausted`], which
//!   `verify::caught_limit` turns into the result of the function being verified
//!   (INCONCLUSIVE, with [`Exhausted::detail`]), as it does for memory that ran out
//!   (`mem::Exhausted`), and as for memory the function is not tried another way by the
//!   worker that has it ([`job`], [`stopped`]).  What reads its input into a result of its
//!   own says so there instead ([`low`]; the parser: an error at the place that is nested
//!   too deep).
//!
//! [`check`] unwinds only where something catches it ([`caught`], which
//! `verify::caught_limit` sets around what it runs): a walk made for no function goes on
//! as it always did.  So does a thread that did not say what stack it has (the caller of
//! the library on a thread of its own, a test): nothing is known of its stack, which is
//! never low.  A walk that does not look is not stopped either: the reserve is what such
//! walks, the work that does not recurse and the unwinding itself have left once the stack
//! is low, and one of them that needs more than that still ends the process.

use std::cell::{Cell, RefCell};

thread_local! {
    /// The address under which the stack of this thread is low (0: nothing is known of
    /// the stack, which is then never low), and the bytes the thread was given for it.
    static STACK: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    /// The address under which [`check`] gives up: that of `STACK` while something
    /// catches it (see [`caught`]), and 0, under which no address is, the rest of the time.
    static GIVE_UP_UNDER: Cell<usize> = const { Cell::new(0) };
    /// The thread is in a job (see [`job`]), and what was said of the function given up for
    /// the stack in it, if it was.
    static JOB: RefCell<(bool, Option<String>)> = const { RefCell::new((false, None)) };
}

/// What is kept of a stack of `size` bytes for what does not look at it: the walks that
/// are not [`check`]ed, the work under a walk that does not recurse, and the unwinding of
/// a function given up.  A sixteenth of the stack and at least 1 MiB (2 MiB of the 32 of a
/// worker, 8 of 128 asked for with `RUST_MIN_STACK`), but no more than half of a stack
/// smaller than 2 MiB (which only a test asks for).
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

/// This thread starts here, with a stack of `size` bytes: what recurses on it gives up
/// when no more than the [`reserve`] is left of them (until the value returned is dropped,
/// when the thread is one that says nothing of its stack again, or what it said before).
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

/// What [`check`] unwinds with is caught until the value is dropped: see [`caught`].
pub(crate) struct Caught {
    before: usize,
}

impl Drop for Caught {
    fn drop(&mut self) {
        GIVE_UP_UNDER.with(|l| l.set(self.before));
    }
}

/// The caller catches what [`check`] unwinds with, until the value returned is dropped
/// (on every way out): on this thread a walk gives up from here on where its stack is low.
pub(crate) fn caught() -> Caught {
    Caught {
        before: GIVE_UP_UNDER.with(|l| l.replace(STACK.with(|f| f.get()).0)),
    }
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
/// (For a walk that says so in a result of its own; one that gives its function up calls
/// [`check`].)
#[inline(always)]
pub(crate) fn low() -> bool {
    let here = 0u8;
    (&raw const here as usize) < STACK.with(|f| f.get().0)
}

/// See [`job`].
pub(crate) struct Job {
    outermost: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        if self.outermost {
            JOB.with(|j| *j.borrow_mut() = (false, None));
        }
    }
}

/// A worker starts a job (the verification of one function, in every way it is tried, as
/// `mem::job`): until the value returned is dropped, once the function was given up for the
/// stack it is not tried further (see [`stopped`]).  (A job within one on the same thread
/// is part of it.)
pub(crate) fn job() -> Job {
    Job {
        outermost: JOB.with(|j| !std::mem::replace(&mut j.borrow_mut().0, true)),
    }
}

/// A run on this thread was given up for the stack, `detail` being what is said of it
/// (called by what caught it): the job the thread is in, if it is in one, is not tried
/// another way.
pub(crate) fn given_up(detail: &str) {
    JOB.with(|j| {
        let mut j = j.borrow_mut();
        if j.0 {
            j.1 = Some(detail.to_string());
        }
    });
}

/// Whether the function of the job this thread is in was given up for the stack in it, and
/// what was said of it then.  Another way to try it would be given the same stack, and
/// what it found would be the result of a function the run gave up: the result is the one
/// that says so, whichever way gave up, so that it says what the run can do about it.
pub(crate) fn stopped() -> Option<String> {
    JOB.with(|j| j.borrow().1.clone())
}

/// The payload of the panic that gives a function up for the stack (see [`check`]).
pub(crate) struct Exhausted {
    /// The bytes the thread was given for its stack.
    pub(crate) size: usize,
    /// The walk that looked: what it was doing, as [`check`] is told.
    pub(crate) walk: &'static str,
}

/// What every detail of a function given up for the stack starts with, and no other
/// detail has.
pub(crate) const LIMIT: &str = "stack limit";

impl Exhausted {
    /// The detail of a function given up for the stack.  (It names the time limit on
    /// purpose, as `mem::STOPPED` does: like a result the clock decided, this one is a fact
    /// about the run, which gave its threads that much stack, not about the function alone,
    /// and everything that sets such results apart looks for those words: no cache keeps
    /// it, and it replaces no result that does not depend on the run.)
    ///
    /// Nothing in it depends on the thread or on how far under the limit the walk was when
    /// it looked: the same function given up by the same walk reads the same, whatever
    /// thread had it.
    pub(crate) fn detail(&self) -> String {
        // (In MiB from 4 MiB on, which is every stack but those a test asks for.)
        let stack = match self.size >> 20 {
            0..4 => format!("{} KiB", self.size >> 10),
            mib => format!("{mib} MiB"),
        };
        format!(
            "{LIMIT}: the {stack} stack of the thread was nearly used up while {}, and this function's \
             verification was given up to go on with the others (a limit of this run, like the time limit: \
             another run, with a larger stack, may end otherwise; RUST_MIN_STACK sets the stack of a thread, \
             in bytes: more than {})",
            self.walk, self.size
        )
    }
}

/// What a walk that recurses calls at each level: if the stack is [`low`] and something
/// catches it ([`caught`]), the function being verified on this thread is given up (a
/// panic whose payload is [`Exhausted`]).  `walk` says what the walk does, for the result
/// ("following the calls of the source").
#[inline(always)]
pub(crate) fn check(walk: &'static str) {
    let here = 0u8;
    if (&raw const here as usize) < GIVE_UP_UNDER.with(|l| l.get()) {
        give_up(walk);
    }
}

#[cold]
#[inline(never)]
fn give_up(walk: &'static str) -> ! {
    let size = STACK.with(|f| f.get()).1;
    std::panic::panic_any(Exhausted { size, walk })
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

    /// A recursion that looks at each level, more than 512 bytes a level: the levels it
    /// went down.
    #[inline(never)]
    fn descend(levels: usize, frame: &mut [u8; 512]) -> usize {
        check("descending in a test");
        if levels == 0 {
            return frame[0] as usize;
        }
        let mut next = [0u8; 512];
        1 + descend(levels - 1, std::hint::black_box(&mut next)) + frame[1] as usize
    }

    /// On a thread that says nothing of its stack no walk gives up, caught or not.
    #[test]
    fn a_thread_that_says_nothing_gives_nothing_up() {
        assert_eq!(descend(64, &mut [0; 512]), 64);
        let catching = caught();
        assert_eq!(descend(64, &mut [0; 512]), 64);
        drop(catching);
    }

    /// A recursion far deeper than its thread's stack ends with `Exhausted`, not with the
    /// process: on a thread started through `Thread`, at every size.  (How deep it went
    /// before that: `a_walk_gives_up_only_where_it_is_caught`.)
    #[test]
    fn a_recursion_deeper_than_the_stack_gives_up() {
        for size in [256 << 10, 1 << 20, 4 << 20] {
            let ended = std::thread::scope(|s| {
                let thread = Thread::new("stack-test".into(), size);
                let run = || {
                    let _catching = caught();
                    descend(usize::MAX, &mut [0; 512])
                };
                thread.spawn_scoped(s, run).unwrap().join()
            });
            let payload = ended.expect_err("the recursion has no end");
            let exhausted = payload.downcast_ref::<Exhausted>().expect("the payload of `check`");
            assert_eq!(exhausted.size, size);
            let detail = exhausted.detail();
            let said = if size == 4 << 20 {
                "4 MiB"
            } else {
                &format!("{} KiB", size >> 10)
            };
            assert!(
                detail.starts_with(&format!("stack limit: the {said} stack of the thread ")),
                "{detail}"
            );
            assert!(detail.contains(" while descending in a test, and "), "{detail}");
            assert!(detail.ends_with(&format!("in bytes: more than {size})")), "{detail}");
            // (A result of the run, like one the clock decided: see `detail`.)
            assert!(crate::timing::of_the_run(&detail), "{detail}");
        }
    }

    /// A function given up for the stack stays given up for the job its thread is in, a
    /// job within it included, and no longer: not in the next job, and not on a thread that
    /// is in no job.
    #[test]
    fn a_function_given_up_is_not_tried_again_in_its_job() {
        assert_eq!(stopped(), None);
        given_up("in no job");
        assert_eq!(stopped(), None);
        let outer = job();
        assert_eq!(stopped(), None);
        let inner = job();
        given_up("in a job");
        drop(inner);
        assert_eq!(stopped().as_deref(), Some("in a job"));
        drop(outer);
        assert_eq!(stopped(), None);
        let next = job();
        assert_eq!(stopped(), None);
        drop(next);
    }

    /// A recursion that fits is not disturbed, where something catches and where nothing
    /// does.
    #[test]
    fn a_recursion_that_fits_goes_on() {
        let sum = std::thread::scope(|s| {
            let thread = Thread::new("stack-test".into(), 4 << 20);
            let run = || {
                let shallow = descend(1000, &mut [0; 512]);
                let _catching = caught();
                shallow + descend(1000, &mut [0; 512])
            };
            thread.spawn_scoped(s, run).unwrap().join().unwrap()
        });
        assert_eq!(sum, 2000);
    }

    /// `check` gives up only where something catches it, and no longer once that is over:
    /// where nothing catches, a recursion that looks goes on until it asks and is told
    /// that the stack is low, as deep as one that only asks.
    #[test]
    fn a_walk_gives_up_only_where_it_is_caught() {
        let levels = std::thread::scope(|s| {
            let thread = Thread::new("stack-test".into(), 1 << 20);
            let run = || {
                #[inline(never)]
                fn checks(level: usize, frame: &mut [u8; 512]) -> usize {
                    check("descending in a test");
                    if low() {
                        return level + frame[0] as usize;
                    }
                    let mut next = [0u8; 512];
                    checks(level + 1, std::hint::black_box(&mut next)) + frame[1] as usize
                }
                let inner = std::panic::catch_unwind(|| {
                    let _catching = caught();
                    drop(caught());
                    descend(usize::MAX, &mut [0; 512])
                });
                assert!(inner.is_err_and(|payload| payload.is::<Exhausted>()));
                checks(0, &mut [0; 512])
            };
            thread
                .spawn_scoped(s, run)
                .unwrap()
                .join()
                .expect("nothing gives up here")
        });
        // (Half of 1 MiB at more than 512 bytes a level, and at no more than 1 KiB.)
        assert!(levels > 400 && levels < 1024, "{levels}");
    }
}
