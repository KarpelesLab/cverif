//! Phase timings on stderr when `CVERIF_TIMING` is set: where a run's wall time goes.

use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::Instant;

static LAST: Mutex<Option<Instant>> = Mutex::new(None);

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CVERIF_TIMING").is_some())
}

/// The time since the previous mark (or since the first call) is attributed to `phase`.
pub fn mark(phase: &str) {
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

pub(crate) fn deadline_reached(deadline: Option<Instant>) -> bool {
    let reached = deadline.is_some_and(|d| Instant::now() >= d);
    if reached {
        clock_struck();
    }
    reached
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
