//! The progress log (`Options::progress`, `--progress`): one line of JSON per function as
//! its verification starts and as it ends, written at once, so that a run that is stopped
//! (killed for its memory, interrupted, out of time) leaves what it established behind, and
//! shows which functions were still being verified.
//!
//! The lines are in the order the functions start and end, which depends on the threads:
//! the final report (`--json`, the text report) is the deterministic statement of the
//! results.  A function's line is its result as its own verification gave it; what the run
//! does once every function is done (other readings of the source, the library's contracts,
//! an internal function verified again as its callers call it) may still change it in the
//! final report.
//!
//! Every `start`, `done` and `round` records `elapsed_ms` on one monotonic
//! clock across workers and placements (#267). The `end` marker stays
//! exactly the same so that readers can still split placements on it.
//!
//! A function's lines name the worker thread that verifies it (`"worker"`), which is the
//! name a failure of that thread is reported under: a run that a stack overflow ends says
//! which thread overflowed, and the function that thread was at is the one whose start line
//! names it and has no end (#236).  Lines that no worker at work on the function writes (a
//! result taken from the cache, a function settled as the callee of another) name none.
//!
//! Every result of the functions and of their copies has its two lines before the `end` of
//! its round, also one that no worker verified as a function: see [`Progress::settled`]
//! (#237).
//!
//! Trials of ambiguous symbols and clone interfaces precede verification.
//! Rechecking callers can also change a private function's result. Each
//! has a separate phase so a successful trial still leaves the final
//! result's lines to be written (#309, #267).
//!
//! The checks of constant time that are made once the functions are verified (the rounds of
//! `ct_hooks::ct_pass`: a function checked for the secrets its callers give it) have two
//! lines each as well, as they start and end, which say so (`"phase":"ct"`, with the round
//! the check is of): a round ends with its slowest check, and nothing else told which one
//! that was (#267).  They are lines of their own, beside those of the results: a check is
//! not a result (the same function may be checked in several rounds, and a check may be
//! made that no round uses), so they count for nothing in what [`Progress::settled`] writes.
//! A check started before its round (`ct_ahead`) says so (`"ahead":true`), and one that was
//! stopped because no round came to need it ends `dropped`.  Each round has a line as it
//! starts, with how many checks it has to make ([`Progress::round`]).

use super::{FuncOutcome, FuncReport};
use std::collections::HashSet;
use std::io::Write;
use std::sync::Mutex;

/// Where the progress log goes, if anywhere.
pub(super) struct Progress(Option<Mutex<Log>>);

/// A log that is written.
struct Log {
    out: Box<dyn Write + Send>,
    /// The functions and copies that have a `done` line, by name and address.
    done: HashSet<(String, u32)>,
}

impl Progress {
    /// The log at `path` (`-`: the standard error), appended to (a run that verifies more
    /// than once, as discovery does, keeps every round); none if `path` is none.  A file that
    /// cannot be opened is a warning, not a reason not to verify.
    pub(super) fn open(path: Option<&std::path::Path>) -> Progress {
        let Some(path) = path else { return Progress(None) };
        let out: Box<dyn Write + Send> = if path.as_os_str() == "-" {
            Box::new(std::io::stderr())
        } else {
            match std::fs::OpenOptions::new().create(true).append(true).open(path) {
                Ok(f) => Box::new(f),
                Err(e) => {
                    eprintln!("cverif: warning: progress log {}: {e}; not written", path.display());
                    return Progress(None);
                }
            }
        };
        Progress::to(out)
    }

    /// The log written to `out`.
    fn to(out: Box<dyn Write + Send>) -> Progress {
        Progress(Some(Mutex::new(Log {
            out,
            done: HashSet::new(),
        })))
    }

    /// Whether the log is written at all.
    pub(super) fn on(&self) -> bool {
        self.0.is_some()
    }

    /// Finish the event under the log lock. Sampling the clock here
    /// keeps timestamps in file order even when several workers finish
    /// at once. Prepare the other fields before taking the lock.
    fn event(&self, mut text: String, worker: Option<&str>, done: Option<(&str, u32)>) {
        use std::fmt::Write as _;
        let worker = by(worker);
        // Leave room for the field, up to 23 digits of milliseconds,
        // and the closing brace and newline before taking the lock.
        text.reserve(40 + worker.len());
        self.line(
            || {
                let elapsed_ms = crate::timing::run_start().elapsed().as_millis();
                writeln!(text, ",\"elapsed_ms\":{elapsed_ms}{worker}}}").unwrap();
                text
            },
            done,
        );
    }

    /// Write one line, whole, at once (the file is not buffered: the line is in it when this
    /// returns, whatever becomes of the process after that).  With `done`, it is the `done`
    /// line of that function or copy.
    fn line(&self, text: impl FnOnce() -> String, done: Option<(&str, u32)>) {
        if let Some(log) = &self.0 {
            // (A thread that panicked while writing left a line at worst cut short.)
            let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
            let _ = log.out.write_all(text().as_bytes());
            let _ = log.out.flush();
            if let Some((name, addr)) = done {
                log.done.insert((name.to_string(), addr));
            }
        }
    }

    /// The verification worker this thread is, by the name a panic or a stack overflow on it
    /// is reported under (`cverif-worker-N`, see `WORKER`): what the lines of the work it does
    /// name.  None on any other thread, and when no log is written.
    pub(super) fn worker(&self) -> Option<String> {
        let thread = std::thread::current();
        (thread.name())
            .filter(|name| self.on() && name.starts_with(super::WORKER))
            .map(str::to_string)
    }

    /// The verification of `name` at `addr` starts, on `worker` (see [`Progress::worker`]);
    /// on none where the line is not written by the thread that goes on to verify it.
    pub(super) fn start(&self, name: &str, addr: u32, worker: Option<&str>) {
        self.start_of(name, addr, Phase::Function, worker);
    }

    /// A check of constant time starts on `worker`: `name` at `addr`, for the secrets it is
    /// given, as `check` says (see [`Check`]).
    pub(super) fn check_start(&self, name: &str, addr: u32, check: Check, worker: Option<&str>) {
        self.start_of(name, addr, Phase::Ct(check), worker);
    }

    /// Record a trial without settling the function at this address.
    pub(super) fn trial(&self, phase: Phase, name: &str, addr: u32, run: impl FnOnce() -> FuncOutcome) -> FuncOutcome {
        if !self.on() {
            return run();
        }
        let worker = self.worker();
        self.start_of(name, addr, phase, worker.as_deref());
        let o = run();
        self.done_of(&o.report, phase, worker.as_deref());
        o
    }

    /// A runtime check in the first queue. Even when the deadline leaves no
    /// time for it, close the worker's start line. Later checks run after `end`.
    pub(super) fn runtime(
        &self,
        symbol: &crate::image::Symbol,
        timing: bool,
        run: impl FnOnce() -> Option<FuncOutcome>,
    ) -> Option<FuncOutcome> {
        if !self.on() {
            return run();
        }
        let worker = self.worker();
        let phase = Phase::Runtime { timing };
        self.start_of(&symbol.name, symbol.addr, phase, worker.as_deref());
        let outcome = run();
        self.finish(
            &symbol.name,
            symbol.addr,
            outcome.as_ref().map(|o| &o.report),
            phase,
            worker.as_deref(),
        );
        outcome
    }

    fn start_of(&self, name: &str, addr: u32, phase: Phase, worker: Option<&str>) {
        if self.on() {
            // (What the `done` line says the function held is of this thread from here.)
            crate::mem::most_from_here();
            crate::timing::take_blocked_time();
            let text = format!(
                "{{\"event\":\"start\",\"name\":{},\"address\":{addr}{}{}{}",
                crate::explain::json_str(name),
                phase.fields(),
                worker.map_or_else(String::new, |_| memory_slots()),
                memory()
            );
            self.event(text, worker, None);
        }
    }

    /// The verification of a function ended with `r`, on `worker`: the one its `start` line
    /// names.
    pub(super) fn done(&self, r: &FuncReport, worker: Option<&str>) {
        self.done_of(r, Phase::Function, worker);
    }

    /// The check of constant time whose `start` line says `check` ended with `r`, on
    /// `worker`.  It is no `done` line of the function or copy: see the module's description.
    pub(super) fn check_done(&self, r: &FuncReport, check: Check, worker: Option<&str>) {
        self.done_of(r, Phase::Ct(check), worker);
    }

    /// A round of the checks of constant time starts (`"event":"round"`): its number, as on
    /// the lines of its checks, how many checks it has to make, and how long the slowest of
    /// them took the last time its function was verified or checked. Only look up
    /// those times when the log is on.
    pub(super) fn round(&self, round: usize, checks: usize, expected_ms: impl FnOnce() -> u64) {
        if self.on() {
            let expected_ms = expected_ms();
            let text = format!(
                "{{\"event\":\"round\",\"phase\":\"ct\",\"round\":{round},\"checks\":{checks},\"expected_ms\":{expected_ms}{}",
                memory_slots()
            );
            self.event(text, None, None);
        }
    }

    fn done_of(&self, r: &FuncReport, phase: Phase, worker: Option<&str>) {
        self.finish(&r.name, r.addr, Some(r), phase, worker);
    }

    fn finish(&self, name: &str, addr: u32, report: Option<&FuncReport>, phase: Phase, worker: Option<&str>) {
        if self.on() {
            let (status, detail) = match report {
                // A stopped check's report holds only what it had found when told to stop.
                Some(_) if matches!(phase, Phase::Ct(c) if c.dropped) => ("dropped".to_string(), DROPPED),
                Some(r) => (r.status.label().to_lowercase(), r.status.detail()),
                None => ("skipped".to_string(), "no result from early runtime check"),
            };
            let (work, ms, cached) = report.map_or((0, 0, false), |r| (r.work, r.millis, r.cached));
            let text = format!(
                "{{\"event\":\"done\",\"name\":{},\"address\":{addr},\"status\":{},\"detail\":{},\"work\":{work},\"ms\":{ms},\"cached\":{cached}{}{}{}",
                crate::explain::json_str(name),
                crate::explain::json_str(&status),
                crate::explain::json_str(detail),
                phase.fields(),
                held(worker),
                memory()
            );
            self.event(text, worker, matches!(phase, Phase::Function).then_some((name, addr)));
        }
    }

    /// `r` is a result of the run that no worker verified as a function: a check made for a
    /// caller that gives the function secrets settled it (the further copy of such a callee,
    /// or a callee that `--only` leaves out of the functions of the run), or it costs
    /// nothing to have (a routine of an assembly file, compared with its text).  It has its
    /// two lines here, which name no worker, unless the log has its `done` line already: a
    /// result has its lines once, and every result has them before the round's `end`, so
    /// that the `done` lines of a round are at least as many as its results (#237).
    pub(super) fn settled(&self, r: &FuncReport) {
        let Some(log) = &self.0 else { return };
        let has = |log: &Log| log.done.contains(&(r.name.to_string(), r.addr));
        if !has(&log.lock().unwrap_or_else(|e| e.into_inner())) {
            self.start(&r.name, r.addr, None);
            self.done(r, None);
        }
    }

    /// Every function was verified; what remains (other readings, contracts) is done on the
    /// results as a whole.
    pub(super) fn end(&self) {
        self.line(|| "{\"event\":\"end\"}\n".to_string(), None);
    }
}

/// What the two lines of a check of constant time say of it (see `ct_hooks::ct_pass`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Check {
    /// The round of checks it is of, as the phase timings number them (`CVERIF_TIMING`).
    /// For a check made ahead: the round it was expected to be of when it started.
    pub(super) round: usize,
    /// Started before its round, while an earlier one was still in progress.
    pub(super) ahead: bool,
    /// On the `done` line of a check made ahead: it was stopped, no round having come to
    /// need it as it was started, and has no result.
    pub(super) dropped: bool,
}

/// The detail of the `done` line of a check that was stopped (see [`Check::dropped`]).
const DROPPED: &str = "made ahead of its round, which did not come to need it";

/// Only ordinary function results contribute to `Log::done`.
#[derive(Clone, Copy)]
pub(super) enum Phase {
    Function,
    Resolve,
    Clone,
    Caller,
    Runtime { timing: bool },
    Ct(Check),
}

impl Phase {
    fn fields(self) -> String {
        match self {
            Self::Function => String::new(),
            Self::Resolve => r#","phase":"resolve""#.into(),
            Self::Clone => r#","phase":"clone""#.into(),
            Self::Caller => r#","phase":"caller""#.into(),
            Self::Runtime { timing: false } => r#","phase":"runtime""#.into(),
            Self::Runtime { timing: true } => r#","phase":"runtime","timing":true"#.into(),
            Self::Ct(c) => {
                let ahead = if c.ahead { ",\"ahead\":true" } else { "" };
                format!(",\"phase\":\"ct\",\"round\":{}{ahead}", c.round)
            }
        }
    }
}

/// On the `done` line of a function that `worker` verified: the most memory its verification
/// held (bytes; see `mem::most_held`: on this thread since the function's `start` line,
/// which the same thread wrote), so that the functions a run's memory goes to can be found
/// in its log (#256).  Nothing where no worker verified it; 0 where the process does not
/// count its allocations (another allocator than `mem::Reserve`).
fn held(worker: Option<&str>) -> String {
    use std::fmt::Write as _;
    let Some(_) = worker else { return String::new() };
    let mut fields = format!(",\"held\":{}", crate::mem::most_held());
    let waited = crate::timing::take_blocked_time().as_millis();
    if waited > 0 {
        write!(fields, ",\"wait_ms\":{waited}").unwrap();
    }
    fields
}

/// Memory can limit concurrency well before the watch marks the run
/// short of memory. Sample the same estimate used for new work (#267).
/// This is the total allowed at this point, including active workers.
fn memory_slots() -> String {
    match crate::mem::parallel_capacity() {
        usize::MAX => String::new(),
        n => format!(",\"memory_slots\":{n}"),
    }
}

/// On a line written while the run is short of memory under a limit (the memory in use is
/// above the limit's first mark, see `mem::set_limit`): the limit, the memory in use and
/// the bytes allocated, and what the verification of each function in progress holds, the
/// largest first.  What is allocated and held by none of them is the difference (#256: a
/// run that the system ends for its memory leaves in its log what held it).  Nothing
/// otherwise.
fn memory() -> String {
    if !crate::mem::short() {
        return String::new();
    }
    let functions: Vec<String> = (crate::mem::held_by_functions().iter())
        .map(|(name, held)| format!("{{\"name\":{},\"held\":{held}}}", crate::explain::json_str(name)))
        .collect();
    // (What is in use is no less than what is allocated: read in that order.)
    let allocated = crate::mem::live_bytes();
    format!(
        ",\"memory\":{{\"limit\":{},\"in_use\":{},\"allocated\":{allocated},\"in_progress\":[{}]}}",
        crate::mem::limit(),
        crate::mem::in_use().max(allocated),
        functions.join(",")
    )
}

/// The last field of a line about work that `worker` does: its name, for the function a
/// thread was verifying when it failed to be found from the name the failure is reported
/// under.  Nothing where no worker does the work (the fields before it are those the lines
/// always had, then what a line says of memory and elapsed time).
fn by(worker: Option<&str>) -> String {
    worker.map_or_else(String::new, |w| format!(",\"worker\":{}", crate::explain::json_str(w)))
}

#[cfg(test)]
mod tests {
    use super::super::{Status, assembly_report, run_jobs, run_jobs_with};
    use super::Progress;
    use std::sync::{Arc, Mutex};

    /// A log kept in memory.
    #[derive(Clone, Default)]
    struct Kept(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Kept {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Kept {
        /// Check the timestamps and remove just that variable field
        /// so that the rest of each line can be compared exactly.
        fn without_times(&self) -> String {
            let text = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
            let mut previous = 0;
            let mut out = String::new();
            for line in text.lines() {
                if line == r#"{"event":"end"}"# {
                    out.push_str(line);
                } else {
                    let (head, tail) = line.rsplit_once(",\"elapsed_ms\":").expect("missing timestamp");
                    let (ms, rest) = tail.split_at(tail.find([',', '}']).unwrap());
                    let elapsed = ms.parse::<u64>().unwrap();
                    assert!(elapsed >= previous, "{text}");
                    previous = elapsed;
                    out.push_str(head);
                    out.push_str(rest);
                }
                out.push('\n');
            }
            out
        }
    }

    /// The worker a line names is the thread that writes it, under the name of that thread
    /// (which is what a panic or a stack overflow there is reported under), and only a thread
    /// of a pool that verifies functions is one: not the thread that runs the pool, not a
    /// thread of the pool that works beside it, whose numbers are the same (#236).
    #[test]
    fn the_worker_of_a_line_is_the_thread_of_a_pool_of_functions() {
        let kept = Kept::default();
        let log = Progress::to(Box::new(kept.clone()));
        let thread = || std::thread::current().name().map(str::to_string);
        assert_eq!(log.worker(), None, "on {:?}", thread());
        let seen = run_jobs(&[0, 1, 2, 3, 4, 5], 2, |_| (log.worker(), thread()));
        assert_eq!(seen.len(), 6);
        for (worker, thread) in &seen {
            assert_eq!(worker, thread);
            let number = worker.as_deref().and_then(|w| w.strip_prefix("cverif-worker-"));
            assert!(matches!(number, Some("1" | "2")), "{worker:?}");
        }
        let beside = run_jobs_with(&[0], 1, false, |_| (log.worker(), thread()));
        assert_eq!(beside, [(None, Some("cverif-library-1".to_string()))]);
        // (Without a log nothing is asked of the thread.)
        assert_eq!(run_jobs(&[0], 1, |_| Progress(None).worker()), [None]);

        // The field is the last of its line, after those the lines always had and what the
        // function held (nothing here: no function was verified), and both are left out
        // where no worker does the work.
        let report = assembly_report(&Default::default(), "f", 16, Status::Proved, &[]).report;
        log.start("f", 16, Some("cverif-worker-2"));
        log.done(&report, Some("cverif-worker-2"));
        log.start("f", 16, None);
        log.done(&report, None);
        log.end();
        let text = kept.without_times();
        let done =
            r#"{"event":"done","name":"f","address":16,"status":"proved","detail":"","work":0,"ms":0,"cached":false"#;
        let lines = [
            r#"{"event":"start","name":"f","address":16,"worker":"cverif-worker-2"}"#.to_string(),
            format!(r#"{done},"held":0,"worker":"cverif-worker-2"}}"#),
            r#"{"event":"start","name":"f","address":16}"#.to_string(),
            format!("{done}}}"),
            r#"{"event":"end"}"#.to_string(),
        ];
        assert_eq!(text.lines().collect::<Vec<_>>(), lines);
    }

    #[test]
    fn a_round_without_a_progress_log_skips_the_estimate() {
        Progress(None).round(3, 2, || panic!("looking up times without a log"));
    }

    #[test]
    fn a_trial_does_not_settle_a_result_at_the_same_address() {
        let kept = Kept::default();
        let log = Progress::to(Box::new(kept.clone()));
        let r = log
            .trial(super::Phase::Resolve, "advance", 64, || {
                assembly_report(&Default::default(), "advance", 64, Status::Proved, &[])
            })
            .report;
        log.settled(&r);
        log.settled(&r);
        log.end();
        let text = kept.without_times();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 5, "{text}");
        assert_eq!(
            lines[0],
            r#"{"event":"start","name":"advance","address":64,"phase":"resolve"}"#
        );
        assert!(lines[1].ends_with(r#","phase":"resolve"}"#), "{text}");
        assert_eq!(lines[2], r#"{"event":"start","name":"advance","address":64}"#);
        assert_eq!(lines[3], lines[1].replace(r#","phase":"resolve""#, ""));
        assert_eq!(lines[4], r#"{"event":"end"}"#);
    }

    /// A result that no worker verified has its two lines once, without a worker: not again
    /// where the log has its `done` line, whoever wrote it.  The same name at another address
    /// is another result (a further copy of the function), and has its own (#237).
    /// The two lines of a check of constant time say that it is one, and its round, after
    /// the fields the lines of a function have and before what they say of memory and of
    /// the worker; one made ahead says so, and one that was stopped has no result.  They
    /// are not the lines of the result: the function still gets those.
    #[test]
    fn the_lines_of_a_check_of_constant_time_are_beside_those_of_the_result() {
        use super::Check;
        let kept = Kept::default();
        let log = Progress::to(Box::new(kept.clone()));
        let r = assembly_report(&Default::default(), "f", 0x40, Status::Proved, &[]).report;
        let check = Check {
            round: 3,
            ahead: false,
            dropped: false,
        };
        log.round(3, 2, || 1500);
        log.check_start("f", 0x40, check, Some("cverif-worker-2"));
        log.check_done(&r, check, Some("cverif-worker-2"));
        let ahead = Check { ahead: true, ..check };
        log.check_start("f", 0x40, ahead, Some("cverif-ahead-1"));
        let dropped = Check { dropped: true, ..ahead };
        log.check_done(&r, dropped, Some("cverif-ahead-1"));
        log.settled(&r);
        let text = kept.without_times();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0],
            r#"{"event":"round","phase":"ct","round":3,"checks":2,"expected_ms":1500}"#
        );
        assert_eq!(
            lines[1],
            r#"{"event":"start","name":"f","address":64,"phase":"ct","round":3,"worker":"cverif-worker-2"}"#
        );
        let done = r#"{"event":"done","name":"f","address":64,"status":"proved","detail":"","work":0,"ms":0,"cached":false,"phase":"ct","round":3,"held":"#;
        assert!(lines[2].starts_with(done), "{}", lines[2]);
        assert!(lines[2].ends_with(r#","worker":"cverif-worker-2"}"#), "{}", lines[2]);
        assert_eq!(
            lines[3],
            r#"{"event":"start","name":"f","address":64,"phase":"ct","round":3,"ahead":true,"worker":"cverif-ahead-1"}"#
        );
        let stopped = r#"{"event":"done","name":"f","address":64,"status":"dropped","detail":"made ahead of its round, which did not come to need it","work":0,"ms":0,"cached":false,"phase":"ct","round":3,"ahead":true,"held":"#;
        assert!(lines[4].starts_with(stopped), "{}", lines[4]);
        // The result has its own two lines, which name no worker: no check wrote them.
        assert_eq!(lines[5], r#"{"event":"start","name":"f","address":64}"#);
        assert!(lines[6].starts_with(r#"{"event":"done","name":"f","address":64,"status":"proved""#));
        assert!(!lines[6].contains("phase"), "{}", lines[6]);
        assert_eq!(lines.len(), 7, "{text}");
    }

    #[test]
    fn a_result_that_no_worker_verified_has_its_lines_once() {
        let kept = Kept::default();
        let log = Progress::to(Box::new(kept.clone()));
        let report =
            |name: &str, addr: u32| assembly_report(&Default::default(), name, addr, Status::Proved, &[]).report;
        log.settled(&report("f", 16));
        log.settled(&report("f", 16));
        log.start("g", 32, Some("cverif-worker-1"));
        log.done(&report("g", 32), Some("cverif-worker-1"));
        log.settled(&report("g", 32));
        log.settled(&report("g", 48));
        log.settled(&report("f", 16));
        // (Without a log there is nothing to write, or to remember.)
        Progress(None).settled(&report("f", 16));
        log.end();
        let text = kept.without_times();
        let done = |name: &str, addr: u32, by: &str| {
            format!(
                r#"{{"event":"done","name":"{name}","address":{addr},"status":"proved","detail":"","work":0,"ms":0,"cached":false{by}}}"#
            )
        };
        let lines = [
            r#"{"event":"start","name":"f","address":16}"#.to_string(),
            done("f", 16, ""),
            r#"{"event":"start","name":"g","address":32,"worker":"cverif-worker-1"}"#.to_string(),
            done("g", 32, r#","held":0,"worker":"cverif-worker-1""#),
            r#"{"event":"start","name":"g","address":48}"#.to_string(),
            done("g", 48, ""),
            r#"{"event":"end"}"#.to_string(),
        ];
        assert_eq!(text.lines().collect::<Vec<_>>(), lines);
    }
}
