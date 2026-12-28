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
//! `ct_hooks::Made`).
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
//! ahead to have its place.  Nothing is made ahead while the run is short of memory under
//! a limit, once the run's deadline is reached, with one thread, or where the idle threads
//! have other functions to verify (the first part of a run under `--timeout`, see
//! `Spare`); the results that are not made again are taken there too.

use super::progress::{Check, Progress};
use super::*;
use crate::ct::{Reads, Spec};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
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
/// (`started` is called once the first line is written).  With `dropped`, the check ends
/// at its next look at the clock once that is set, and its line says that it was stopped.
pub(super) fn make(run: &Run, order: &Order, dropped: Option<&Arc<AtomicBool>>, started: impl FnOnce()) -> Answer {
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
        ..opts.clone()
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
    let (out, clock) = match dropped {
        Some(flag) => crate::timing::droppable(flag, check),
        None => check(),
    };
    said.dropped = dropped.is_some_and(|flag| flag.load(Relaxed));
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
    /// Set: its result is asked for no longer.
    dropped: Arc<AtomicBool>,
    /// A thread has it.
    taken: bool,
    /// A check of a round waits for it.
    adopted: bool,
}

/// The result of a check that got to its end, with what the check was given and what it
/// read of it.
struct Kept {
    /// The check made ahead that gave it (0: a check of a round).
    id: u64,
    spec: Arc<Spec>,
    reads: Arc<Reads>,
    out: FuncOutcome,
}

/// A round of the pass that has ended: its checks, and the result of each as the round
/// took it, with whether the clock cut it short (`ct_hooks::cut_by_clock`).
struct Round {
    jobs: Vec<Job>,
    found: Vec<(FuncOutcome, bool)>,
}

/// The round in progress: its number in the pass (from 0), its checks, and the results
/// it has so far.
struct Now {
    index: usize,
    jobs: Vec<Job>,
    found: HashMap<Job, (FuncOutcome, bool)>,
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
    /// For tests (`CVERIF_CT_HOLD`): checks that wait for all that can be made ahead of
    /// them, and whether that is made.
    held: usize,
    released: bool,
}

impl State {
    /// The checks made ahead that threads are making and that are still asked for.
    fn active(&self) -> usize {
        (self.tasks.iter())
            .filter(|t| t.taken && !t.dropped.load(Relaxed))
            .count()
    }

    /// The result kept for `job` of a check that was given what `cur` gives it (of the
    /// check made ahead `id`, if one is named).
    fn kept_for(&self, job: Job, cur: &Spec, id: Option<u64>) -> Option<FuncOutcome> {
        (self.kept.get(&job)?.iter().rev())
            .find(|k| id.is_none_or(|id| k.id == id) && k.spec.agrees(cur, &k.reads))
            .map(|k| k.out.copy())
    }

    fn keep(&mut self, job: Job, kept: Kept) {
        let all = self.kept.entry(job).or_default();
        if all.len() == KEPT {
            all.remove(0);
        }
        all.push(kept);
    }

    /// The check made ahead at `at` is asked for no longer.
    fn drop_task(&mut self, at: usize) {
        self.tasks[at].dropped.store(true, Relaxed);
        if !self.tasks[at].taken {
            self.tasks.remove(at);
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
        let cap = match run.opts.jobs {
            0 => std::thread::available_parallelism().map_or(1, |n| n.get()),
            n => n,
        };
        Some(Ahead {
            run,
            cap,
            plans: cap > 1 && run.opts.spare.is_none(),
            hold: std::env::var("CVERIF_CT_HOLD").ok(),
            state: Mutex::default(),
            wake: Condvar::new(),
            found: AtomicUsize::new(0),
        })
    }

    /// Whether checks are made ahead of their round: with more than one thread, where
    /// those the round leaves idle have nothing else to verify.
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

    /// The result of the check `job` under the obligations `cur` of a round, where that
    /// check was made already, in an earlier round or ahead of this one, and got to its
    /// end; where it is being made ahead, once it is made.  None: the round makes it.
    ///
    /// A result is taken only where `cur` gives the check the same in everything the check
    /// that gave it looked at: it is then the result of this check (see the module's
    /// description).  A check in progress is waited for only where that is expected of it
    /// (it agrees so far, and `cur` gives the same wherever the last check of the function
    /// looked, or, for a first check, of the function and those it calls); otherwise it is
    /// stopped.
    pub(super) fn find(&self, job: Job, cur: &Spec) -> Option<FuncOutcome> {
        let mut st = self.lock();
        if let Some(out) = st.kept_for(job, cur, None) {
            self.found.fetch_add(1, Relaxed);
            return Some(out);
        }
        let at = (st.tasks.iter()).position(|t| t.order.job == job && !t.dropped.load(Relaxed))?;
        let task = &st.tasks[at];
        let id = task.id;
        let expected = task.taken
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
        st.tasks[at].adopted = true;
        while st.tasks.iter().any(|t| t.id == id) {
            st = self.wake.wait(st).unwrap_or_else(|e| e.into_inner());
        }
        let out = st.kept_for(job, cur, Some(id));
        if out.is_some() {
            self.found.fetch_add(1, Relaxed);
        }
        out
    }

    /// A thread of the round makes a check itself, until the value returned is dropped.
    /// The checks of a round go first: where every thread is busy, a check made ahead that
    /// no round waits for is stopped (the last one started).
    pub(super) fn inline(&self) -> Inline<'_, 'a> {
        let mut st = self.lock();
        st.inline += 1;
        while st.inline + st.active() > self.cap {
            let free = |t: &Task| t.taken && !t.adopted && !t.dropped.load(Relaxed);
            let Some(at) = (0..st.tasks.len()).rev().find(|&at| free(&st.tasks[at])) else {
                break;
            };
            st.drop_task(at);
        }
        Inline(self)
    }

    /// A thread of the round made the check `order`, which read `reads` of its obligations.
    pub(super) fn made(&self, order: &Order, reads: Arc<Reads>, answer: &Answer) {
        let mut st = self.lock();
        st.last.insert(order.job, reads.clone());
        if answer.whole() {
            let kept = Kept {
                id: 0,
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

    /// Round `index` of the pass (from 0) starts, with the checks `jobs`.
    pub(super) fn round_starts(&self, index: usize, jobs: &[Job]) {
        let mut st = self.lock();
        st.now = Some(Now {
            index,
            jobs: jobs.to_vec(),
            found: HashMap::new(),
        });
        st.news += 1;
        drop(st);
        self.wake.notify_all();
    }

    /// The round in progress has the result `out` for its check `job` (`slow`: the clock
    /// cut it short).
    pub(super) fn settled(&self, job: Job, out: &FuncOutcome, slow: bool) {
        if !self.plans {
            return;
        }
        let mut st = self.lock();
        if let Some(now) = &mut st.now {
            now.found.insert(job, (out.copy(), slow));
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
                    .map(|(out, slow)| (out.expect("a plain round").copy(), *slow))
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
    /// pass, numbered `round` in the log, has the checks `jobs` under the obligations
    /// `cur`, each with the time limit `limit` gives it.  The result of each check that
    /// has one, with whether the clock cut it short; None: nothing more is foreseen.
    ///
    /// The rounds that have ended give what they gave; the round in progress what it has
    /// so far; the rounds after it what was made ahead, and what is not made is started.
    /// `open` names the functions whose checks are in progress, which the rounds take as
    /// checked: what they find is not known, and nothing is assumed of it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn foresee(
        &self,
        look: &mut Look,
        open: &mut HashSet<String>,
        index: usize,
        round: usize,
        jobs: &[Job],
        cur: &Arc<Spec>,
        limit: &dyn Fn(&Job) -> (Duration, Option<Duration>),
    ) -> Option<Vec<(Option<FuncOutcome>, bool)>> {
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
                    .map(|(out, slow)| (Some(out.copy()), *slow))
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
                    Some((out, slow)) => (Some(out.copy()), *slow),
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
            if let Some(out) = st.kept_for(*job, cur, None) {
                found.push((Some(out), false));
                continue;
            }
            found.push((None, false));
            waits(look, job);
            let made = (st.tasks.iter()).position(|t| t.order.job == *job && !t.dropped.load(Relaxed));
            if let Some(at) = made {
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
            st.ids += 1;
            let id = st.ids;
            look.wanted.insert(id);
            st.tasks.push(Task {
                id,
                order: Order {
                    job: *job,
                    spec: Arc::new(spec),
                    limit,
                    share_of,
                    round,
                    ahead: true,
                },
                reads,
                dropped: Arc::new(AtomicBool::new(false)),
                taken: false,
                adopted: false,
            });
        }
        // (A round that has no result to go on from foresees nothing more.)
        found.iter().any(|f| f.0.is_some()).then_some(found)
    }

    /// Foresee the rounds, on this thread, until the pass is over: `foresee` runs the
    /// rounds from the start of the pass, making nothing ([`Ahead::foresee`]), each time
    /// something changed that they go by.  The threads that make the checks ahead are
    /// started in `scope` as there is work for them.
    pub(super) fn plan<'s>(&'s self, scope: &'s std::thread::Scope<'s, '_>, foresee: impl Fn(&mut Look)) {
        let mut seen = 0;
        loop {
            let mut st = self.lock();
            // (For tests: not before the check that is held waits.)
            let held = |st: &State| self.hold.is_none() || st.held > 0 || st.released;
            while !st.over && (st.news == seen || st.troubled || !held(&st)) {
                st = (self.wake.wait_timeout(st, TICK)).unwrap_or_else(|e| e.into_inner()).0;
                if self.no_room() {
                    st.drop_all(false);
                }
            }
            if st.over {
                return;
            }
            seen = st.news;
            if self.no_room() {
                st.drop_all(false);
                continue;
            }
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
            if !look.stale && st.log.len() == look.ended {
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

    /// Whether nothing is to be made ahead now: the run is short of memory under a limit,
    /// or its deadline is reached.
    fn no_room(&self) -> bool {
        crate::mem::short() || run_deadline_reached(self.run.opts)
    }

    /// Make checks ahead, on this thread, until the pass is over.
    fn work(&self) {
        loop {
            let mut st = self.lock();
            let (id, order, reads, dropped) = loop {
                if st.over {
                    return;
                }
                let room = st.inline + st.active() < self.cap.min(crate::mem::parallel_capacity()) && !self.no_room();
                let next = (st.tasks.iter_mut()).find(|t| !t.taken && !t.dropped.load(Relaxed));
                if room && let Some(task) = next {
                    task.taken = true;
                    break (task.id, task.order.clone(), task.reads.clone(), task.dropped.clone());
                }
                st = (self.wake.wait_timeout(st, TICK)).unwrap_or_else(|e| e.into_inner()).0;
            };
            drop(st);
            let job = start_job();
            // (A check that fails here is one that a round makes itself if it comes to
            // need it, and fails there as it would have.)
            let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                make(&self.run, &order, Some(&dropped), || ())
            }));
            drop(job);
            let mut st = self.lock();
            st.tasks.retain(|t| t.id != id);
            if let Ok(answer) = made {
                st.last.insert(order.job, reads.clone());
                if !dropped.load(Relaxed) && answer.whole() {
                    let kept = Kept {
                        id,
                        spec: order.spec.clone(),
                        reads,
                        out: answer.out,
                    };
                    st.keep(order.job, kept);
                }
            }
            st.news += 1;
            drop(st);
            self.wake.notify_all();
        }
    }
}
