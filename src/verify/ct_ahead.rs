//! The checks of constant time that are not made again, and those made ahead of their
//! round (issue #267).
//!
//! The rounds of `ct_hooks::ct_pass` are a fixed point: each round is given what the checks
//! of the rounds before it found (which functions are given which secrets, which leave
//! secrets in memory, return them, write which words: `ct_hooks::Inputs`), makes every check
//! that this changes, and the rounds end when a round changes nothing.  A round's checks
//! are made together and the round ends with its slowest one, so a single long check kept
//! every thread but its own idle, round after round, while the checks of the next rounds,
//! most of which do not depend on it, waited.
//!
//! The rounds stay what they are: the results they give are a function of the results they
//! start from, and no thread or clock enters them.  What changes is where the result of a
//! check comes from.  A check is one function verified under the obligations of its round
//! (`ct::Spec`), and of what a round adds to those obligations it looks at little: what its
//! own function is checked for and what is known of the functions it calls.  `ct::Spec`
//! records what a check looks at ([`Spec::watched`]), so two rounds that give a check the
//! same in everything it looked at give it the same check, step for step: each step of a
//! verification is a function of the program, the image, the options and of what it has
//! read so far.  The result of the one is the result of the other.
//!
//! So a round that asks for a check first looks for the same check among those made
//! ([`Ahead::find`]): one of an earlier round (the rounds are made again from the start
//! once the words that functions write are known, and most checks are then given what they
//! were given before), or one made ahead.  It takes a result only if the check ended by
//! itself: one that the clock cut, or that was given up for memory, says what the run was
//! like when it was made, and is made by the round as before (`Answer::whole`, the rule of
//! `ct_hooks::Made`).  But for one case: a check made ahead for this very round that its
//! time limit cut, with no less time than the round gives it, is this round's check cut by
//! its time limit, and is taken as that, once (`State::take`).  Made again by the round it
//! would take that time a second time, to be cut again.
//!
//! Checks are made ahead by threads that the round in progress leaves idle.  While a round
//! waits for its slow checks, the rounds are foreseen on a thread of their own: the same
//! rounds (`ct_pass`, told to make nothing), run from the start of the pass on a copy of its
//! results, given the results of the rounds that have ended, then those the round in
//! progress has so far, and from there the results of what was made ahead.  A check that is
//! not made yet leaves what it would replace as it is, and the next rounds are foreseen
//! without it.  Each check they ask for that is not made is started, with the obligations
//! foreseen for it.  What is foreseen may be wrong (the slow check may change what a later
//! check is given): nothing rests on it.  Only [`Ahead::find`] hands a result to a round,
//! and only for the obligations that round has; a check that was foreseen wrongly is not
//! found, and the round makes its own.  A check made ahead that the rounds foreseen no
//! longer ask for is stopped ([`crate::timing::droppable`]), and so are all of them when
//! the pass ends.
//!
//! The checks of a round go first: one that finds every thread busy stops a check made
//! ahead to have its place. Nothing is made ahead once the run's deadline is reached
//! or with one thread. When workers also verify other functions,
//! those functions keep their share of the pool (see `SpareState::check_capacity`).
//!
//! A check made ahead is work that nothing may come to need, and memory is for what the run
//! needs (`mem::spare`).  While the run is short of memory (above the first mark of a limit
//! on it, or living on its reserve: `mem::spare_stops`) nothing is started ahead, and a
//! check that is being made ahead stops by itself where it next looks at its clock
//! (`timing::droppable`), unless a round waits for it by then: it is then that round's
//! check.  That is before any function is asked to give its verification up, and such a
//! check is never one that has a second turn.  A check that a thread was making when memory
//! ran short is not made ahead again in the pass: started again when memory is free, it
//! would take what it took, and its round makes it.
//!
//! The threads that make checks ahead hold no permit of the workers' pool (`Permit`): a
//! round's check would wait behind work it has the place of.  They are counted with the
//! checks the threads of the round make instead, against what `-j` and the memory of the
//! run allow at once (`Ahead::work`, `Ahead::inline`).  A check that was stopped counts
//! until its thread has ended it, so nothing is started ahead in its place meanwhile; a
//! check of the round does not wait for that, and the threads at work are more than that
//! many for as long as a stop takes, and no longer.
//!
//! No round waits for a check made ahead that will not come.  A thread that takes a check
//! holds it through a guard ([`Taken`]): on whatever way the thread leaves it, the unwinding
//! of a panic outside the check included (as it takes the check, as it hands its result
//! in), the check is taken off as one that failed, and whoever waits for it is woken; its
//! round makes it.  A thread of the pass that ends on such a failure, one that makes
//! checks ahead or the one that foresees the rounds, leaves the pass as one in which
//! nothing more is foreseen (`State::troubled`): the rounds make their checks themselves,
//! and the failure is raised when the pass ends ([`Ahead::finish`]), as the failure of a
//! worker of a pool is where its jobs end (`run_jobs`).

use super::progress::{Check, Progress};
use super::*;
use crate::ct::{Reads, Spec};
use crate::timing::Stop;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// A check: the function, and the address of the copy of it that is checked.
pub(super) type Job = (u32, Option<u32>);

/// The names of the threads that make checks ahead of their round, before the number of
/// each (from 1): what a failure on one is reported under, and what the lines of the
/// progress log give for the check it is making (as `WORKER` for the functions).
const AHEAD: &str = "cverif-ahead-";

/// How many results are kept for one check, the latest ones.
const KEPT: usize = 4;

/// How often a thread that waits looks at what no one tells it: the memory of the run.
const TICK: Duration = Duration::from_millis(200);

/// What the checks of one pass are made with.
#[derive(Clone, Copy)]
pub(super) struct Run<'a> {
    pub(super) prog: &'a Program,
    pub(super) image: &'a Image,
    pub(super) env: &'a CEnv<'a>,
    pub(super) opts: &'a Options,
    pub(super) progress: &'a Progress,
}

/// One check to make: all that it is given beside the run.
#[derive(Clone)]
pub(super) struct Order {
    pub(super) job: Job,
    /// The obligations it is checked under.
    pub(super) spec: Arc<Spec>,
    /// Its time limit, and the function's own where this one is a share of the time left.
    pub(super) limit: Duration,
    pub(super) share_of: Option<Duration>,
    /// The round it is of, for the progress log, and whether it is made ahead of it.
    pub(super) round: usize,
    pub(super) ahead: bool,
}

/// A check that was made.
pub(super) struct Answer {
    pub(super) out: FuncOutcome,
    /// A wall-clock deadline was reached while it was made.
    pub(super) clock: bool,
    /// The function was given up for memory while it was made (`mem::stopped`).
    pub(super) given_up: bool,
}

impl Answer {
    /// Whether the check got to its end: neither the clock nor memory decided its result,
    /// which is then what the same check gives whenever it is made (see `ct_hooks::Made`).
    pub(super) fn whole(&self) -> bool {
        let detail = self.out.report.status.detail();
        !self.clock
            && !self.given_up
            && !crate::timing::of_the_run(detail)
            && !detail.contains(crate::mem::STOPPED)
            && !self.out.report.not_started()
    }
}

/// Make the check `order`, on this thread: its two lines in the progress log, with the
/// thread that makes it, and the function verified under its obligations between them
/// (`started` is called once the first line is written).  With `stop`, the check ends at
/// its next look at the clock once it is stopped (see `timing::droppable`), and its line
/// says so.
pub(super) fn make(run: &Run, order: &Order, stop: Option<&Arc<Stop>>, started: impl FnOnce()) -> Answer {
    let Run {
        prog,
        image,
        env,
        opts,
        progress,
    } = *run;
    let (fid, at) = order.job;
    let o = Options {
        at,
        time_limit: order.limit,
        share_of: order.share_of,
        ct_spec: Some(order.spec.clone()),
        ..opts.for_source(&prog.funcs[fid as usize].name).into_owned()
    };
    // (The check's start and end in the progress log, as they happen, with the thread that
    // makes it: which check a round waits for is in no other place.)
    let mut said = Check {
        round: order.round,
        ahead: order.ahead,
        dropped: false,
    };
    let thread = std::thread::current();
    let worker = (thread.name())
        .filter(|name| progress.on() && (name.starts_with(WORKER) || name.starts_with(AHEAD)))
        .map(str::to_string);
    if progress.on() {
        let name = &prog.funcs[fid as usize].name;
        match at {
            Some(a) => progress.check_start(&copy_name(name, a), a, said, worker.as_deref()),
            None => {
                let addr = env.func_addr[fid as usize].unwrap_or(0);
                progress.check_start(name, addr, said, worker.as_deref())
            }
        }
    }
    started();
    let check = || {
        crate::timing::clocked(|| {
            if at.is_none() && env.clones.contains_key(&fid) {
                verify_clone(prog, image, env, fid, &o)
            } else {
                verify_function(prog, image, env, fid, &o)
            }
        })
    };
    let (out, clock) = match stop {
        Some(stop) => crate::timing::droppable(stop, check),
        None => check(),
    };
    said.dropped = stop.is_some_and(|stop| stop.stopped());
    progress.check_done(&out.report, said, worker.as_deref());
    Answer {
        out,
        clock,
        given_up: crate::mem::stopped(),
    }
}

/// A check being made ahead of its round, or waiting for a thread.
struct Task {
    id: u64,
    order: Order,
    /// What it has read of its obligations so far.
    reads: Arc<Reads>,
    /// What stops it: its result is asked for no longer, or memory runs short while no
    /// round waits for it.
    stop: Arc<Stop>,
    /// A thread has it.
    taken: bool,
    /// A check of a round waits for it.
    adopted: bool,
    /// Held while a thread has it and no round waits for it: it is then work in progress
    /// that nothing may come to need (`mem::spare`).
    spare: Option<crate::mem::Spare>,
}

impl Task {
    /// Whether its result is asked for no longer.
    fn dropped(&self) -> bool {
        self.stop.stopped()
    }

    /// `taken` or `adopted` changed: say what the check is now to the thread that makes
    /// it, and to the memory of the run.
    fn settle(&mut self) {
        self.stop.need(self.adopted);
        match (self.taken && !self.adopted, self.spare.is_some()) {
            (true, false) => self.spare = Some(crate::mem::spare()),
            (false, true) => self.spare = None,
            _ => {}
        }
    }
}

/// The result of a check, with what the check was given and what it read of it: of one that
/// got to its end, or of one made ahead that the clock cut short.
struct Kept {
    /// The check made ahead that gave it (0: a check of a round).
    id: u64,
    /// The clock cut it short, and this was its time limit (see [`State::take`]); None: it
    /// got to its end.
    cut: Option<Duration>,
    spec: Arc<Spec>,
    reads: Arc<Reads>,
    out: FuncOutcome,
}

/// The fields that drive the forecast of later rounds. The planner repeatedly
/// replays these snapshots, so carrying the coverage trees and path details
/// through each replay can cost more than planning the checks (#267).
/// Only the simulator takes a snapshot. A real round gets the full result
/// of a check made ahead from `Kept` through `State::take`.
#[derive(Clone)]
pub(super) struct Forecast {
    name: String,
    status: Status,
    paths: usize,
    constant_time: Option<crate::ct::Outcome>,
}

impl From<&FuncOutcome> for Forecast {
    fn from(out: &FuncOutcome) -> Self {
        let r = &out.report;
        Self {
            name: r.name.clone(),
            status: r.status.clone(),
            paths: r.paths,
            constant_time: r.constant_time.clone(),
        }
    }
}

impl Forecast {
    /// Scratch input for the shared round loop in `Rounds::Foreseen`.
    pub(super) fn into_outcome(self) -> FuncOutcome {
        let mut report = FuncReport::empty(self.name, 0, 0, self.status);
        report.paths = self.paths;
        report.constant_time = self.constant_time;
        FuncOutcome {
            report,
            cov: BTreeSet::new(),
            bytes: BTreeSet::new(),
        }
    }
}

/// A round of the pass that has ended: its checks, and the result of each as the round
/// took it, with whether the clock cut it short (`ct_hooks::cut_by_clock`).
struct Round {
    jobs: Vec<Job>,
    found: Vec<(Forecast, bool)>,
}

/// The round in progress: its number in the pass (from 0), its checks, and the results
/// it has so far.
struct Now {
    index: usize,
    jobs: Vec<Job>,
    found: HashMap<Job, (Forecast, bool)>,
    /// How many of its checks a thread of the round has taken up ([`Ahead::begins`]).
    begun: usize,
}

#[derive(Default)]
struct State {
    tasks: Vec<Task>,
    kept: HashMap<Job, Vec<Kept>>,
    /// What the last check of each function read, whatever its result: what the next one
    /// is expected to read.
    last: HashMap<Job, Arc<Reads>>,
    log: Vec<Round>,
    now: Option<Now>,
    /// The checks that threads of the round are making.
    inline: usize,
    /// Counts what changes what is foreseen.
    news: u64,
    /// A round did not go as the rounds foreseen go (a check had no time, the deadline
    /// came): nothing more is foreseen in this pass.
    troubled: bool,
    over: bool,
    threads: usize,
    ids: u64,
    /// The checks that are not made ahead any more in this pass: one was given up for
    /// memory, was being made when memory ran short, was not started, or failed.  Made
    /// ahead again, it would go the same way again; its round makes it.
    not_ahead: HashSet<Job>,
    /// For tests (`CVERIF_CT_HOLD`): checks that wait for all that can be made ahead of
    /// them, and whether that is made.
    held: usize,
    released: bool,
    /// What a thread of the pass ended on, the first that did (see [`Ahead::fail`]):
    /// raised when the pass ends ([`Ahead::finish`]).
    failed: Option<Box<dyn std::any::Any + Send>>,
}

impl State {
    /// The checks of the round in progress that no thread of the round has taken up yet.
    /// While there are some, nothing is started ahead: a thread of the round that ends a
    /// check takes the next one at once, and a check started ahead in between would be
    /// stopped for it ([`Ahead::inline`]), once for each check of the round.
    fn waiting(&self) -> usize {
        (self.now.as_ref()).map_or(0, |now| now.jobs.len().saturating_sub(now.begun))
    }

    /// The checks made ahead that threads are making and that are still asked for.
    fn active(&self) -> usize {
        self.tasks.iter().filter(|t| t.taken && !t.dropped()).count()
    }

    /// The checks made ahead that threads are making: those still asked for, and those
    /// that were stopped and that their threads have not ended yet (a check ends where it
    /// next looks at its clock).
    fn running(&self) -> usize {
        self.tasks.iter().filter(|t| t.taken).count()
    }

    /// Whether a check may be started ahead now, where `most` checks may be made at once
    /// (`-j`, and less where the memory of the run allows less): no check of the round
    /// waits for a thread, and with the checks the threads of the round make and every
    /// check made ahead that a thread still has, there are fewer than that.
    fn room(&self, most: usize) -> bool {
        self.waiting() == 0 && self.inline + self.running() < most
    }

    /// A thread of the round makes a check itself, where `most` checks may be made at
    /// once: the checks of a round go first, so while there are more than that with those
    /// made ahead, one of those that no round waits for is stopped, the last one started.
    fn make_place(&mut self, most: usize) {
        while self.inline + self.active() > most {
            let free = |t: &Task| t.taken && !t.adopted && !t.dropped();
            let Some(at) = (0..self.tasks.len()).rev().find(|&at| free(&self.tasks[at])) else {
                break;
            };
            self.drop_task(at);
        }
    }

    /// The result kept for `job` of a check that was given what `cur` gives it (of the
    /// check made ahead `id`, if one is named): of one that got to its end, if there is
    /// one, before one that the clock cut.
    fn kept_for(&self, job: Job, cur: &Spec, id: Option<u64>) -> Option<&Kept> {
        let all = self.kept.get(&job)?;
        let fits = |k: &&Kept| id.is_none_or(|id| k.id == id) && k.spec.agrees(cur, &k.reads);
        let whole = all.iter().rev().filter(|k| k.cut.is_none()).find(fits);
        whole.or_else(|| all.iter().rev().filter(|k| k.cut.is_some()).find(fits))
    }

    /// (The latest `KEPT`; one that the clock cut goes before one that got to its end.)
    fn keep(&mut self, job: Job, kept: Kept) {
        let all = self.kept.entry(job).or_default();
        if all.len() == KEPT {
            all.remove(all.iter().position(|k| k.cut.is_some()).unwrap_or(0));
        }
        all.push(kept);
    }

    /// The result kept for the check `job` under `cur` (of the check made ahead `id`, if
    /// one is named), as the answer of that check made now with the time limit `limit`.
    ///
    /// A check that got to its end gives what it gives whenever it is made.  One that the
    /// clock cut short stands for the check of the round only if it was made ahead with no
    /// less time than the round gives it: it is then that check, started earlier, and the
    /// round takes what it found as it takes what its own check finds when the clock cuts
    /// it (the check is slow, and no later round is given its result: it is taken once).
    fn take(&mut self, job: Job, cur: &Spec, id: Option<u64>, limit: Duration) -> Option<Answer> {
        let kept = self.kept_for(job, cur, id)?;
        let (made, cut) = (kept.id, kept.cut);
        if cut.is_some_and(|had| had < limit) {
            return None;
        }
        let out = kept.out.copy();
        if cut.is_some() {
            (self.kept.get_mut(&job).expect("found there")).retain(|k| k.id != made);
        }
        Some(Answer {
            out,
            clock: cut.is_some(),
            given_up: false,
        })
    }

    /// The check made ahead `id` (`order`, which read `reads` of its obligations) ended:
    /// with `answer`, or it failed.  `stopped`: it was asked for no longer.
    fn made_ahead(&mut self, id: u64, order: &Order, reads: Arc<Reads>, stopped: bool, answer: Option<Answer>) {
        self.tasks.retain(|t| t.id != id);
        self.news += 1;
        // (Stopped: what it had found is the result of no check.)
        if stopped {
            return;
        }
        let Some(answer) = answer else {
            self.not_ahead.insert(order.job);
            return;
        };
        let detail = answer.out.report.status.detail();
        let memory = answer.given_up || detail.contains(crate::mem::STOPPED);
        if memory || answer.out.report.not_started() {
            self.not_ahead.insert(order.job);
            return;
        }
        self.last.insert(order.job, reads.clone());
        let kept = Kept {
            id,
            cut: (!answer.whole()).then_some(order.limit),
            spec: order.spec.clone(),
            reads,
            out: answer.out,
        };
        self.keep(order.job, kept);
    }

    /// The thread that had the check made ahead `id`, of `job`, left it without handing a
    /// result in: the check is taken off, as one that failed, and is not made ahead again
    /// in this pass.  Its round makes it.
    fn lost(&mut self, id: u64, job: Job) {
        self.tasks.retain(|t| t.id != id);
        self.not_ahead.insert(job);
        self.news += 1;
    }

    /// The check made ahead at `at` is asked for no longer.
    fn drop_task(&mut self, at: usize) {
        self.tasks[at].stop.stop();
        if !self.tasks[at].taken {
            self.tasks.remove(at);
        }
    }

    /// The run is short of memory: the checks made ahead that no round waits for are asked
    /// for no longer, and those that threads were making are not made ahead again in this
    /// pass (see `not_ahead`).  Each of those sees the same by itself where it looks at its
    /// clock (`timing::droppable`); this is for one that does not look for a while.
    fn drop_short(&mut self) {
        for at in (0..self.tasks.len()).rev() {
            if !self.tasks[at].adopted {
                if self.tasks[at].taken {
                    self.not_ahead.insert(self.tasks[at].order.job);
                }
                self.drop_task(at);
            }
        }
    }

    /// None of the checks made ahead is asked for any longer, but those a round waits for.
    fn drop_all(&mut self, adopted: bool) {
        for at in (0..self.tasks.len()).rev() {
            if adopted || !self.tasks[at].adopted {
                self.drop_task(at);
            }
        }
    }
}

/// What a round foreseen gives its checks (see [`Ahead::foresee`]): the obligations of the
/// round, the time limit of each check, and the result of each that the round finds made
/// in the first part of the run (`ct_hooks::Made`).
pub(super) struct Given<'g> {
    pub(super) cur: &'g Arc<Spec>,
    pub(super) limit: &'g dyn Fn(&Job) -> (Duration, Option<Duration>),
    pub(super) before: &'g dyn Fn(&Job) -> Option<FuncOutcome>,
}

/// What one run of the rounds foreseen has seen (see [`Ahead::foresee`]).
pub(super) struct Look {
    /// How many rounds of the pass had ended when it started.
    ended: usize,
    /// The checks it found in progress, which the rounds after theirs do without.
    waits: HashSet<Job>,
    /// The checks made ahead that it asks for.
    wanted: HashSet<u64>,
    /// It stopped because the pass had moved on: it says nothing of what to make.
    stale: bool,
}

/// The checks of a pass that need not be made again, and those made ahead: see the
/// module's description.
pub(super) struct Ahead<'a> {
    run: Run<'a>,
    /// How many checks are made at once, those of the round in progress included (`-j`).
    cap: usize,
    /// Whether checks are made ahead at all.
    plans: bool,
    /// For tests (`CVERIF_CT_HOLD=name`): the first check of this function that a round
    /// makes waits, once it has its `start` line, until nothing more can be made ahead,
    /// and nothing is made ahead before it waits.  So the lines of what is made ahead are
    /// between the two lines of that check, whatever the threads do.
    hold: Option<String>,
    state: Mutex<State>,
    wake: Condvar,
    /// How many checks of the round in progress were found made.
    found: AtomicUsize,
    /// For tests: called at the points of the threads of the pass ([`Ahead::at`]), with the
    /// state of the pass and the name of the point; it may wait there, or fail.
    #[cfg(test)]
    trip: Option<Trip>,
}

#[cfg(test)]
type Trip = Box<dyn Fn(&Mutex<State>, &'static str) + Send + Sync>;

/// A check made ahead in the hands of a thread: from the moment the thread takes it until
/// this is dropped, on whatever way out.  If the check is still there then, the thread did
/// not hand a result in (`State::made_ahead` takes the check off): it left by a panic that
/// the check itself did not raise.  The check is taken off as one that failed, and whoever
/// waits for it is woken (`Ahead::find` waits for as long as the check is there, and
/// nothing else would ever take it off).
///
/// The thread must not hold the lock of the pass when this is dropped: it is declared
/// before every guard of that lock the thread takes while it has the check, so that an
/// unwinding releases them first.
struct Taken<'s, 'a> {
    ahead: &'s Ahead<'a>,
    id: u64,
    job: Job,
}

impl Drop for Taken<'_, '_> {
    fn drop(&mut self) {
        let mut st = self.ahead.lock();
        if st.tasks.iter().any(|t| t.id == self.id) {
            st.lost(self.id, self.job);
        }
        // A stopped check counts until its worker actually finishes.
        if st.troubled
            && st.tasks.is_empty()
            && let Some(pool) = &self.ahead.run.opts.spare
        {
            pool.forecast(Some(0));
        }
        drop(st);
        self.ahead.wake.notify_all();
    }
}

/// A check of a round being made by a thread of the round, until dropped.
pub(super) struct Inline<'s, 'a>(&'s Ahead<'a>);

impl Drop for Inline<'_, '_> {
    fn drop(&mut self) {
        self.0.lock().inline -= 1;
        self.0.wake.notify_all();
    }
}

/// The pass is over when this is dropped, on whatever way out: the threads that make
/// checks ahead and the one that foresees the rounds end.
pub(super) struct Over<'s, 'a>(&'s Ahead<'a>);

impl Drop for Over<'_, '_> {
    fn drop(&mut self) {
        let mut st = self.0.lock();
        st.over = true;
        st.released = true;
        st.drop_all(true);
        drop(st);
        self.0.wake.notify_all();
    }
}

impl<'a> Ahead<'a> {
    /// For a pass of `run`.  None where a test hook of `ct_pass` counts the checks that are
    /// made or acts on one as it is made (a check that is found made is not made), and with
    /// `CVERIF_CT_AHEAD=0`: every round then makes its checks itself, as if nothing were
    /// kept.  (Not the hook that ends the time after a number of rounds: the rounds are
    /// the same ones.)
    pub(super) fn new(run: Run<'a>) -> Option<Ahead<'a>> {
        let set = |hook: &str| std::env::var_os(hook).is_some();
        let on_a_check = std::env::var("CVERIF_CT_CUT_AFTER").is_ok_and(|v| v.contains(':'));
        if on_a_check || set("CVERIF_CT_SHARE_MS") || set("CVERIF_CT_GIVE_UP") {
            return None;
        }
        if std::env::var("CVERIF_CT_AHEAD").is_ok_and(|v| v == "0") {
            return None;
        }
        let cap = match (&run.opts.spare, run.opts.jobs) {
            (Some(pool), _) => pool.state().threads,
            (None, 0) => std::thread::available_parallelism().map_or(1, |n| n.get()),
            (None, n) => n,
        };
        Some(Ahead {
            run,
            cap,
            plans: cap > 1,
            hold: std::env::var("CVERIF_CT_HOLD").ok(),
            state: Mutex::default(),
            wake: Condvar::new(),
            found: AtomicUsize::new(0),
            #[cfg(test)]
            trip: None,
        })
    }

    /// Whether the pass can make checks ahead of their round.
    pub(super) fn plans(&self) -> bool {
        self.plans
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// See [`Over`].
    pub(super) fn until_over(&self) -> Over<'_, 'a> {
        Over(self)
    }

    /// The functions a check of `job` is expected to look at, where no check of it was
    /// made yet: its own, and those its body calls.
    fn near(&self, job: Job) -> Vec<&'a str> {
        let prog = self.run.prog;
        let mut names = vec![&*prog.funcs[job.0 as usize].name];
        names.extend(
            direct_callees(prog, job.0)
                .into_iter()
                .map(|f| &*prog.funcs[f as usize].name),
        );
        names
    }

    /// The answer of the check `job` under the obligations `cur` of a round, which gives it
    /// the time limit `limit`, where that check was made already, in an earlier round or
    /// ahead of this one; where it is being made ahead, once it is made.  None: the round
    /// makes it.
    ///
    /// A result is taken only where `cur` gives the check the same in everything the check
    /// that gave it looked at: it is then the result of this check (see the module's
    /// description, and [`State::take`] for which results are taken).  A check in progress
    /// is waited for only where that is expected of it (it has no less time than the round
    /// gives, it agrees so far, and `cur` gives the same wherever the last check of the
    /// function looked, or, for a first check, of the function and those it calls), and
    /// for as long as it agrees; otherwise it is stopped.
    pub(super) fn find(&self, job: Job, cur: &Spec, limit: Duration) -> Option<Answer> {
        let mut st = self.lock();
        if let Some(answer) = st.take(job, cur, None, limit) {
            self.found.fetch_add(1, Relaxed);
            return Some(answer);
        }
        let at = (st.tasks.iter()).position(|t| t.order.job == job && !t.dropped())?;
        let task = &st.tasks[at];
        let id = task.id;
        let expected = task.taken
            && task.order.limit >= limit
            && task.order.spec.agrees(cur, &task.reads)
            && match st.last.get(&job) {
                Some(reads) => task.order.spec.agrees(cur, reads),
                None => task.order.spec.same_of(cur, self.near(job).into_iter()),
            };
        if !expected {
            st.drop_task(at);
            drop(st);
            self.wake.notify_all();
            return None;
        }
        // (From here on it is this round's check: memory running short does not stop it.
        // Where it was stopped for that in this very instant, it ends as stopped, and the
        // round makes its own.)
        st.tasks[at].adopted = true;
        st.tasks[at].settle();
        while let Some(at) = st.tasks.iter().position(|t| t.id == id) {
            // (It has read something that this round gives otherwise: it is not the check
            // of this round, which waits for it no longer.)
            if !st.tasks[at].order.spec.agrees(cur, &st.tasks[at].reads) {
                st.tasks[at].adopted = false;
                st.tasks[at].settle();
                st.drop_task(at);
                drop(st);
                self.wake.notify_all();
                return None;
            }
            st = (self.wake.wait_timeout(st, TICK)).unwrap_or_else(|e| e.into_inner()).0;
        }
        let answer = st.take(job, cur, Some(id), limit)?;
        self.found.fetch_add(1, Relaxed);
        Some(answer)
    }

    /// How many checks are made at once, those of the round in progress and those made
    /// ahead together: as many as `-j`, and fewer where the memory of the run allows fewer
    /// functions at once (`mem::parallel_capacity`, which the workers of a pool go by as
    /// they take their permits).
    fn most(&self) -> usize {
        let slots = crate::mem::parallel_capacity();
        match &self.run.opts.spare {
            Some(pool) => pool.state().check_capacity(slots),
            None => self.cap.min(slots),
        }
    }

    /// A thread of the round makes a check itself, until the value returned is dropped.
    /// The checks of a round go first: where every thread is busy, a check made ahead that
    /// no round waits for is stopped (the last one started).
    pub(super) fn inline(&self) -> Inline<'_, 'a> {
        let mut st = self.lock();
        st.inline += 1;
        st.make_place(self.most());
        Inline(self)
    }

    /// A thread of the round made the check `order`, which read `reads` of its obligations.
    pub(super) fn made(&self, order: &Order, reads: Arc<Reads>, answer: &Answer) {
        let mut st = self.lock();
        st.last.insert(order.job, reads.clone());
        if answer.whole() {
            let kept = Kept {
                id: 0,
                cut: None,
                spec: order.spec.clone(),
                reads,
                out: answer.out.copy(),
            };
            st.keep(order.job, kept);
        }
    }

    /// For tests (`CVERIF_CT_HOLD`): the check of a round that a thread starts on the
    /// function `name` waits here, the first time, until all that can be made ahead of it
    /// is made (or for a minute, where nothing says so).
    pub(super) fn hold(&self, name: &str) {
        if !self.plans || self.hold.as_deref() != Some(name) {
            return;
        }
        let mut st = self.lock();
        if st.released {
            return;
        }
        st.held += 1;
        st.news += 1;
        self.wake.notify_all();
        let until = Instant::now() + Duration::from_secs(60);
        while !st.released && Instant::now() < until {
            st = (self.wake.wait_timeout(st, TICK)).unwrap_or_else(|e| e.into_inner()).0;
        }
        st.released = true;
        st.held -= 1;
    }

    /// The system could not start the planner. Reuse finished checks,
    /// but do not keep a round history or reserve workers for it.
    pub(super) fn no_planner(&self) {
        let mut st = self.lock();
        st.troubled = true;
        st.released = true;
    }

    /// Round `index` of the pass (from 0) starts, with the checks `jobs`.
    /// Whether work ahead can still use slots beside this round (#267).
    pub(super) fn round_starts(&self, index: usize, jobs: &[Job]) -> bool {
        let mut st = self.lock();
        let planning = (self.plans && !st.troubled) || !st.tasks.is_empty();
        if let Some(pool) = &self.run.opts.spare {
            pool.forecast(None);
        }
        st.now = Some(Now {
            index,
            jobs: jobs.to_vec(),
            found: HashMap::new(),
            begun: 0,
        });
        st.news += 1;
        drop(st);
        self.wake.notify_all();
        planning
    }

    /// A thread of the round takes up one of the checks of the round in progress (to find
    /// it made, to make it, or to leave it unmade): see `State::waiting`.
    pub(super) fn begins(&self) {
        let mut st = self.lock();
        if let Some(now) = &mut st.now {
            now.begun += 1;
        }
        let none_waits = st.waiting() == 0;
        drop(st);
        if none_waits {
            self.wake.notify_all();
        }
    }

    /// The round in progress has the result `out` for its check `job` (`slow`: the clock
    /// cut it short).
    pub(super) fn settled(&self, job: Job, out: &FuncOutcome, slow: bool) {
        if !self.plans {
            return;
        }
        let mut st = self.lock();
        if let Some(now) = &mut st.now {
            now.found.insert(job, (Forecast::from(out), slow));
        }
        st.news += 1;
        drop(st);
        self.wake.notify_all();
    }

    /// The round in progress ended, with `found` for its checks (each with whether the
    /// clock cut it short).  `plain`: every check was made and the time of the checks is
    /// not over, so the rounds go on as the rounds foreseen do.  How many of the checks of
    /// the round were found made.
    pub(super) fn round_ends(&self, found: &[(Option<&FuncOutcome>, bool)], plain: bool) -> usize {
        let mut st = self.lock();
        match st.now.take() {
            Some(now) if plain && !st.troubled && now.index == st.log.len() && self.plans => {
                let found = (found.iter())
                    .map(|(out, slow)| (Forecast::from(out.expect("a plain round")), *slow))
                    .collect();
                st.log.push(Round { jobs: now.jobs, found });
            }
            _ => {
                st.troubled = true;
                st.drop_all(false);
            }
        }
        st.news += 1;
        drop(st);
        self.wake.notify_all();
        self.found.swap(0, Relaxed)
    }

    /// One round of the rounds foreseen (`ct_pass` making nothing): round `index` of the
    /// pass, numbered `round` in the log, has the checks `jobs`, and gives them `given`.
    /// The result of each check that has one, with whether the clock cut it short; None:
    /// nothing more is foreseen.
    ///
    /// The rounds that have ended give what they gave; the round in progress what it has
    /// so far; the rounds after it what was made before or ahead, and what is not made is
    /// started.  `open` names the functions whose checks are in progress, which the rounds
    /// take as checked: what they find is not known, and nothing is assumed of it.
    pub(super) fn foresee(
        &self,
        look: &mut Look,
        open: &mut HashSet<String>,
        index: usize,
        round: usize,
        jobs: &[Job],
        given: Given,
    ) -> Option<Vec<(Option<FuncOutcome>, bool)>> {
        let Given { cur, limit, before } = given;
        let prog = self.run.prog;
        let mut st = self.lock();
        if st.over || st.troubled || st.log.len() != look.ended {
            look.stale = true;
            return None;
        }
        if let Some(ended) = st.log.get(index) {
            if ended.jobs != jobs {
                look.stale = true;
                return None;
            }
            return Some(
                ended
                    .found
                    .iter()
                    .map(|(out, slow)| (Some(out.clone().into_outcome()), *slow))
                    .collect(),
            );
        }
        let mut waits = |look: &mut Look, job: &Job| {
            look.waits.insert(*job);
            open.insert(prog.funcs[job.0 as usize].name.to_string());
        };
        if index == st.log.len() {
            let Some(now) = (st.now.as_ref()).filter(|now| now.index == index && now.jobs == jobs) else {
                look.stale = true;
                return None;
            };
            let found = (jobs.iter())
                .map(|job| match now.found.get(job) {
                    Some((out, slow)) => (Some(out.clone().into_outcome()), *slow),
                    None => {
                        waits(look, job);
                        (None, false)
                    }
                })
                .collect();
            return Some(found);
        }
        // (A round with no check to make changes what the next ones are given all the same.)
        if jobs.is_empty() {
            return Some(Vec::new());
        }
        let mut found = Vec::with_capacity(jobs.len());
        for job in jobs {
            if look.waits.contains(job) {
                found.push((None, false));
                continue;
            }
            if let Some(out) = before(job) {
                found.push((Some(out), false));
                continue;
            }
            // (One that the clock cut short is made: its round takes it, or makes its own.
            // What it found is not what the next rounds go by.)
            let kept = st.kept_for(*job, cur, None);
            if let Some(k) = kept.filter(|k| k.cut.is_none()) {
                found.push((Some(Forecast::from(&k.out).into_outcome()), false));
                continue;
            }
            found.push((None, false));
            waits(look, job);
            if kept.is_some() || st.not_ahead.contains(job) {
                continue;
            }
            let made = (st.tasks.iter()).position(|t| t.order.job == *job && !t.dropped());
            if let Some(at) = made
                && st.tasks[at].taken
            {
                if st.tasks[at].order.spec.agrees(cur, &st.tasks[at].reads) {
                    look.wanted.insert(st.tasks[at].id);
                    continue;
                }
                if st.tasks[at].adopted {
                    continue;
                }
                st.drop_task(at);
            }
            let (spec, reads) = cur.watched();
            let (limit, share_of) = limit(job);
            let order = Order {
                job: *job,
                spec: Arc::new(spec),
                limit,
                share_of,
                round,
                ahead: true,
            };
            // (One that no thread has started yet is made as the round is foreseen now.)
            if let Some(task) = made.and_then(|at| st.tasks.get_mut(at)).filter(|t| !t.taken) {
                (task.order, task.reads) = (order, reads);
                look.wanted.insert(task.id);
                continue;
            }
            st.ids += 1;
            let id = st.ids;
            look.wanted.insert(id);
            st.tasks.push(Task {
                id,
                order,
                reads,
                stop: Arc::default(),
                taken: false,
                adopted: false,
                spare: None,
            });
        }
        // (A round that has no result to go on from foresees nothing more.)
        found.iter().any(|f| f.0.is_some()).then_some(found)
    }

    /// Foresee the rounds, on this thread, until the pass is over: `foresee` runs the
    /// rounds from the start of the pass, making nothing ([`Ahead::foresee`]), each time
    /// something changed that they go by.  The threads that make the checks ahead are
    /// started in `scope` as there is work for them.
    ///
    /// A panic of this thread, in `foresee` or here, ends it with the pass left as one in
    /// which nothing is foreseen ([`Ahead::fail`]).
    pub(super) fn plan<'s>(&'s self, scope: &'s std::thread::Scope<'s, '_>, foresee: impl FnMut(&mut Look)) {
        let planned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.foresee_rounds(scope, foresee)));
        if let Err(e) = planned {
            self.fail(e);
        }
    }

    /// [`Ahead::plan`], on its thread.
    fn foresee_rounds<'s>(&'s self, scope: &'s std::thread::Scope<'s, '_>, mut foresee: impl FnMut(&mut Look)) {
        let mut seen = 0;
        loop {
            let mut st = self.lock();
            self.at("plan");
            // (For tests: not before the check that is held waits.)
            let held = |st: &State| self.hold.is_none() || st.held > 0 || st.released;
            while !st.over && (st.news == seen || st.troubled || !held(&st)) {
                st = (self.wake.wait_timeout(st, TICK)).unwrap_or_else(|e| e.into_inner()).0;
                self.make_no_more(&mut st);
            }
            if st.over {
                return;
            }
            // (No room now: the rounds are foreseen once there is, whether or not something
            // changes meanwhile.  Nothing may: the checks of the round can all be waiting.)
            // Plan even when the other queue has borrowed every spare
            // slot. New work below will reclaim them as its jobs end.
            if self.make_no_more(&mut st) || self.run.opts.spare.is_some() && crate::mem::parallel_capacity() < 2 {
                drop(self.wake.wait_timeout(st, TICK));
                continue;
            }
            seen = st.news;
            let mut look = Look {
                ended: st.log.len(),
                waits: HashSet::new(),
                wanted: HashSet::new(),
                stale: false,
            };
            drop(st);
            let started = Instant::now();
            foresee(&mut look);
            let took = started.elapsed();
            let mut st = self.lock();
            self.at("foreseen");
            if !look.stale && !st.troubled && st.log.len() == look.ended {
                // What the rounds as foreseen now do not ask for is stopped.
                for at in (0..st.tasks.len()).rev() {
                    if !look.wanted.contains(&st.tasks[at].id) && !st.tasks[at].adopted {
                        st.drop_task(at);
                    }
                }
                // (For tests: nothing is made ahead any more, and nothing is left to
                // start, so the checks that wait for that go on.)
                let rest = (st.now.as_ref()).is_some_and(|now| now.found.len() + st.held >= now.jobs.len());
                if st.held > 0 && st.tasks.is_empty() && st.news == seen && rest {
                    st.released = true;
                }
                if let Some(pool) = &self.run.opts.spare {
                    pool.forecast((st.news == seen).then_some(st.tasks.len()));
                }
            }
            // A thread for each check that waits for one, up to as many as `-j` allows.
            let wanted = st.tasks.len().min(self.cap);
            while st.threads < wanted {
                let number = st.threads + 1;
                let thread = verification_thread(format!("{AHEAD}{number}"), WORKER_STACK);
                if thread.spawn_scoped(scope, move || self.work()).is_err() {
                    break;
                }
                st.threads += 1;
            }
            self.wake.notify_all();
            // (Foreseeing costs what the rounds so far cost without their checks: not
            // more than a quarter of this thread's time goes to it.)
            let until = Instant::now() + took * 3;
            while !st.over && Instant::now() < until {
                let left = until.saturating_duration_since(Instant::now());
                st = (self.wake.wait_timeout(st, left)).unwrap_or_else(|e| e.into_inner()).0;
            }
        }
    }

    /// Whether nothing is to be made ahead now: the run is short of memory (what is being
    /// made ahead then stops by itself, see `timing::droppable`), or its deadline is
    /// reached.
    fn no_room(&self) -> bool {
        crate::mem::spare_stops() || run_deadline_reached(self.run.opts)
    }

    /// Where nothing is to be made ahead now ([`Ahead::no_room`]), what is being made
    /// ahead and that no round waits for is stopped.  Whether that is so.
    fn make_no_more(&self, st: &mut State) -> bool {
        if crate::mem::spare_stops() {
            st.drop_short();
            return true;
        }
        if run_deadline_reached(self.run.opts) {
            st.drop_all(false);
            return true;
        }
        false
    }

    /// For tests: a point of a thread of the pass, at which a test may make it wait or
    /// fail (`Ahead::trip`).  At "wait", "handing", "handed", "plan" and "foreseen" the
    /// thread holds the lock of the pass.
    #[cfg(test)]
    fn at(&self, point: &'static str) {
        if let Some(trip) = &self.trip {
            trip(&self.state, point);
        }
    }

    #[cfg(not(test))]
    #[inline(always)]
    fn at(&self, _point: &'static str) {}

    /// A thread of the pass, one that makes checks ahead or the one that foresees the
    /// rounds, ended on `e`: a panic that nothing on it caught (one in a check made ahead
    /// is caught there, and is the failure of that check).  The pass goes on as one in
    /// which nothing more is foreseen: what is being made ahead and that no round waits
    /// for is stopped, nothing is started, and the rounds make their checks themselves,
    /// which is what they do where nothing is made ahead.  The failure is kept, to be
    /// raised when the pass ends ([`Ahead::finish`]).
    fn fail(&self, e: Box<dyn std::any::Any + Send>) {
        let mut st = self.lock();
        st.troubled = true;
        st.released = true;
        st.drop_all(false);
        st.failed.get_or_insert(e);
        st.news += 1;
        drop(st);
        self.wake.notify_all();
    }

    /// The pass is over and its threads have ended: what one of them ended on is raised
    /// here, on the thread of the pass, as what a worker of a pool panicked with is raised
    /// where its jobs end (`run_jobs`).  No result of the pass rests on what failed (a
    /// round takes a check made ahead only as the check it would make itself), and a
    /// failure is a defect of the verifier all the same: the run does not end as if it had
    /// not happened.
    pub(super) fn finish(&self) {
        let failed = self.lock().failed.take();
        if let Some(e) = failed {
            std::panic::resume_unwind(e);
        }
    }

    /// Make checks ahead, on this thread, until the pass is over.  A panic of this thread
    /// outside a check ends it ([`Ahead::fail`]); the check it had, if it had one, is
    /// taken off on the way ([`Taken`]).
    fn work(&self) {
        let worked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.make_ahead()));
        if let Err(e) = worked {
            self.fail(e);
        }
    }

    /// [`Ahead::work`], on its thread.
    fn make_ahead(&self) {
        self.at("start");
        loop {
            let mut st = self.lock();
            let (taken, order, reads, stop) = loop {
                if st.over {
                    return;
                }
                self.at("wait");
                let room = st.room(self.most()) && !self.no_room();
                let next = (st.tasks.iter_mut()).find(|t| !t.taken && !t.dropped());
                if room && let Some(task) = next {
                    let (order, reads, stop) = (task.order.clone(), task.reads.clone(), task.stop.clone());
                    task.taken = true;
                    task.settle();
                    // (The check is this thread's from here on.  Nothing is done between
                    // this and the release of the lock, which the guard takes if dropped.)
                    let taken = Taken {
                        ahead: self,
                        id: task.id,
                        job: order.job,
                    };
                    break (taken, order, reads, stop);
                }
                st = (self.wake.wait_timeout(st, TICK)).unwrap_or_else(|e| e.into_inner()).0;
            };
            drop(st);
            self.at("taken");
            let job = start_job();
            // (Given up for memory, it is not verified once more: nothing needs it.)
            crate::mem::spare_job();
            // (A check that fails here is one that a round makes itself if it comes to
            // need it, and fails there as it would have.)
            let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                make(&self.run, &order, Some(&stop), || ())
            }));
            drop(job);
            self.at("made");
            let mut st = self.lock();
            self.at("handing");
            st.made_ahead(taken.id, &order, reads, stop.stopped(), made.ok());
            // (It stopped because memory was short: not made ahead again, see `not_ahead`.)
            if stop.short() {
                st.not_ahead.insert(order.job);
            }
            self.at("handed");
            drop(st);
            self.wake.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ct::Options as Marks;

    const JOB: Job = (0, None);

    fn image() -> Image {
        Image::from_raw(&[0x70, 0x47], 0x1000, "1000 T helper\n").unwrap()
    }

    /// The obligations of a round in which the functions `dirty` may leave secrets behind
    /// their first parameter.
    fn round(dirty: &[&str]) -> Spec {
        let prog = crate::c::parse_text("a.c", "void helper(unsigned *p) {}", &Default::default()).unwrap();
        let mut marks = Marks::default();
        marks.funcs.push(("helper".into(), vec!["0".into()]));
        let spec = Spec::new(&prog, &image(), &[], &marks).unwrap();
        spec.with_dirty_params(&dirty.iter().map(|n| (n.to_string(), [0].into())).collect())
    }

    /// Whether `spec` says that `name` may (see `round`): what a check asks of its round.
    fn asks(spec: &Spec, name: &str) -> bool {
        !spec.dirty_params(name).is_empty()
    }

    fn answer(status: Status, clock: bool, given_up: bool) -> Answer {
        Answer {
            out: assembly_report(&image(), "helper", 0x1000, status, &[]),
            clock,
            given_up,
        }
    }

    /// A check made ahead under `spec` with a time limit of `secs`, which asked what the
    /// round gives of `callee`.
    fn ahead(spec: &Spec, secs: u64) -> (Order, Arc<Reads>) {
        ahead_of(JOB, spec, secs)
    }

    fn ahead_of(job: Job, spec: &Spec, secs: u64) -> (Order, Arc<Reads>) {
        let (spec, reads) = spec.watched();
        asks(&spec, "callee");
        let order = Order {
            job,
            spec: Arc::new(spec),
            limit: Duration::from_secs(secs),
            share_of: None,
            round: 2,
            ahead: true,
        };
        (order, reads)
    }

    const CUT: &str = "time limit; 3 paths proved; induction not-attempted: time limit reached first";

    /// A check that got to its end is the same check whenever it is made: its result is
    /// taken by every round that gives the check the same in what it read, whatever the
    /// time limit, and by no round that gives it another answer there.
    #[test]
    fn a_check_that_got_to_its_end_is_taken_wherever_it_read_the_same() {
        let mut st = State::default();
        let (order, reads) = ahead(&round(&[]), 300);
        st.made_ahead(7, &order, reads, false, Some(answer(Status::Proved, false, false)));
        assert!(st.not_ahead.is_empty());
        let secs = Duration::from_secs;
        for limit in [1, 300, 1800] {
            // (The round gives something else of `other`: the check did not ask.)
            let taken = st
                .take(JOB, &round(&["other"]), None, secs(limit))
                .expect("the same check");
            assert!(matches!(taken.out.report.status, Status::Proved));
            assert!(!taken.clock && !taken.given_up && taken.whole());
        }
        assert!(st.take(JOB, &round(&[]), Some(7), secs(300)).is_some());
        assert!(
            st.take(JOB, &round(&[]), Some(8), secs(300)).is_none(),
            "of another check made ahead"
        );
        // The round gives the check another answer to what it asked: not this check.
        assert!(st.take(JOB, &round(&["callee"]), None, secs(300)).is_none());
        assert!(st.take((1, None), &round(&[]), None, secs(300)).is_none());
        assert!(st.take((0, Some(0x2000)), &round(&[]), None, secs(300)).is_none());
    }

    /// What the clock cut of a check made ahead is the check of its round cut by the clock,
    /// where it had no less time than the round gives: taken as that (the clock struck),
    /// once.  With less time than the round gives, the round makes its own.  A verdict
    /// during which the clock struck is no more known to be the check's every time.
    #[test]
    fn a_check_made_ahead_that_the_clock_cut_is_taken_once_and_as_cut() {
        let secs = Duration::from_secs;
        for (status, clock) in [
            (Status::Bounded(CUT.into()), true),
            (Status::Bounded(CUT.into()), false),
            (Status::Proved, true),
        ] {
            let mut st = State::default();
            let (order, reads) = ahead(&round(&[]), 300);
            st.made_ahead(7, &order, reads, false, Some(answer(status.clone(), clock, false)));
            assert!(st.not_ahead.is_empty());
            // (A round that gives the check more time than it had makes it.)
            assert!(st.take(JOB, &round(&[]), None, secs(301)).is_none(), "{status:?}");
            assert!(st.take(JOB, &round(&["callee"]), None, secs(300)).is_none());
            let taken = st
                .take(JOB, &round(&[]), None, secs(300))
                .expect("the check of this round");
            assert_eq!(taken.out.report.status, status);
            assert!(taken.clock && !taken.given_up && !taken.whole(), "{status:?}");
            assert!(
                st.take(JOB, &round(&[]), None, secs(300)).is_none(),
                "taken twice: {status:?}"
            );
            assert!(st.take(JOB, &round(&[]), None, secs(1)).is_none());
        }
        // With more time than the round gives (a share of the time left, which shrinks).
        let mut st = State::default();
        let (order, reads) = ahead(&round(&[]), 300);
        st.made_ahead(
            7,
            &order,
            reads,
            false,
            Some(answer(Status::Bounded(CUT.into()), true, false)),
        );
        assert!(st.take(JOB, &round(&[]), None, secs(40)).is_some_and(|a| a.clock));
        // Where the same check got to its end too, that is its result, every time.
        let cut = || Some(answer(Status::Bounded(CUT.into()), true, false));
        for whole_first in [true, false] {
            let mut st = State::default();
            for whole in [whole_first, !whole_first] {
                let (order, reads) = ahead(&round(&[]), 300);
                let made = if whole {
                    Some(answer(Status::Proved, false, false))
                } else {
                    cut()
                };
                st.made_ahead(7 + whole as u64, &order, reads, false, made);
            }
            for _ in 0..2 {
                let taken = st.take(JOB, &round(&[]), None, secs(300)).expect("made to its end");
                assert!(taken.whole() && taken.out.report.status == Status::Proved);
            }
            // (Kept beside it, while there is room: results that the clock cut go first.)
            for id in 20..20 + KEPT as u64 {
                let (order, reads) = ahead(&round(&["callee"]), 300);
                st.made_ahead(id, &order, reads, false, cut());
            }
            assert_eq!(st.kept[&JOB].len(), KEPT);
            assert!(st.take(JOB, &round(&[]), None, secs(300)).is_some_and(|a| a.whole()));
        }
    }

    /// A check made ahead that was stopped gave the result of no check.  One that memory
    /// gave up, that was not started, or that failed gave none either, and is not made
    /// ahead again: its round makes it.
    #[test]
    fn a_check_made_ahead_that_did_not_run_its_course_gives_no_result() {
        let secs = Duration::from_secs;
        let cut = || Status::Bounded(CUT.into());
        // Stopped, whatever it says (a check that is stopped sees its deadline reached).
        for stopped in [answer(cut(), true, false), answer(Status::Proved, false, false)] {
            let mut st = State::default();
            let (order, reads) = ahead(&round(&[]), 300);
            st.made_ahead(7, &order, reads, true, Some(stopped));
            assert!(st.take(JOB, &round(&[]), None, secs(300)).is_none());
            assert!(st.not_ahead.is_empty() && st.last.is_empty() && st.news == 1);
        }
        let given_up = [
            Some(answer(cut(), true, true)),
            Some(answer(Status::Proved, false, true)),
            Some(answer(Status::Bounded(crate::mem::STOPPED.into()), false, false)),
            Some(answer(Status::Bounded(NOT_STARTED.into()), true, false)),
            None,
        ];
        for made in given_up {
            let mut st = State::default();
            let (order, reads) = ahead(&round(&[]), 300);
            st.made_ahead(7, &order, reads, false, made);
            assert!(st.take(JOB, &round(&[]), None, secs(300)).is_none());
            assert!(st.take(JOB, &round(&[]), Some(7), secs(1)).is_none());
            assert_eq!(st.not_ahead, [JOB].into());
            assert!(st.kept.is_empty() && st.news == 1);
        }
    }

    /// No more than `KEPT` results are kept for a check, the latest ones.
    #[test]
    fn the_latest_results_of_a_check_are_kept() {
        let secs = Duration::from_secs;
        let mut st = State::default();
        let names: Vec<String> = (0..=KEPT).map(|i| format!("f{i}")).collect();
        for (i, name) in names.iter().enumerate() {
            let (order, reads) = ahead(&round(&[name, "callee"][..1 + i % 2]), 300);
            asks(&order.spec, name);
            st.made_ahead(
                i as u64 + 1,
                &order,
                reads,
                false,
                Some(answer(Status::Proved, false, false)),
            );
        }
        assert_eq!(st.kept[&JOB].len(), KEPT);
        assert!(st.take(JOB, &round(&["f0"]), None, secs(300)).is_none(), "the oldest");
        assert!(st.take(JOB, &round(&["f1", "callee"]), None, secs(300)).is_some());
        assert!(st.take(JOB, &round(&["f1"]), None, secs(300)).is_none());
        assert!(st.take(JOB, &round(&[names[KEPT].as_str()]), None, secs(300)).is_some());
    }

    #[test]
    fn forecasts_skip_coverage_and_details_but_the_round_keeps_them() {
        pass(None, |pool| {
            let cur = Arc::new(round(&[]));
            let (order, reads) = ahead(&cur, 300);
            let mut result = answer(Status::Proved, false, false);
            result.out.bytes = [0x1000, 0x1001].into();
            result.out.cov.insert(42);
            result.out.report.detail = Some(Default::default());
            result.out.report.paths = 7;
            let mut summary = ct_hooks::ct_unchecked("helper");
            summary.return_word = Some(4);
            result.out.report.constant_time = Some(summary);
            pool.made(&order, reads, &result);
            pool.round_starts(0, &[JOB]);
            pool.settled(JOB, &result.out, false);

            let replay = |ended, index| {
                let mut look = Look {
                    ended,
                    waits: HashSet::new(),
                    wanted: HashSet::new(),
                    stale: false,
                };
                let given = Given {
                    cur: &cur,
                    limit: &|_| (order.limit, None),
                    before: &|_| None,
                };
                let found = pool.foresee(&mut look, &mut HashSet::new(), index, index + 1, &[JOB], given);
                let (out, slow) = found.unwrap().pop().unwrap();
                let out = out.unwrap();
                assert!(!slow);
                assert_eq!(out.report.name, "helper");
                assert_eq!(out.report.status, Status::Proved);
                assert_eq!(out.report.paths, 7);
                assert_eq!(out.report.constant_time.unwrap().return_word, Some(4));
                assert!(out.report.detail.is_none() && out.cov.is_empty() && out.bytes.is_empty());
            };
            replay(0, 0); // The current round.
            replay(0, 1); // An answer available for a future round.
            pool.round_ends(&[(Some(&result.out), false)], true);
            replay(1, 0); // The log of a completed round.

            let taken = pool.find(JOB, &cur, order.limit).expect("actual check");
            assert!(taken.out.report.detail.is_some());
            assert_eq!(taken.out.bytes, result.out.bytes);
            assert_eq!(taken.out.cov, result.out.cov);
        });
    }

    #[test]
    fn a_pass_that_stopped_planning_releases_its_reservation() {
        pass(None, |ahead| {
            assert!(ahead.round_starts(0, &[JOB]));
            ahead.lock().tasks.push(taken(1, 1));
            // A round that gave up a check stops all further planning.
            ahead.round_ends(&[(None, false)], false);
            assert!(ahead.round_starts(1, &[JOB]), "the stopped worker is still running");
            ahead.lock().tasks.clear();
            ahead.round_ends(&[(None, false)], false);
            assert!(!ahead.round_starts(2, &[JOB]));
        });
        pass(None, |ahead| {
            ahead.no_planner();
            assert!(!ahead.round_starts(0, &[JOB]));
        });
    }

    /// The rounds foreseen: a round after the one in progress takes the results that are
    /// made (in the first part of the run, in an earlier round, ahead) and has the others
    /// made ahead, each once, under what the round is foreseen to give it now.  A check
    /// whose result is not known is in progress for the rounds after its own.
    #[test]
    fn the_rounds_foreseen_have_made_ahead_what_is_not_made() {
        let image = image();
        let text = "void helper(unsigned *p) {} void b(void) {} void c(void) {} void d(void) {} void e(void) {}";
        let prog = crate::c::parse_text("a.c", text, &Default::default()).unwrap();
        let env = CEnv::new(&prog, &image);
        let opts = Options {
            jobs: 2,
            ..Options::default()
        };
        let progress = Progress::open(None);
        let run = Run {
            prog: &prog,
            image: &image,
            env: &env,
            opts: &opts,
            progress: &progress,
        };
        let ahead = Ahead::new(run).expect("no test hook is set");
        assert!(ahead.plans());
        let jobs: Vec<Job> = (0..5).map(|f| (f, None)).collect();
        let look = || Look {
            ended: 0,
            waits: HashSet::new(),
            wanted: HashSet::new(),
            stale: false,
        };
        let proved = || answer(Status::Proved, false, false);
        let limit = |job: &Job| (Duration::from_secs(100 + job.0 as u64), None);
        // Made in the first part of the run: `b`.
        let before = |job: &Job| (job.0 == 1).then(|| proved().out);
        let foresee = |look: &mut Look, open: &mut HashSet<String>, index: usize, jobs: &[Job], cur: &Arc<Spec>| {
            let given = Given {
                cur,
                limit: &limit,
                before: &before,
            };
            ahead.foresee(look, open, index, index + 1, jobs, given)
        };
        let cur = Arc::new(round(&[]));
        // (No round has started: nothing is foreseen.)
        let (mut seen, mut open) = (look(), HashSet::new());
        assert!(foresee(&mut seen, &mut open, 0, &jobs[..1], &cur).is_none() && seen.stale);
        // The round in progress checks `helper`, and has no result yet.
        ahead.round_starts(0, &jobs[..1]);
        // Made ahead, to its end: `c`.  Cut by the clock: `e`.
        {
            let mut st = ahead.lock();
            let (order, reads) = ahead_of(jobs[2], &cur, 300);
            st.made_ahead(90, &order, reads, false, Some(proved()));
            let (order, reads) = ahead_of(jobs[4], &cur, 300);
            st.made_ahead(
                91,
                &order,
                reads,
                false,
                Some(answer(Status::Bounded(CUT.into()), true, false)),
            );
        }
        let (mut seen, mut open) = (look(), HashSet::new());
        let found = foresee(&mut seen, &mut open, 0, &jobs[..1], &cur).expect("the round in progress");
        assert!(found.len() == 1 && found[0].0.is_none() && !seen.stale);
        let found = foresee(&mut seen, &mut open, 1, &jobs, &cur).expect("the next round");
        let made: Vec<bool> = found.iter().map(|f| f.0.is_some()).collect();
        // (`helper`: in progress.  `d`: not made.  `e`: its round takes what the clock cut.)
        assert_eq!(made, [false, true, true, false, false]);
        assert!(found.iter().all(|f| !f.1));
        assert_eq!(seen.waits, [jobs[0], jobs[3], jobs[4]].into());
        assert_eq!(open, ["helper", "d", "e"].map(String::from).into());
        let (id, first) = {
            let st = ahead.lock();
            assert_eq!(st.tasks.len(), 1, "one check to make ahead");
            let task = &st.tasks[0];
            assert_eq!(task.order.job, jobs[3]);
            assert_eq!((task.order.limit, task.order.round), (Duration::from_secs(103), 2));
            assert!(task.order.ahead && !task.taken && !task.adopted);
            assert_eq!(seen.wanted, [task.id].into());
            (task.id, task.order.spec.clone())
        };
        // A round after that one does without the checks in progress.
        let found = foresee(&mut seen, &mut open, 2, &jobs[2..4], &cur).expect("the round after");
        assert!(found[0].0.is_some() && found[1].0.is_none());
        assert_eq!(ahead.lock().tasks.len(), 1);
        // Foreseen again, the round giving its checks something else: the check that no
        // thread has started is made under that.  Once a thread has it, it is kept while
        // the round gives it the same in what it read, and made anew otherwise.
        let other = Arc::new(round(&["callee"]));
        let (mut seen, mut open) = (look(), HashSet::new());
        foresee(&mut seen, &mut open, 0, &jobs[..1], &other).expect("the round in progress");
        let found = foresee(&mut seen, &mut open, 1, &jobs, &other).expect("the next round");
        // (`c` was made for a round that gives something else of `callee`.)
        let made: Vec<bool> = found.iter().map(|f| f.0.is_some()).collect();
        assert_eq!(made, [false, true, false, false, false]);
        {
            let mut st = ahead.lock();
            assert_eq!(st.tasks.len(), 3, "`c`, `d` and `e`, under the obligations of now");
            let task = (st.tasks.iter_mut()).find(|t| t.id == id).expect("the same check");
            assert!(!Arc::ptr_eq(&task.order.spec, &first) && asks(&task.order.spec, "callee"));
            assert!(seen.wanted.contains(&id) && seen.wanted.len() == 3);
            task.taken = true;
            // (The thread that makes it has asked what the round gives of `callee`.)
        }
        let (mut seen, mut open) = (look(), HashSet::new());
        foresee(&mut seen, &mut open, 0, &jobs[..1], &other).expect("the round in progress");
        foresee(&mut seen, &mut open, 1, &jobs, &other).expect("the next round");
        assert!(seen.wanted.contains(&id) && ahead.lock().tasks.len() == 3);
        let (mut seen, mut open) = (look(), HashSet::new());
        foresee(&mut seen, &mut open, 0, &jobs[..1], &cur).expect("the round in progress");
        foresee(&mut seen, &mut open, 1, &jobs, &cur).expect("the next round");
        {
            let st = ahead.lock();
            let old = st.tasks.iter().find(|t| t.id == id).expect("until its thread ends it");
            assert!(old.dropped() && !seen.wanted.contains(&id));
            let new = (st.tasks.iter()).find(|t| t.order.job == jobs[3] && t.id != id);
            assert!(new.is_some_and(|t| !t.taken && seen.wanted.contains(&t.id)));
        }
        // A check that was given up for memory is not made ahead again.
        ahead.lock().not_ahead.insert(jobs[3]);
        let (mut seen, mut open) = (look(), HashSet::new());
        foresee(&mut seen, &mut open, 0, &jobs[..1], &other).expect("the round in progress");
        foresee(&mut seen, &mut open, 1, &jobs, &other).expect("the next round");
        assert!(seen.waits.contains(&jobs[3]));
        let st = ahead.lock();
        assert!(!(st.tasks.iter()).any(|t| t.order.job == jobs[3] && seen.wanted.contains(&t.id)));
    }

    /// While checks of the round in progress wait for a thread of the round, nothing is
    /// started ahead: the thread that ends a check takes the next one at once, and a check
    /// started ahead in between would be stopped for it, once for each check of the round.
    #[test]
    fn nothing_is_started_ahead_while_checks_of_the_round_wait_for_a_thread() {
        let image = image();
        let prog = crate::c::parse_text("a.c", "void helper(unsigned *p) {}", &Default::default()).unwrap();
        let env = CEnv::new(&prog, &image);
        let opts = Options {
            jobs: 2,
            ..Options::default()
        };
        let progress = Progress::open(None);
        let run = Run {
            prog: &prog,
            image: &image,
            env: &env,
            opts: &opts,
            progress: &progress,
        };
        let ahead = Ahead::new(run).expect("no test hook is set");
        assert_eq!(ahead.lock().waiting(), 0, "before the first round");
        let jobs: Vec<Job> = (0..3).map(|f| (f, None)).collect();
        ahead.round_starts(0, &jobs);
        assert_eq!(ahead.lock().waiting(), 3);
        ahead.begins();
        ahead.begins();
        assert_eq!(ahead.lock().waiting(), 1, "one check has no thread yet");
        ahead.begins();
        assert_eq!(ahead.lock().waiting(), 0, "every check of the round has its thread");
        // (Between two rounds nothing waits.)
        ahead.round_ends(&[], false);
        assert_eq!(ahead.lock().waiting(), 0);
    }

    /// A check made ahead that a thread has, `id`, for the function `f`.
    fn taken(id: u64, f: u32) -> Task {
        let (order, reads) = ahead_of((f, None), &round(&[]), 100);
        let mut task = Task {
            id,
            order,
            reads,
            stop: Arc::default(),
            taken: true,
            adopted: false,
            spare: None,
        };
        task.settle();
        task
    }

    /// Never more checks are made at once than `-j` and the memory of the run allow, the
    /// checks of the round in progress and those made ahead together.  A check that was
    /// stopped is being made until its thread has ended it: it counts for what may be
    /// started ahead, and counted for nothing, so that another one was started in its
    /// place while it went on.  A check of a round does not wait for it.
    #[test]
    fn a_check_stopped_ahead_counts_until_its_thread_has_ended_it() {
        let mut st = State::default();
        st.tasks.extend([taken(1, 0), taken(2, 1)]);
        st.inline = 1;
        assert_eq!((st.active(), st.running()), (2, 2));
        assert!(st.room(4) && !st.room(3), "one check of the round, two made ahead");
        st.drop_task(1);
        assert_eq!(st.tasks.len(), 2, "until its thread ends it");
        assert_eq!((st.active(), st.running()), (1, 2));
        assert!(st.room(4) && !st.room(3), "the stopped one is still being made");
        st.made_ahead(2, &taken(2, 1).order, round(&[]).watched().1, true, None);
        assert_eq!((st.active(), st.running()), (1, 1));
        assert!(st.room(3) && !st.room(2));
        // (Nothing is started while a check of the round waits for a thread.)
        st.now = Some(Now {
            index: 0,
            jobs: vec![(3, None)],
            found: HashMap::new(),
            begun: 0,
        });
        assert!(!st.room(4));
    }

    /// The checks of a round go first: a thread of the round that makes a check stops
    /// checks made ahead, the last one started first, until there are no more than may be
    /// made at once.  That is `-j`, and less where the memory of the run allows fewer
    /// functions at once: the place was made for `-j` only, and the checks made ahead went
    /// on beside a round's where memory allowed one or two.  A check that a round waits
    /// for is that round's, and stays.
    #[test]
    fn a_check_of_the_round_has_the_place_of_checks_made_ahead() {
        let stopped = |st: &State| -> Vec<u64> { (st.tasks.iter().filter(|t| t.dropped()).map(|t| t.id)).collect() };
        let mut st = State::default();
        st.tasks.extend([taken(1, 0), taken(2, 1), taken(3, 2)]);
        st.tasks[0].adopted = true;
        st.tasks[0].settle();
        // Four at once: the check of the round is the fourth.
        st.inline = 1;
        st.make_place(4);
        assert_eq!(stopped(&st), [0u64; 0]);
        // A second one: the check made ahead that was started last goes.
        st.inline = 2;
        st.make_place(4);
        assert_eq!(stopped(&st), [3]);
        st.make_place(4);
        assert_eq!(stopped(&st), [3], "once");
        // The memory of the run allows two functions at once: the other goes too, and the
        // one a round waits for stays, whatever is allowed.
        st.make_place(2);
        assert_eq!(stopped(&st), [2, 3]);
        st.make_place(1);
        assert_eq!(stopped(&st), [2, 3]);
        assert!(!st.tasks[0].dropped());
    }

    /// A check that a thread makes ahead is work that nothing may come to need for as long
    /// as no round waits for it: counted as such for the memory of the run (`mem::spare`),
    /// and stopped by itself when memory is short (`Stop::needed` is not set).  Once a
    /// round waits for it, it is that round's check, and neither.
    #[test]
    fn a_check_made_ahead_is_work_nothing_needs_until_a_round_waits_for_it() {
        let needed = |t: &Task| t.stop.needed();
        let mut task = taken(1, 0);
        assert!(task.spare.is_some() && !needed(&task));
        task.adopted = true;
        task.settle();
        assert!(task.spare.is_none() && needed(&task));
        task.settle();
        assert!(task.spare.is_none() && needed(&task));
        // (It read what the round gives otherwise: the round waits for it no longer.)
        task.adopted = false;
        task.settle();
        assert!(task.spare.is_some() && !needed(&task));
        // One that no thread has is no work in progress.
        task.taken = false;
        task.settle();
        assert!(task.spare.is_none() && !needed(&task));
    }

    /// The run is short of memory: the checks made ahead that no round waits for are asked
    /// for no longer.  One that a thread was making is not made ahead again in the pass
    /// (started again once memory is free, it would take what it took); one that no thread
    /// had is only taken off, and one that a round waits for is that round's check.
    #[test]
    fn checks_made_ahead_are_stopped_when_memory_is_short_and_not_made_ahead_again() {
        let mut st = State::default();
        st.tasks.extend([taken(1, 0), taken(2, 1), taken(3, 2)]);
        st.tasks[0].adopted = true;
        st.tasks[0].settle();
        st.tasks[2].taken = false;
        st.tasks[2].settle();
        st.drop_short();
        let left: Vec<(u64, bool)> = st.tasks.iter().map(|t| (t.id, t.dropped())).collect();
        assert_eq!(left, [(1, false), (2, true)], "the second until its thread ends it");
        assert_eq!(st.not_ahead, [(1, None)].into());
        // The same for one that saw by itself that memory was short (`Ahead::work`): its
        // thread ends it as stopped, and says so.
        let own = taken(4, 3);
        assert!(!own.stop.short() && !own.dropped());
        // (And the deadline of the run: stopped, and made ahead again if there is time.)
        let mut st = State::default();
        st.tasks.extend([taken(1, 0)]);
        st.drop_all(false);
        assert!(st.tasks[0].dropped() && st.not_ahead.is_empty());
    }

    /// A pass over `helper` with two threads, for `test`; `trip`: see `Ahead::trip`.
    fn pass(trip: Option<Trip>, test: impl FnOnce(&Ahead)) {
        let image = image();
        let prog = crate::c::parse_text("a.c", "void helper(unsigned *p) {}", &Default::default()).unwrap();
        let env = CEnv::new(&prog, &image);
        let opts = Options {
            jobs: 2,
            ..Options::default()
        };
        let progress = Progress::open(None);
        let run = Run {
            prog: &prog,
            image: &image,
            env: &env,
            opts: &opts,
            progress: &progress,
        };
        let mut ahead = Ahead::new(run).expect("no test hook is set");
        ahead.trip = trip;
        test(&ahead);
    }

    /// The check of `helper` under `cur`, for a thread to take.
    fn asked_ahead(ahead: &Ahead, cur: &Spec) {
        let (order, reads) = ahead_of(JOB, cur, 300);
        ahead.lock().tasks.push(Task {
            id: 1,
            order,
            reads,
            stop: Arc::default(),
            taken: false,
            adopted: false,
            spare: None,
        });
    }

    /// What a test makes a thread of the pass fail with.
    #[derive(Debug, PartialEq)]
    struct Tripped(&'static str);

    /// Fail at `point` (with no message: the hook of panics is not called).
    fn fails_at(point: &'static str) -> Trip {
        Box::new(move |_, at| {
            if at == point {
                std::panic::resume_unwind(Box::new(Tripped(point)));
            }
        })
    }

    /// No test waits without a bound: for this long, after which it has failed.
    const LONG: Duration = Duration::from_secs(30);

    /// Wait until `seen` says so of the state of the pass.  Whether it came to.
    fn wait_until(state: &Mutex<State>, seen: impl Fn(&State) -> bool) -> bool {
        let until = Instant::now() + LONG;
        loop {
            if seen(&state.lock().unwrap_or_else(|e| e.into_inner())) {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The failure that `Ahead::finish` raises, once.
    fn raised(ahead: &Ahead) -> Option<Tripped> {
        let raised = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ahead.finish())).err()?;
        // (Raised once: the pass has ended.)
        ahead.finish();
        Some(Tripped(
            raised.downcast_ref::<Tripped>().expect("what the test failed with").0,
        ))
    }

    /// A thread makes a check ahead and hands its result in; the round that asks for the
    /// check finds it made, and the pass ends without a failure.  (What the tests below
    /// take away from.)
    #[test]
    fn a_check_made_ahead_by_a_thread_is_found_by_its_round() {
        pass(None, |ahead| {
            let cur = round(&[]);
            asked_ahead(ahead, &cur);
            let made = std::thread::scope(|s| {
                let _over = ahead.until_over();
                let worker = verification_thread(format!("{AHEAD}1"), WORKER_STACK).spawn_scoped(s, || ahead.work());
                wait_until(&ahead.state, |st| st.tasks.is_empty()) && worker.is_ok()
            });
            assert!(made, "the check is made");
            let st = ahead.lock();
            assert!(!st.troubled && st.failed.is_none() && st.not_ahead.is_empty());
            drop(st);
            let found = ahead.find(JOB, &cur, Duration::from_secs(300)).expect("made ahead");
            assert!(found.whole(), "{:?}", found.out.report.status);
            assert_eq!(raised(ahead), None);
        });
    }

    /// No round waits for a check made ahead that will not come.  A thread has taken the
    /// check and a round waits for it (`Ahead::find`); then the thread panics outside the
    /// check: before it makes it, after it, as it hands the result in (the lock of the pass
    /// held, before and after the result is in).  The round was left waiting for a check
    /// that nothing would ever take off.  Now the check is taken off as the thread unwinds
    /// and the round goes on (it makes the check itself, or has the result that was handed
    /// in); nothing more is foreseen in the pass, and the failure is raised when it ends.
    #[test]
    fn a_round_does_not_wait_for_a_check_whose_thread_failed() {
        use std::sync::atomic::AtomicBool;
        for (wait_at, fail_at) in [
            ("taken", "taken"),
            ("made", "made"),
            ("made", "handing"),
            ("made", "handed"),
        ] {
            // The thread goes on to where it fails once a round waits for its check.
            let waited = Arc::new(AtomicBool::new(false));
            let seen = waited.clone();
            let trip: Trip = Box::new(move |state, at| {
                if at == wait_at {
                    seen.store(wait_until(state, |st| st.tasks.iter().any(|t| t.adopted)), Relaxed);
                }
                if at == fail_at {
                    std::panic::resume_unwind(Box::new(Tripped(fail_at)));
                }
            });
            pass(Some(trip), |ahead| {
                let cur = round(&[]);
                asked_ahead(ahead, &cur);
                let (taken, found, left) = std::thread::scope(|s| {
                    let _over = ahead.until_over();
                    let worker =
                        verification_thread(format!("{AHEAD}1"), WORKER_STACK).spawn_scoped(s, || ahead.work());
                    // The round comes to the check once a thread has it.
                    let taken = worker.is_ok() && wait_until(&ahead.state, |st| st.tasks.iter().any(|t| t.taken));
                    let (says, hears) = std::sync::mpsc::channel();
                    let cur = &cur;
                    s.spawn(move || {
                        let found = ahead.find(JOB, cur, Duration::from_secs(300));
                        let _ = says.send(found.is_some());
                    });
                    let found = hears.recv_timeout(LONG).ok();
                    let left = ahead.lock().tasks.len();
                    // (A round left waiting is let go, so that the test fails and ends.)
                    ahead.lock().tasks.clear();
                    (taken, found, left)
                });
                assert!(taken, "{fail_at}: a thread takes the check");
                assert!(waited.load(Relaxed), "{fail_at}: a round waits for the check");
                let found =
                    found.unwrap_or_else(|| panic!("{fail_at}: the round waits for a check that will not come"));
                let st = ahead.lock();
                assert!(st.troubled, "{fail_at}: nothing more is foreseen");
                assert_eq!(left, 0, "{fail_at}: the check is taken off");
                // Lost before its result was in: there is none, and its round makes it.
                if fail_at != "handed" {
                    assert!(!found && st.kept.is_empty(), "{fail_at}");
                    assert_eq!(st.not_ahead, [JOB].into(), "{fail_at}");
                } else {
                    assert!(found, "the result that was handed in");
                }
                drop(st);
                assert_eq!(raised(ahead), Some(Tripped(fail_at)));
            });
        }
    }

    /// A thread that fails with no check in hand (as it starts, as it waits for one, the
    /// lock of the pass held) ends, and the pass goes on with nothing made ahead: the
    /// check that waited for a thread is taken off, and a round that asks for it makes it.
    #[test]
    fn a_thread_that_fails_with_no_check_in_hand_leaves_none_to_wait_for() {
        for point in ["start", "wait"] {
            pass(Some(fails_at(point)), |ahead| {
                let cur = round(&[]);
                asked_ahead(ahead, &cur);
                // (On this thread: it returns, its failure caught.)
                ahead.work();
                let st = ahead.lock();
                assert!(st.troubled && st.tasks.is_empty(), "{point}");
                drop(st);
                assert!(ahead.find(JOB, &cur, Duration::from_secs(300)).is_none(), "{point}");
                assert_eq!(raised(ahead), Some(Tripped(point)));
            });
        }
    }

    /// The thread that foresees the rounds fails: in its own loop (the lock of the pass
    /// held), in the rounds it replays, as it takes up what they asked for.  The pass is
    /// left as one in which nothing is foreseen: what is being made ahead and that no
    /// round waits for is stopped, what waited for a thread is taken off, a check that is
    /// held for a test goes on, and the failure is raised when the pass ends, as a
    /// worker's is.  It ended the run only where the rounds came to their end, with the
    /// words of a scope whose thread panicked, and a check held for a test waited a minute.
    #[test]
    fn a_failure_of_the_thread_that_foresees_leaves_nothing_foreseen_and_is_raised() {
        for point in ["plan", "foresee", "foreseen"] {
            pass(Some(fails_at(point)), |ahead| {
                let cur = Arc::new(round(&[]));
                {
                    // A check that a thread has, one that a round waits for, and one that
                    // no thread has.
                    let mut st = ahead.lock();
                    st.tasks.extend([taken(1, 0), taken(2, 0), taken(3, 0)]);
                    st.tasks[1].adopted = true;
                    st.tasks[1].settle();
                    st.tasks[2].taken = false;
                    st.tasks[2].settle();
                }
                ahead.round_starts(0, &[JOB]);
                // (On this thread: it returns, its failure caught.)
                std::thread::scope(|s| {
                    ahead.plan(s, |_| {
                        if point == "foresee" {
                            std::panic::resume_unwind(Box::new(Tripped(point)));
                        }
                    })
                });
                let st = ahead.lock();
                assert!(st.troubled && st.released && !st.over, "{point}");
                let left: Vec<(u64, bool)> = st.tasks.iter().map(|t| (t.id, t.dropped())).collect();
                assert_eq!(left, [(1, true), (2, false)], "{point}");
                drop(st);
                // Nothing more is foreseen.
                let mut look = Look {
                    ended: 0,
                    waits: HashSet::new(),
                    wanted: HashSet::new(),
                    stale: false,
                };
                let given = Given {
                    cur: &cur,
                    limit: &|_| (Duration::from_secs(100), None),
                    before: &|_| None,
                };
                let foreseen = ahead.foresee(&mut look, &mut HashSet::new(), 0, 1, &[JOB], given);
                assert!(foreseen.is_none() && look.stale, "{point}");
                assert_eq!(raised(ahead), Some(Tripped(point)));
            });
        }
        // (One that does not fail ends with the pass, and nothing is raised.)
        pass(None, |ahead| {
            ahead.round_starts(0, &[JOB]);
            std::thread::scope(|s| {
                let planner = s.spawn(move || ahead.plan(s, |_| ()));
                assert!(wait_until(&ahead.state, |st| st.now.is_some()));
                drop(ahead.until_over());
                planner.join().expect("it ends with the pass");
            });
            assert!(!ahead.lock().troubled);
            assert_eq!(raised(ahead), None);
        });
    }

    /// What a routine's code keeps (`code_keeps`) is found once for the image and kept in a
    /// table every check of the run reads (`CEnv::keeps`): it has no clock of its own, so
    /// that it says the same whoever asks first.  A check made ahead that is stopped
    /// (`timing::droppable`) while it asks must not leave there another answer than the
    /// code's: every later check, of any round, pass or queue, would read it.
    #[test]
    fn a_check_stopped_ahead_leaves_what_a_routine_keeps_as_its_code_says() {
        // mov r3,sp; subs r0,#1; bne 1000; bx lr
        let code = [0x466b_u16, 0x3801, 0xd1fc, 0x4770];
        let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
        let image = Image::from_raw(&bytes, 0x1000, "00001000 T loop_fn\n").unwrap();
        let says = code_keeps(&image, &Default::default(), 0x1000, false);
        assert_eq!(says.keep, 0x1006, "r1, r2 and r12");
        // The table of the run, and a check made ahead that is stopped when it asks.
        let table = KeepsMemo::default();
        let stopped = Arc::new(Stop::default());
        stopped.stop();
        crate::timing::droppable(&stopped, || code_keeps(&image, &table, 0x1000, false));
        // A check of the round itself, on a thread that nothing stopped.
        assert_eq!(code_keeps(&image, &table, 0x1000, false), says);
    }

    /// Likewise what shows that a routine does not divide (`qualify::refuted_division`,
    /// which `division_refuted` keeps for the run in `CEnv::refutes`): the same answer on a
    /// thread whose check was stopped as on any other.
    #[test]
    fn a_check_stopped_ahead_finds_a_routine_that_does_not_divide_as_any_other_does() {
        // bx lr: returns its first argument
        let image = image();
        let says = qualify::refuted_division(&image, 0x1001, false);
        assert_eq!(says.as_deref(), Some("it returns 100 for 100 / 7, not 14"));
        let stopped = Arc::new(Stop::default());
        stopped.stop();
        let ahead = crate::timing::droppable(&stopped, || qualify::refuted_division(&image, 0x1001, false));
        assert_eq!(ahead, says);
    }
}
