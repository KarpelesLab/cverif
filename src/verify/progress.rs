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
//! A function's lines name the worker thread that verifies it (`"worker"`), which is the
//! name a failure of that thread is reported under: a run that a stack overflow ends says
//! which thread overflowed, and the function that thread was at is the one whose start line
//! names it and has no end (#236).  Lines that no worker at work on the function writes (a
//! result taken from the cache, a function settled as the callee of another) name none.

use super::FuncReport;
use std::io::Write;
use std::sync::Mutex;

/// Where the progress log goes, if anywhere.
pub(super) struct Progress(Option<Mutex<Box<dyn Write + Send>>>);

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
        Progress(Some(Mutex::new(out)))
    }

    /// Whether the log is written at all.
    pub(super) fn on(&self) -> bool {
        self.0.is_some()
    }

    /// Write one line, whole, at once (the file is not buffered: the line is in it when this
    /// returns, whatever becomes of the process after that).
    fn line(&self, text: String) {
        if let Some(out) = &self.0 {
            // (A thread that panicked while writing left a line at worst cut short.)
            let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
            let _ = out.write_all(text.as_bytes());
            let _ = out.flush();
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
        if self.on() {
            self.line(format!(
                "{{\"event\":\"start\",\"name\":{},\"address\":{addr}{}}}\n",
                crate::explain::json_str(name),
                by(worker)
            ));
        }
    }

    /// The verification of a function ended with `r`, on `worker`: the one its `start` line
    /// names.
    pub(super) fn done(&self, r: &FuncReport, worker: Option<&str>) {
        if self.on() {
            self.line(format!(
                "{{\"event\":\"done\",\"name\":{},\"address\":{},\"status\":{},\"detail\":{},\"work\":{},\"ms\":{},\"cached\":{}{}}}\n",
                crate::explain::json_str(&r.name),
                r.addr,
                crate::explain::json_str(&r.status.label().to_lowercase()),
                crate::explain::json_str(r.status.detail()),
                r.work,
                r.millis,
                r.cached,
                by(worker)
            ));
        }
    }

    /// Every function was verified; what remains (other readings, contracts) is done on the
    /// results as a whole.
    pub(super) fn end(&self) {
        self.line("{\"event\":\"end\"}\n".to_string());
    }
}

/// The last field of a line about work that `worker` does: its name, for the function a
/// thread was verifying when it failed to be found from the name the failure is reported
/// under.  Nothing where no worker does the work (the fields before it are those the lines
/// always had).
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

    /// The worker a line names is the thread that writes it, under the name of that thread
    /// (which is what a panic or a stack overflow there is reported under), and only a thread
    /// of a pool that verifies functions is one: not the thread that runs the pool, not a
    /// thread of the pool that works beside it, whose numbers are the same (#236).
    #[test]
    fn the_worker_of_a_line_is_the_thread_of_a_pool_of_functions() {
        let kept = Kept::default();
        let log = Progress(Some(Mutex::new(Box::new(kept.clone()))));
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

        // The field is the last of its line, after those the lines always had, and is left
        // out where no worker does the work.
        let report = assembly_report(&Default::default(), "f", 16, Status::Proved, &[]).report;
        log.start("f", 16, Some("cverif-worker-2"));
        log.done(&report, Some("cverif-worker-2"));
        log.start("f", 16, None);
        log.done(&report, None);
        log.end();
        let text = String::from_utf8(kept.0.lock().unwrap().clone()).unwrap();
        let done =
            r#"{"event":"done","name":"f","address":16,"status":"proved","detail":"","work":0,"ms":0,"cached":false"#;
        let lines = [
            r#"{"event":"start","name":"f","address":16,"worker":"cverif-worker-2"}"#.to_string(),
            format!(r#"{done},"worker":"cverif-worker-2"}}"#),
            r#"{"event":"start","name":"f","address":16}"#.to_string(),
            format!("{done}}}"),
            r#"{"event":"end"}"#.to_string(),
        ];
        assert_eq!(text.lines().collect::<Vec<_>>(), lines);
    }
}
