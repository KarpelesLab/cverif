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

    /// The verification of `name` at `addr` starts.
    pub(super) fn start(&self, name: &str, addr: u32) {
        if self.on() {
            self.line(format!(
                "{{\"event\":\"start\",\"name\":{},\"address\":{addr}}}\n",
                crate::explain::json_str(name)
            ));
        }
    }

    /// The verification of a function ended with `r`.
    pub(super) fn done(&self, r: &FuncReport) {
        if self.on() {
            self.line(format!(
                "{{\"event\":\"done\",\"name\":{},\"address\":{},\"status\":{},\"detail\":{},\"work\":{},\"ms\":{},\"cached\":{}}}\n",
                crate::explain::json_str(&r.name),
                r.addr,
                crate::explain::json_str(&r.status.label().to_lowercase()),
                crate::explain::json_str(r.status.detail()),
                r.work,
                r.millis,
                r.cached
            ));
        }
    }

    /// Every function was verified; what remains (other readings, contracts) is done on the
    /// results as a whole.
    pub(super) fn end(&self) {
        self.line("{\"event\":\"end\"}\n".to_string());
    }
}
