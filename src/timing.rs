//! Phase timings on stderr when `CVERIF_TIMING` is set: where a run's wall time goes.

use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

static LAST: Mutex<Option<Instant>> = Mutex::new(None);

/// A common origin for every progress log in this process. The CLI
/// makes its first timing mark before loading the image, even when
/// timing reports are off. Reopening the log keeps the same origin.
pub(crate) fn run_start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CVERIF_TIMING").is_some())
}

/// The time since the previous mark (or since the first call) is attributed to `phase`.
pub fn mark(phase: &str) {
    run_start();
    if !enabled() {
        return;
    }
    let now = Instant::now();
    let mut last = LAST.lock().unwrap();
    if let Some(t) = *last {
        // (The memory in allocations now, and the most it was: 0 with an allocator that
        // does not count, see `mem::live_bytes`.)
        eprintln!(
            "timing: {:>8.3} s  {phase}  [{} MB allocated, {} MB at most]",
            (now - t).as_secs_f64(),
            crate::mem::live_bytes() >> 20,
            crate::mem::peak_bytes() >> 20
        );
    }
    *last = Some(now);
}

thread_local! {
    /// Set when a wall-clock deadline (`--time-limit`, `--timeout`, or a share of either) cut
    /// something short on this thread: a solver query that came back `Unknown`, or a check of
    /// `Ctx::check_deadline`.  Everything else a verdict rests on is a function of the inputs
    /// and the options (the work limit is counted, not timed); see [`clocked`].
    static CLOCK_STRUCK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A wall-clock deadline was reached on this thread (see `CLOCK_STRUCK`).
pub(crate) fn clock_struck() {
    CLOCK_STRUCK.with(|c| c.set(true));
}

/// Whether a deadline was reached on this thread so far, and a way to say it was not
/// after all (for what is done again from the start: see `verify::guarded`).
pub(crate) fn clock_state() -> bool {
    CLOCK_STRUCK.with(|c| c.get())
}

pub(crate) fn restore_clock(state: bool) {
    CLOCK_STRUCK.with(|c| c.set(state));
}

/// Whether `deadline` is reached.  What has no deadline is never cut, not by a stop either
/// (see [`droppable`]): a computation that is given none is one whose answer must not depend
/// on when or by whom it is made, since it is kept for the whole run (what the code of a
/// routine keeps, whether a routine divides: `verify::code_keeps`,
/// `verify::qualify::refuted_division`).
pub(crate) fn deadline_reached(deadline: Option<Instant>) -> bool {
    let reached = deadline.is_some_and(|d| fallen() || past(d));
    if reached {
        clock_struck();
    }
    reached
}

thread_local! {
    /// For tests (see [`fall_after_paths`]): how many more paths the function this thread
    /// verifies explores before its deadlines are taken as reached.  None: the clock says.
    static PATHS_LEFT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// For the tests of the executable (`CVERIF_CT_CUT_AFTER=name:k`, see `ct_pass` in
/// `verify::ct_hooks`): the deadlines of the function this thread verifies fall once it has
/// explored `paths` more paths to their end ([`path_explored`]), whatever the clock says.
/// From then on every deadline the function has is reached ([`deadline_reached`]), and so is
/// the one that no wait moves ([`wall_reached`]): what happens when the deadline of the run
/// comes at that moment, at a point that does not depend on the machine.  Until the value
/// returned is dropped, on whatever way out: the clock says again then.
pub(crate) fn fall_after_paths(paths: usize) -> Falling {
    PATHS_LEFT.with(|c| c.set(Some(paths)));
    Falling(())
}

/// See [`fall_after_paths`].
pub(crate) struct Falling(());

impl Falling {
    /// Whether the deadlines have fallen.
    pub(crate) fn fell(&self) -> bool {
        fallen()
    }
}

impl Drop for Falling {
    fn drop(&mut self) {
        PATHS_LEFT.with(|c| c.set(None));
    }
}

/// The function this thread verifies has explored one more path to its end (see
/// [`fall_after_paths`]).
pub(crate) fn path_explored() {
    PATHS_LEFT.with(|c| c.set(c.get().map(|left| left.saturating_sub(1))));
}

/// Whether the deadlines of the function this thread verifies have fallen for a test (see
/// [`fall_after_paths`]).
fn fallen() -> bool {
    PATHS_LEFT.with(|c| c.get()) == Some(0)
}

/// What stops work that nothing may come to need (see [`droppable`]): shared between the
/// thread that makes it and whoever is to have its result.
#[derive(Default)]
pub(crate) struct Stop {
    /// The result is asked for no longer.
    dropped: std::sync::atomic::AtomicBool,
    /// Something waits for the result: memory running short does not stop the work.
    needed: std::sync::atomic::AtomicBool,
    /// The work stopped because memory was short.
    short: std::sync::atomic::AtomicBool,
}

impl Stop {
    /// The result is asked for no longer: the work ends at its next look at the clock.
    pub(crate) fn stop(&self) {
        self.dropped.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether the work was stopped, by [`Stop::stop`] or by itself for memory.
    pub(crate) fn stopped(&self) -> bool {
        self.dropped.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether something waits for the result (`needed`), from now on.  While nothing
    /// does, the work is one that goes when memory runs short.
    pub(crate) fn need(&self, needed: bool) {
        self.needed.store(needed, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether the work stopped itself because memory was short.
    pub(crate) fn short(&self) -> bool {
        self.short.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn needed(&self) -> bool {
        self.needed.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether the work is to end where it looks at its clock now.  `short`: whether
    /// memory is short (asked only of work that goes then: nothing waits for it).
    fn stops(&self, short: impl FnOnce() -> bool) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if self.dropped.load(Relaxed) {
            return true;
        }
        if !self.needed.load(Relaxed) && short() {
            // (Said where its maker looks: the result of this work is the result of
            // nothing, as that of work another thread stopped.)
            self.short.store(true, Relaxed);
            self.dropped.store(true, Relaxed);
            return true;
        }
        false
    }
}

thread_local! {
    /// What stops the work of this thread, where it makes work that nothing may come to
    /// need (see [`droppable`]).
    static DROPPED: std::cell::RefCell<Option<std::sync::Arc<Stop>>> = const { std::cell::RefCell::new(None) };
}

/// Run `f`, the verification of a function whose result is used only if `stop` does not
/// say stopped by the time it ends (a check of constant time made ahead of its round, see
/// `verify::ct_ahead`): once it is stopped, every deadline the function has is reached
/// ([`deadline_reached`], [`past`], [`wall_reached`]), so the function ends where it next
/// looks at its clock, as one whose time is over, and the thread is free for work that is
/// asked for.  What it returns then is the result of a function the clock cut, which its
/// maker drops unread: nothing of it is kept.
///
/// Such work is stopped by whoever finds that its result is asked for no longer
/// ([`Stop::stop`]), and it stops by itself, where it looks at its clock, once the run is
/// short of memory (`mem::spare_stops`), unless something waits for its result by then
/// ([`Stop::need`]): what nothing may come to need goes first, before any function of the
/// run is asked to give its memory up (`mem::spare`).
///
/// What the function computes with no deadline runs to its end all the same
/// ([`deadline_reached`] of none): those are the answers that depend on the image alone and
/// that every later function of the run reads from a table.  A stop that cut one short
/// would leave a wrong answer there for the rest of the run.  They are bounded by their own
/// limits of steps, so the stop waits for little.
pub(crate) fn droppable<V>(stop: &std::sync::Arc<Stop>, f: impl FnOnce() -> V) -> V {
    /// (Taken back on whatever way out.)
    struct Outer(Option<std::sync::Arc<Stop>>);
    impl Drop for Outer {
        fn drop(&mut self) {
            DROPPED.with(|d| *d.borrow_mut() = self.0.take());
        }
    }
    let _outer = Outer(DROPPED.with(|d| d.borrow_mut().replace(stop.clone())));
    f()
}

/// Whether what this thread makes is to end now (see [`droppable`]): its result is asked
/// for no longer, or memory is short and nothing waits for it.
fn dropped() -> bool {
    DROPPED.with(|d| (d.borrow().as_ref()).is_some_and(|stop| stop.stops(crate::mem::spare_stops)))
}

/// The clock of the function a thread verifies: see [`function_clock`].
#[derive(Clone, Copy)]
struct Clock {
    /// How long the function has waited for what is not its own work (see [`waiting`]), and
    /// what else of its time is not counted (see [`give_back`]).
    waited: Duration,
    /// The deadline that no wait moves: the run's (`--timeout`), or the end of the part of
    /// the run the function belongs to.
    wall: Option<Instant>,
    /// Set when the function's first attempt starts: whether it had waited until the wall
    /// by then (see [`work_starts`]).
    late: Option<bool>,
}

thread_local! {
    /// The clock of the function this thread verifies; none where it verifies none.
    static CLOCK: std::cell::Cell<Option<Clock>> = const { std::cell::Cell::new(None) };
    // Actual waits since the last progress event on this worker. The
    // function clock can end before the event and also credits discarded work.
    static BLOCKED_TIME: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

/// The time limit of a function (`--time-limit`) counts the function's own work.  A thread
/// that verifies one also waits for what is not that work: for memory under a limit on the
/// run's memory (`mem::admit`), for its second turn after it was given up (`mem::second_turn`),
/// for a proof another thread is making (`qualify::DividerProof`).  Those waits depend on
/// what else the run does, and once took the whole limit of functions that had explored
/// nothing (issue #237).  They are not counted: a deadline made for the function is read as
/// that much later (see [`past`]).
///
/// This starts the clock of a function on this thread, until the value returned is dropped;
/// `wall` is the deadline the function has whatever it waits for.  Within a function's clock
/// (the function verified once more another way, a routine it rests on) the clock is the
/// same one: the waits of the parts are those of the whole.
pub(crate) fn function_clock(wall: Option<Instant>) -> FunctionClock {
    let outermost = CLOCK.with(|c| {
        if c.get().is_some() {
            return false;
        }
        c.set(Some(Clock {
            waited: Duration::ZERO,
            wall,
            late: None,
        }));
        true
    });
    FunctionClock { outermost }
}

/// See [`function_clock`].
pub(crate) struct FunctionClock {
    outermost: bool,
}

impl FunctionClock {
    /// Whether the function's first attempt was let start only once its wall was reached,
    /// after a wait: nothing of it was verified, and not for want of its own time.
    pub(crate) fn never_ran(&self) -> bool {
        self.outermost && CLOCK.with(|c| c.get()).is_some_and(|c| c.late == Some(true))
    }
}

impl Drop for FunctionClock {
    fn drop(&mut self) {
        if self.outermost {
            CLOCK.with(|c| c.set(None));
        }
    }
}

/// Run `wait`, which may block this thread on something that is not the work of the
/// function it verifies: the function's clock does not count the time it takes.  (Where it
/// did not block, nothing was waited for: what blocks sleeps for milliseconds.)
pub(crate) fn waiting<V>(wait: impl FnOnce() -> V) -> V {
    let start = Instant::now();
    let v = wait();
    let time = start.elapsed();
    if time >= BLOCKED {
        BLOCKED_TIME.with(|t| t.set(t.get().saturating_add(time)));
        add_waited(time);
    }
    v
}

/// The least time of a wait that blocked (see [`waiting`]).
const BLOCKED: Duration = Duration::from_millis(1);

/// Read and reset only the waits on this thread. Unlike the deadline
/// adjustment, this excludes time credited back for retrying a proof.
pub(crate) fn take_blocked_time() -> Duration {
    BLOCKED_TIME.with(|t| t.replace(Duration::ZERO))
}

fn add_waited(time: Duration) {
    CLOCK.with(|c| {
        if let Some(mut clock) = c.get() {
            clock.waited = clock.waited.saturating_add(time);
            c.set(Some(clock));
        }
    });
}

/// How long the function this thread verifies has waited so far (see [`waiting`]).
pub(crate) fn waited() -> Duration {
    CLOCK.with(|c| c.get()).map_or(Duration::ZERO, |c| c.waited)
}

/// An instant of a function's clock, for [`give_back`].
#[derive(Clone, Copy)]
pub(crate) struct Mark {
    at: Instant,
    waited: Duration,
}

pub(crate) fn mark_clock() -> Mark {
    Mark {
        at: Instant::now(),
        waited: waited(),
    }
}

/// Nothing since `mark` counts for the function's time limit: what is done again from the
/// start has the time it had then (a function's second turn, see `verify::guarded`).
pub(crate) fn give_back(mark: Mark) {
    CLOCK.with(|c| {
        if let Some(mut clock) = c.get() {
            clock.waited = clock.waited.max(mark.waited.saturating_add(mark.at.elapsed()));
            c.set(Some(clock));
        }
    });
}

/// An attempt of the function this thread verifies starts.  For the first one, whether the
/// function had waited until its wall by then is kept (see [`FunctionClock::never_ran`]).
pub(crate) fn work_starts() {
    CLOCK.with(|c| {
        if let Some(mut clock) = c.get().filter(|clock| clock.late.is_none()) {
            clock.late = Some(!clock.waited.is_zero() && clock.wall.is_some_and(|w| Instant::now() >= w));
            c.set(Some(clock));
        }
    });
}

/// Whether the deadline that no wait moves (see [`function_clock`]) is reached for the
/// function this thread verifies.
pub(crate) fn wall_reached() -> bool {
    dropped()
        || (CLOCK.with(|c| c.get()))
            .and_then(|c| c.wall)
            .is_some_and(|w| fallen() || Instant::now() >= w)
}

/// Until when a wait that is not counted (see [`waiting`]) lasts at most, for a function
/// whose deadline is `deadline`: for the time the function has left by its clock, and not
/// past its wall.  So a wait that nothing ends (for a proof whose maker waits for this
/// function) ends as it did when the waits were counted, and one that ends in time has
/// cost the function nothing.  (Without a clock: until the deadline.)
pub(crate) fn wait_end(deadline: Option<Instant>) -> Option<Instant> {
    let deadline = deadline?;
    Some(match CLOCK.with(|c| c.get()) {
        Some(clock) => {
            let moved = deadline.checked_add(clock.waited).unwrap_or(deadline);
            clock.wall.map_or(moved, |wall| moved.min(wall))
        }
        None => deadline,
    })
}

/// Whether `deadline`, a deadline of the function this thread verifies, has passed: read as
/// later by the time the function waited (see [`function_clock`]), but never later than its
/// wall.  (The usual case costs one look at the clock: nothing was waited for.)
pub(crate) fn past(deadline: Instant) -> bool {
    if dropped() {
        return true;
    }
    let now = Instant::now();
    if now < deadline {
        return false;
    }
    match CLOCK.with(|c| c.get()) {
        Some(clock) if !clock.waited.is_zero() => {
            clock.wall.is_some_and(|w| now >= w) || deadline.checked_add(clock.waited).is_some_and(|d| now >= d)
        }
        _ => true,
    }
}

/// How a result says which limit cut it short where that was not the function's own (see
/// [`shared_limit`]): the words that tell such a result from one the function's limit cut.
pub(crate) const SHARE: &str = "a share of the time left under --timeout";

/// A duration as a result gives it: tenths of a second below ten seconds.
fn seconds(d: Duration) -> String {
    if d < Duration::from_secs(10) {
        format!("{:.1} s", d.as_secs_f64())
    } else {
        format!("{} s", d.as_secs())
    }
}

/// The detail of an outcome the clock decided ([`time_limited`]), saying that the limit
/// reached was `share`, the function's share of the time the run had left, and not `own`,
/// its own time limit: the function was not given the time `--time-limit` names, and a run
/// with more time (or the same function alone) may end otherwise.  A detail that names
/// another limit of the run (memory, the run's deadline) is left as it is.
pub(crate) fn shared_limit(detail: &str, share: Duration, own: Duration) -> String {
    let what = format!("{SHARE}: {} of the {} of --time-limit", seconds(share), seconds(own));
    const DURING: &str = " (the time limit was reached during the analysis)";
    if detail.contains(SHARE) || detail.contains("not started") {
        detail.to_string()
    } else if let Some(rest) = detail.strip_prefix("time limit")
        && (rest.is_empty() || rest.starts_with(';'))
    {
        format!("time limit ({what}){rest}")
    } else if let Some(reason) = detail.strip_suffix(DURING) {
        format!("{reason} (the time limit was reached during the analysis, {what})")
    } else {
        detail.to_string()
    }
}

/// Run `f`, and say whether a wall-clock deadline was reached during it.  (Nested runs see
/// their own; the enclosing run also sees what struck in them.)
pub(crate) fn clocked<V>(f: impl FnOnce() -> V) -> (V, bool) {
    /// The enclosing run sees what it had seen again, whichever way `f` is left: by a
    /// panic too (a function given up, see `verify::caught_limit`), which then leaves
    /// what struck in `f` as well.
    struct Outer(bool);
    impl Drop for Outer {
        fn drop(&mut self) {
            if self.0 {
                clock_struck();
            }
        }
    }
    let outer = Outer(CLOCK_STRUCK.with(|c| c.replace(false)));
    let v = f();
    let struck = clock_state();
    drop(outer);
    (v, struck)
}

/// Whether the detail of an outcome says that the run decided it, not the function alone (a
/// wall-clock deadline, or memory that ran out: `mem::STOPPED`): the words [`time_limited`]
/// puts there.  Such an outcome may be another in the next run: no cache keeps it, and it
/// replaces no outcome that does not depend on the run.
pub(crate) fn of_the_run(detail: &str) -> bool {
    detail.contains("time limit")
}

/// The detail of an outcome that a wall-clock deadline may have decided, saying so (another
/// run, on a faster or less busy machine, may end otherwise; the cache does not keep such
/// outcomes): with `time limit` as the limit hit, first, for a `BOUNDED` one (whose detail
/// starts with the limit), and after the reason otherwise.  A detail that mentions the time
/// limit already is kept as it is.
pub(crate) fn time_limited(detail: &str, bounded: bool) -> String {
    if of_the_run(detail) {
        detail.to_string()
    } else if detail.is_empty() {
        "time limit".to_string()
    } else if bounded {
        format!("time limit; {detail}")
    } else {
        format!("{detail} (the time limit was reached during the analysis)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(3600);

    /// For a test, the deadlines of the function a thread verifies fall when it has explored
    /// a number of paths, and not before: the deadline it is asked about and its wall are
    /// reached from then on, and the clock is said to have struck, as when the time is over.
    /// Nothing falls where there is no deadline, nor once the test has taken it back.
    #[test]
    fn the_deadlines_of_a_function_fall_after_the_paths_a_test_gives_it() {
        let far = Some(Instant::now() + HOUR);
        let _clock = function_clock(far);
        let falling = fall_after_paths(2);
        let ((), struck) = clocked(|| {
            assert!(!deadline_reached(far) && !wall_reached());
            path_explored();
            assert!(!deadline_reached(far) && !wall_reached() && !falling.fell());
        });
        assert!(!struck);
        let ((), struck) = clocked(|| {
            path_explored();
            assert!(deadline_reached(far) && wall_reached() && falling.fell());
            assert!(!deadline_reached(None));
            path_explored();
            assert!(deadline_reached(far) && wall_reached());
        });
        assert!(struck);
        drop(falling);
        assert!(!deadline_reached(far) && !wall_reached());
        // (Paths explored with nothing asked count for nothing; fewer than asked: no fall.)
        path_explored();
        let falling = fall_after_paths(3);
        path_explored();
        path_explored();
        assert!(!deadline_reached(far) && !falling.fell());
        drop(falling);
        // (Taken back on whatever way out: also where what was verified unwinds.)
        let unwound = std::panic::catch_unwind(|| {
            let at_once = fall_after_paths(0);
            assert!(deadline_reached(Some(Instant::now() + HOUR)) && at_once.fell());
            std::panic::resume_unwind(Box::new(()));
        });
        assert!(unwound.is_err());
        assert!(!deadline_reached(far));
    }

    /// Work that nothing may come to need is stopped by whoever finds that its result is
    /// asked for no longer, and stops by itself when memory is short, unless something has
    /// come to wait for it by then.  Stopped so, it says so where its maker looks: its
    /// result is the result of nothing, and its maker knows that memory was why.
    #[test]
    fn work_nothing_needs_stops_when_memory_is_short_unless_it_is_needed_by_then() {
        use std::sync::Arc;
        let unasked = || -> bool { panic!("the memory is not looked at") };
        // Memory is not short: nothing stops but what was stopped.
        let work = Stop::default();
        assert!(!work.stops(|| false) && !work.stopped() && !work.short());
        work.stop();
        assert!(work.stops(unasked) && work.stopped() && !work.short());
        // Memory is short: it stops, is seen stopped, and says why.
        let work = Stop::default();
        assert!(work.stops(|| true) && work.stopped() && work.short());
        assert!(work.stops(unasked), "and stays so when memory is free again");
        // Not what something waits for.
        let work = Stop::default();
        work.need(true);
        assert!(!work.stops(unasked) && !work.stopped() && !work.short());
        work.stop();
        assert!(
            work.stops(unasked) && !work.short(),
            "stopped by its maker all the same"
        );
        // (No longer waited for, and memory is still short: it goes.)
        let work = Stop::default();
        work.need(true);
        work.need(false);
        assert!(work.stops(|| true) && work.short());

        // On a thread: the deadlines of the work are reached once it is stopped, and what
        // the thread does next is not that work any more, on whatever way out.
        let far = Some(Instant::now() + HOUR);
        let work = Arc::new(Stop::default());
        work.need(true);
        droppable(&work, || {
            assert!(!deadline_reached(far) && !wall_reached());
            work.stop();
            assert!(deadline_reached(far) && wall_reached());
            assert!(!deadline_reached(None), "what has no deadline is not cut");
        });
        assert!(!deadline_reached(far) && !wall_reached());
        let unwound = std::panic::catch_unwind(|| {
            let stopped = Arc::new(Stop::default());
            stopped.stop();
            droppable(&stopped, || std::panic::resume_unwind(Box::new(())));
        });
        assert!(unwound.is_err() && !wall_reached(), "taken back");
        restore_clock(false);
    }

    /// What a function waited for is not taken from its time limit: its deadline is read as
    /// that much later, and no more.  (No margin of the test depends on the machine: a wait
    /// of an hour is counted without being made, and a sleep only has to last at least as
    /// long as asked.)
    #[test]
    fn a_deadline_is_read_later_by_what_the_function_waited() {
        let _clock = function_clock(None);
        let deadline = Instant::now();
        assert!(past(deadline), "nothing waited for: the deadline is the deadline");
        assert!(deadline_reached(Some(deadline)));
        add_waited(HOUR);
        assert_eq!(waited(), HOUR);
        assert!(
            !past(deadline),
            "an hour of waiting is not an hour of the function's work"
        );
        assert!(!deadline_reached(Some(deadline)));
        assert!(!deadline_reached(None));
    }

    #[test]
    fn a_wait_gives_no_more_time_than_it_took() {
        let _clock = function_clock(None);
        let deadline = Instant::now();
        waiting(|| std::thread::sleep(Duration::from_millis(20)));
        let counted = waited();
        assert!(counted >= Duration::from_millis(20), "{counted:?}");
        // The function's own work since, longer than the wait was counted for.
        let work = Instant::now();
        while work.elapsed() <= counted {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(waited(), counted, "work is not waiting");
        assert!(
            past(deadline),
            "the deadline moved by the wait, not by the work after it"
        );
    }

    /// The deadline of the run is not a function's: no wait moves it.
    #[test]
    fn the_wall_stands_whatever_was_waited_for() {
        let wall = Instant::now();
        let _clock = function_clock(Some(wall));
        add_waited(HOUR);
        assert!(wall_reached());
        assert!(past(wall), "the run's deadline itself");
        assert!(past(wall - Duration::from_nanos(1)), "a function's deadline before it");
        drop(_clock);
        // A wall that is not reached leaves the function what it waited.
        let _clock = function_clock(Some(Instant::now() + HOUR));
        let deadline = Instant::now();
        add_waited(HOUR / 2);
        assert!(!wall_reached());
        assert!(!past(deadline));
    }

    /// Outside the verification of a function nothing is counted, and a deadline is the
    /// instant it names; a function verified within another has the clock of that one.
    #[test]
    fn the_clock_is_the_outermost_function_s() {
        assert_eq!(waited(), Duration::ZERO);
        waiting(|| std::thread::sleep(Duration::from_millis(2)));
        add_waited(HOUR);
        assert_eq!(waited(), Duration::ZERO, "no function: nothing to count");
        assert!(past(Instant::now()));
        assert!(!wall_reached());
        let far = Instant::now() + HOUR;
        assert_eq!(
            wait_end(Some(far)),
            Some(far),
            "without a clock a wait ends at the deadline"
        );
        assert_eq!(wait_end(None), None);
        {
            let outer = function_clock(None);
            assert_eq!(wait_end(Some(far)), Some(far), "nothing waited for yet");
            assert_eq!(wait_end(None), None);
            waiting(|| ());
            assert_eq!(waited(), Duration::ZERO, "what did not block is no wait");
            add_waited(HOUR);
            assert_eq!(wait_end(Some(far)), Some(far + HOUR), "the time the function has left");
            {
                let inner = function_clock(Some(Instant::now()));
                assert!(!inner.outermost);
                assert!(!wall_reached(), "the wall is the outer function's");
                add_waited(HOUR);
                assert!(!inner.never_ran());
            }
            assert_eq!(waited(), 2 * HOUR, "the waits of the parts are those of the whole");
            assert!(outer.outermost);
        }
        assert_eq!(waited(), Duration::ZERO, "the clock ends with its function");
        let wall = Instant::now();
        let _clock = function_clock(Some(wall));
        assert_eq!(wait_end(Some(far)), Some(wall), "not past the wall");
        assert_eq!(wait_end(Some(wall - HOUR)), Some(wall - HOUR));
    }

    /// What is done again from the start has its time again (a second turn).
    #[test]
    fn time_given_back_is_all_the_time_since_the_mark() {
        let _clock = function_clock(None);
        add_waited(HOUR);
        let mark = mark_clock();
        std::thread::sleep(Duration::from_millis(20));
        waiting(|| std::thread::sleep(Duration::from_millis(5)));
        give_back(mark);
        let since = waited() - HOUR;
        assert!(since >= Duration::from_millis(25), "{since:?}");
        assert!(since <= mark.at.elapsed(), "{since:?}");
    }

    /// A function whose first attempt starts once its wall is reached, after a wait, never
    /// ran; one that reached the wall by its own work, or without waiting, did.
    #[test]
    fn a_function_that_waited_until_the_wall_never_ran() {
        let waited_until_the_wall = |wall: Option<Instant>, wait: Duration| {
            let clock = function_clock(wall);
            assert!(!clock.never_ran(), "nothing started yet");
            add_waited(wait);
            work_starts();
            clock.never_ran()
        };
        let now = Instant::now();
        assert!(waited_until_the_wall(Some(now), HOUR));
        assert!(!waited_until_the_wall(Some(now), Duration::ZERO), "it did not wait");
        assert!(
            !waited_until_the_wall(Some(now + HOUR), HOUR),
            "the wall is not reached"
        );
        assert!(!waited_until_the_wall(None, HOUR), "no wall");
        // Only the first attempt counts: a later one that starts late follows work.
        let clock = function_clock(Some(Instant::now() + Duration::from_millis(20)));
        work_starts();
        add_waited(HOUR);
        std::thread::sleep(Duration::from_millis(25));
        work_starts();
        assert!(wall_reached());
        assert!(!clock.never_ran());
    }

    /// A result cut short by a share of the run's time says so, in the place of the limit,
    /// and stays one the run decided; results of other limits of the run are left alone.
    #[test]
    fn a_share_of_the_time_left_is_named_with_the_function_s_own_limit() {
        let (share, own) = (Duration::from_millis(18_314), Duration::from_secs(1800));
        let said = "a share of the time left under --timeout: 18 s of the 1800 s of --time-limit";
        let bounded = "time limit; 0 paths proved; induction not-attempted: time limit reached first";
        let shared = shared_limit(bounded, share, own);
        assert_eq!(
            shared,
            format!("time limit ({said}); 0 paths proved; induction not-attempted: time limit reached first")
        );
        assert!(of_the_run(&shared));
        assert_eq!(shared.split(';').next().unwrap().split(" (").next(), Some("time limit"));
        assert_eq!(shared_limit(&shared, share, own), shared, "said once");
        assert_eq!(shared_limit("time limit", share, own), format!("time limit ({said})"));
        let during = time_limited("the prover gave up", false);
        assert_eq!(
            shared_limit(&during, share, own),
            format!("the prover gave up (the time limit was reached during the analysis, {said})")
        );
        assert_eq!(
            shared_limit("time limit", Duration::from_millis(1_870), own),
            "time limit (a share of the time left under --timeout: 1.9 s of the 1800 s of --time-limit)"
        );
        for other in [
            crate::mem::STOPPED,
            crate::verify::NOT_STARTED,
            "time limits are not this one",
        ] {
            assert_eq!(shared_limit(other, share, own), other);
        }
    }

    /// What is made for a result that may be dropped sees every deadline reached once it
    /// is, on the thread that makes it and for as long as it makes it: no other thread,
    /// and nothing the thread does afterwards.
    #[test]
    fn work_that_is_dropped_sees_its_deadlines_reached() {
        use std::sync::Arc;
        let far = Instant::now() + Duration::from_secs(3600);
        let flag = Arc::new(Stop::default());
        let seen = droppable(&flag, || {
            let before = (
                past(far),
                deadline_reached(Some(far)),
                deadline_reached(None),
                wall_reached(),
            );
            flag.stop();
            // (Another thread makes something else.)
            let other = std::thread::scope(|s| s.spawn(|| past(far) || deadline_reached(None)).join().unwrap());
            let (after, struck) = clocked(|| {
                (
                    past(far),
                    deadline_reached(Some(far)),
                    deadline_reached(None),
                    wall_reached(),
                )
            });
            (before, other, after, struck)
        });
        assert_eq!(seen.0, (false, false, false, false));
        assert!(!seen.1);
        // (All the deadlines it has; what has none is not cut.)
        assert_eq!(seen.2, (true, true, false, true));
        // (It ends as what the clock cut: its maker sees that the clock struck.)
        assert!(seen.3);
        assert!(!past(far) && !deadline_reached(None) && !wall_reached(), "taken back");
        // (Nested: the outer one is back when the inner one ends.)
        let inner = Arc::new(Stop::default());
        let nested = droppable(&flag, || (droppable(&inner, || past(far)), past(far)));
        assert_eq!(nested, (false, true));
        restore_clock(false);
    }
}
