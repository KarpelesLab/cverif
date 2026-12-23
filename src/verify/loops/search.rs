//! Paths steered round the loops of a function.
//!
//! Induction guesses its cut points and relations from a path that goes round the loops: a
//! whole path (`explore`), or the start of one that stops on its second arrival at a loop
//! (`explore_prefix`).  Searched for blindly (every path up to some depth, the last decisions
//! varied first) such a path costs as much as the paths tried before it, and in a function
//! with much to do before or after its loops the budget goes before one is found.  The
//! source's control-flow graph says where to go instead: at each conditional branch of the
//! function's own body the source takes the way nearer the next goal (`c::exec::Steer`) — the
//! first block of a loop, as many times as the path is to go round it — and, for a whole path,
//! once the goals are reached, the way nearer a return.  A call of a function that does not
//! return ends the way (`halts`).  A path that does not get there (a way the conditions before
//! rule out) is tried again from a decision where the other way led there too, those before it
//! replayed, a few times.  The blind search remains for what steering does not find.
//!
//! The branches are decided by an input that takes the path (`sampled`): the binary's, which
//! test what the source's did, then cost no question to the prover.
//!
//! Steering only chooses which path is run.  The paths are ordinary ones, judged as the blind
//! search judges its own, and like those they prove nothing: they show where to cut and what
//! to guess, and the proof checks every guess on every path of the base case and the step.

use super::joins::distances;
use super::*;
use crate::c::exec::Steer;

/// Paths tried per set of goals: the first, and again from its open decisions.
const TRIES: usize = 6;

/// Branch decisions a steered path may make (a whole one goes to the end of the function) in
/// a function with few loops and branches: see `Guide::depth`.
const DEPTH: usize = 160;

/// Branch decisions a steered path may make beyond one per branch of the source (see
/// `Guide::depth`): for the rounds it is to go, and for the branches of the binary that test
/// what the source did not.
const SLACK: usize = 32;

/// Arrivals at a loop beyond those wanted after which a steered path is given up (see
/// `Steer::spin`): it goes round a loop whose way out depends on a branch nothing steers,
/// and is tried again with the first such branch after the goals the other way.
const SPIN: usize = 3;

/// The input a steered path starts from (see `sampled`).
const SEED: u64 = 0x5eed_1000;

/// Most arrivals at one loop a long path is steered to (see `steered`): what shows the
/// period of a loop unrolled sixteen times that runs its remainder first.
const ARRIVALS: usize = 33;

/// Run `f` as a sample: each branch is decided by an input that takes the path so far
/// (`Ctx::sample_model`, found again only where steering wants the other way, or where a
/// condition added since does not hold for it; a branch nothing steers goes its way,
/// `Ctx::follow_model`), so that the branches of the binary, which test what the source's
/// did, cost no question to the prover; with a solver of its own that gives up early (as
/// `joins::sample` does: a question it gives up on leaves the branch the input's way), and
/// with at most `cap` work.  Returns what `f` returned and the input the path ended with.
/// The same decisions and seed give the same path again.  The paths are only looked at
/// (`Ctx::no_compare`): a whole path would otherwise put the comparisons of both sides at
/// every call and at the return to that solver, which would give up on most.
pub(super) fn sampled<R>(
    ctx: &mut Ctx,
    seed: u64,
    cap: u64,
    f: impl FnOnce(&mut Ctx) -> R,
) -> (R, Option<Box<crate::term::Env>>) {
    let saved = (ctx.work_limit, ctx.max_terms, ctx.deadline);
    let left = saved.0.saturating_sub(ctx.work());
    let own = super::sample_prover(ctx);
    let since = own.counters();
    let before = (ctx.tm.len() as u64, ctx.prover.counters().3);
    let main = std::mem::replace(&mut ctx.prover, own);
    if crate::workprof::enabled() {
        crate::workprof::rebase(before, (ctx.tm.len() as u64, ctx.prover.counters().3));
    }
    // (the work of the samples' solver counts from where it is: the sample gets at most what is
    // left of the budget)
    ctx.set_budget(ctx.work().saturating_add(cap.min(left)), saved.1, saved.2);
    ctx.sample_model = Some((
        Box::new(crate::term::Env {
            seed,
            ..Default::default()
        }),
        0,
    ));
    ctx.follow_model = true;
    let compare = std::mem::replace(&mut ctx.no_compare, true);
    let r = f(ctx);
    ctx.no_compare = compare;
    ctx.follow_model = false;
    let model = ctx.sample_model.take().map(|m| m.0);
    let before = (ctx.tm.len() as u64, ctx.prover.counters().3);
    let own = std::mem::replace(&mut ctx.prover, main);
    super::keep_sample_prover(ctx, own, since);
    if crate::workprof::enabled() {
        crate::workprof::rebase(before, (ctx.tm.len() as u64, ctx.prover.counters().3));
    }
    ctx.set_budget(saved.0, saved.1, saved.2);
    (r, model)
}

/// Distances in the bodies of the function and of those it follows into: to each block, and
/// in its own body to a return.
struct Guide<'g> {
    p: &'g Program,
    chains: &'g Chains,
    fid: u32,
    succ: HashMap<u32, Vec<Vec<usize>>>,
    after: std::rc::Rc<Vec<u32>>,
    maps: HashMap<(u32, usize), std::rc::Rc<Vec<u32>>>,
    /// The branches of the source: of the function's body and, per call stack followed into,
    /// of the body of its innermost function (a way more of a `switch` counts as a branch).
    branches: usize,
}

/// A goal of a steered path (see `Steer::goals`) and its distances inside followed functions
/// (see `Steer::inner`).
type Goal = (
    (usize, std::rc::Rc<Vec<u32>>, bool),
    HashMap<usize, std::rc::Rc<Vec<u32>>>,
);

impl<'g> Guide<'g> {
    fn new(p: &'g Program, chains: &'g Chains, fid: u32) -> Option<Guide<'g>> {
        let body = p.funcs[fid as usize].body.as_ref()?;
        let rets: Vec<usize> = (0..body.blocks.len())
            .filter(|&b| matches!(body.blocks[b].term, Term::Ret(_)))
            .collect();
        let mut g = Guide {
            p,
            chains,
            fid,
            succ: HashMap::new(),
            after: std::rc::Rc::new(Vec::new()),
            maps: HashMap::new(),
            branches: 0,
        };
        g.branches = (chains.frames.iter())
            .filter_map(|f| p.funcs[f.last()?.fid as usize].body.as_ref())
            .flat_map(|b| &b.blocks)
            .map(|b| successors(&b.term).len().saturating_sub(1))
            .sum();
        g.after = std::rc::Rc::new(distances(g.succ_of(fid)?, &rets));
        Some(g)
    }

    /// The successors of the blocks of function `fid`.
    fn succ_of(&mut self, fid: u32) -> Option<&Vec<Vec<usize>>> {
        let p = self.p;
        let body = p.funcs[fid as usize].body.as_ref()?;
        // (a block that calls a function that does not return ends the path: no way on)
        Some(self.succ.entry(fid).or_insert_with(|| {
            (body.blocks.iter())
                .map(|b| if halts(p, b) { Vec::new() } else { successors(&b.term) })
                .collect()
        }))
    }

    /// The distance of every block of function `fid` to its block `b`.
    fn to(&mut self, fid: u32, b: usize) -> Option<std::rc::Rc<Vec<u32>>> {
        if let Some(m) = self.maps.get(&(fid, b)) {
            return Some(m.clone());
        }
        let m = std::rc::Rc::new(distances(self.succ_of(fid)?, &[b]));
        self.maps.insert((fid, b), m.clone());
        Some(m)
    }

    /// The goal of arriving at cut block `id` (see `Chains`): in the function's own body, the
    /// way to the block, or to the first call on the way to it; in each activation on the way,
    /// the way to the next call, or to the block.
    fn goal(&mut self, id: usize) -> Option<Goal> {
        let (k, blk) = (cut_chain(id), id & BLOCK_MASK);
        if k == 0 {
            return Some(((id, self.to(self.fid, blk)?, false), HashMap::new()));
        }
        let chains = self.chains;
        let (sites, frames) = (chains.sites.get(k)?, chains.frames.get(k)?);
        let own = self.to(self.fid, sites.first()?.block)?;
        let mut inner = HashMap::new();
        for i in 1..=sites.len() {
            let c = chains.sites.iter().position(|x| x[..] == sites[..i])?;
            let target = sites.get(i).map_or(blk, |s| s.block);
            inner.insert(c, self.to(frames.get(i)?.fid, target)?);
        }
        Some(((id, own, false), inner))
    }

    /// Branch decisions a steered path may make: one per branch of the source, `round` for
    /// the rounds it is to go (see `rounds`) and `SLACK` more; `DEPTH` where that is more.
    /// A path that goes once through a function with a polling loop after each of 200 writes
    /// decides 200 times, once at each loop it leaves, before it is back at the loop it is
    /// steered round or at the return; with a fixed limit no path of such a function got to
    /// its end.  The limit ends a path the steering does not get to its goals or to a return
    /// (a loop that is not a goal and whose way out the input does not take) before it has
    /// used the work it may.  Like every limit of the search it decides only which paths are
    /// looked at.
    fn depth(&self, round: usize) -> usize {
        DEPTH.max(self.branches + round + SLACK)
    }

    /// The branch decisions `arrivals` arrivals at loop `l` may take: for each, one per
    /// branch of the source inside the loop (those of functions called there not counted).
    fn rounds(&self, l: &CLoop, arrivals: usize) -> usize {
        let Some((_, body)) = self.chains.body(self.p, l.head) else {
            return 0;
        };
        let inside: usize = (l.inside.iter())
            .filter_map(|&b| body.blocks.get(b & BLOCK_MASK))
            .map(|b| successors(&b.term).len().saturating_sub(1))
            .sum();
        arrivals * inside
    }

    /// What the paths steered to one set of goals may use: `share` work together and `cap`
    /// each (see `steer_runs`), and the branch decisions of `depth` with `round`.  With
    /// `note`, one that stops at the branch decisions it may make is noted for the report
    /// (`Chains::steer_deep`): for the whole paths round one loop, the least a function with
    /// that loop can be asked for.  (A path round every loop in turn that stops there says
    /// nothing: the paths round each loop come after it.)
    fn allow(&self, share: u64, cap: u64, round: usize, note: bool) -> Allow<'g> {
        Allow {
            share,
            cap,
            depth: self.depth(round),
            deep: note.then_some(&self.chains.steer_deep),
        }
    }

    /// The block of the function's own body a goal is reached by way of.
    fn own_block(&self, id: usize) -> Option<usize> {
        match cut_chain(id) {
            0 => Some(id),
            k => Some(self.chains.sites.get(k)?.first()?.block),
        }
    }

    /// A steered path to arrive `rounds` times at the first of `blocks`, then at each of the
    /// others in turn, two more times than at the one before, up to two times four more (the
    /// pairing of loops with the binary's goes by how often each side arrives: loops gone
    /// round as often are not told apart).  None if one of them is not a block the steering
    /// can go to.  With `even`, `rounds` times at each of them: loops that go round as often
    /// as one another (the same count `n` for each, one after the other) cannot be gone round
    /// two more times each than the one before.
    fn steer(&mut self, blocks: &[usize], rounds: usize, whole: bool, even: bool) -> Option<Steer> {
        let mut goals = Vec::new();
        let mut inner = Vec::new();
        for (j, &b) in blocks.iter().enumerate() {
            let (g, m) = self.goal(b)?;
            for _ in 0..rounds + if even { 0 } else { 2 * (j % 3) } {
                goals.push(g.clone());
                inner.push(m.clone());
            }
        }
        let mut st = Steer::new(goals, self.after.clone());
        if whole {
            st = st.whole();
        }
        st.inner = inner;
        st.spin = SPIN;
        Some(st)
    }
}

/// What the paths of `steer_runs` may use.
struct Allow<'c> {
    /// Work, all together.
    share: u64,
    /// Work, each.
    cap: u64,
    /// Branch decisions, each (see `Guide::depth`).
    depth: usize,
    /// Where a path stopped by `depth` is noted, if it is (see `Guide::allow`).
    deep: Option<&'c std::cell::Cell<usize>>,
}

/// How a run of `steer_runs` ended.
enum Ended {
    /// A path wanted (`consider` said so).
    Done,
    /// The paths tried, none wanted; with the first that reached every goal and then ran
    /// out of its allowance (its decisions and seed), if any.
    Tried(Option<(Vec<bool>, u64)>),
}

/// Steered paths to `goals`, depth first over their open decisions, each passed to `consider`
/// (with the seed it was sampled from) until it says the path is wanted.  At most `TRIES`
/// paths, each with at most `cap` work and `depth` branch decisions, all together at most
/// `share` work (`allow`).  An error when the function's budget ran out.  With `again`, that
/// path alone (its decisions and seed, see `Ended::Tried`), run on from where its decisions
/// end.
#[allow(clippy::too_many_arguments)]
fn steer_runs<'a>(
    ctx: &mut Ctx,
    job: &Job<'a>,
    pre: &[T],
    steer: &Steer,
    ctl: &SegCtl,
    allow: Allow,
    again: Option<(Vec<bool>, u64)>,
    consider: &mut dyn FnMut(&mut Ctx, &SegEnd<'a>, u64) -> bool,
) -> Result<Ended, String> {
    let Allow {
        share,
        cap,
        depth,
        deep,
    } = allow;
    let debug = std::env::var_os("CVERIF_DEBUG_LOOPS").is_some();
    let what: Vec<String> = steer.goals.iter().map(|g| format!("{:x}", g.0)).collect();
    let what = what.join(" ");
    let saved = (ctx.work_limit, ctx.limits.max_depth);
    let w0 = ctx.work();
    let (mut tries, fixed) = match again {
        Some((d, seed)) => (vec![(d.clone(), d.len())], Some(seed)),
        None => (vec![(Vec::new(), 0)], None),
    };
    // (each branch tried the other way once)
    let mut flipped: HashSet<(usize, bool)> = HashSet::new();
    let mut runs = 0;
    let mut capped = None;
    let mut out = Ok(Ended::Tried(None));
    while let Some((decisions, from)) = tries.pop() {
        let used = ctx.work() - w0;
        if runs >= TRIES || used >= share || (fixed.is_some() && runs > 0) {
            break;
        }
        runs += 1;
        ctx.limits.max_depth = depth;
        ctx.decisions = decisions;
        ctx.steer_from = from;
        let seed = fixed.unwrap_or(SEED + runs as u64);
        let ctl = SegCtl {
            steer: Some(steer.clone()),
            ..ctl.clone()
        };
        let (r, _) = sampled(ctx, seed, cap.min(share - used), |ctx| {
            ctx.restart(pre);
            run_seg(ctx, job, &ctl)
        });
        ctx.steer_from = usize::MAX;
        ctx.steer = None;
        let taken = ctx.decisions[..ctx.pos.min(ctx.decisions.len())].to_vec();
        let open: Vec<(usize, usize)> = match r {
            Ok(end) => {
                let st = end.cx.steer.as_ref().expect("a steered path");
                let reached = st.next == st.goals.len();
                if debug {
                    eprintln!(
                        "steered to {what}: reached {} of {}, {} decisions {taken:?} free {:?}, work {}",
                        st.next,
                        st.goals.len(),
                        taken.len(),
                        ctx.free,
                        ctx.work() - w0
                    );
                }
                let open = st.open.clone();
                if consider(ctx, &end, seed) {
                    out = Ok(Ended::Done);
                    break;
                }
                if reached {
                    break;
                }
                open
            }
            Err(Stop::Truncated(why)) if why != "branch depth limit" && why != crate::c::exec::SPIN => {
                if debug {
                    eprintln!(
                        "steered to {what}: {why} ({} decisions {taken:?} free {:?}, work {}, {} terms, {:?} prover)",
                        taken.len(),
                        ctx.free,
                        ctx.work() - w0,
                        ctx.tm.len(),
                        ctx.prover.counters()
                    );
                }
                if saved.0 != u64::MAX && ctx.work() > saved.0 || why != "work limit" {
                    out = Err(why);
                    break;
                }
                // (else this path's allowance; one that reached every goal is kept, to be run
                // on with more if no other path is wanted, see `steered`)
                if ctx.goals_at.is_some() {
                    capped = Some((taken, seed));
                }
                break;
            }
            Err(e) => {
                if debug {
                    eprintln!("steered to {what}: {e:?}");
                }
                if let Some(deep) = deep
                    && matches!(&e, Stop::Truncated(why) if why == "branch depth limit")
                {
                    deep.set(depth);
                }
                open_from(ctx, from, &taken)
            }
        };
        for (p, b) in open {
            if p < from || p >= taken.len() || !flipped.insert((b, !taken[p])) {
                continue;
            }
            let mut again = taken[..p].to_vec();
            again.push(!taken[p]);
            tries.push((again, p + 1));
        }
    }
    ctx.limits.max_depth = saved.1;
    ctx.decisions.clear();
    match out {
        Ok(Ended::Tried(_)) => Ok(Ended::Tried(capped)),
        out => out,
    }
}

/// The decision a steered path that went wrong is tried again from, the other way: a path
/// that went round a loop without end (a branch nothing steers went the input's way every
/// time round, and the way out is not taken while it does): the first decision of that kind
/// after the goals were reached, else its last one, else the path's last decision.
fn open_from(ctx: &Ctx, from: usize, taken: &[bool]) -> Vec<(usize, usize)> {
    let free = |p: &usize| *p >= from && *p < taken.len();
    let at = ctx
        .goals_at
        .and_then(|g| ctx.free.iter().copied().filter(free).find(|&p| p >= g));
    at.or_else(|| ctx.free.iter().copied().rfind(free))
        .or_else(|| taken.len().checked_sub(1))
        .map(|p| (p, usize::MAX - p))
        .into_iter()
        .collect()
}

/// Whole paths steered round the function's loops (those of functions it follows into too:
/// all of them in the order they are reached from the entry, then each alone), `rounds`
/// times round each, each passed to `consider` until it says one is all that is wanted.  At
/// most half of what is left of the budget.  Returns whether one was wanted; an error when
/// the budget ran out.
///
/// A long path is wanted for the period of an unrolled loop, which shows where the binary
/// arrives a second time at the address it jumps back to (`loop_pairs_scored`): after as many
/// rounds of the source as the loop is unrolled, and as many again at most where it runs its
/// remainder first (gcc's `-funroll-loops` enters a chain of seven copies before its loop of
/// eight).  So a long path round one loop on which the binary did not go round a loop of its
/// own (`machine_rounds`, within `range`) is steered again to more arrivals, 5, 9, 17, at most
/// `ARRIVALS`, until it does, or no path arrives that often.  The blind search finds such a
/// path only for the loop its first decisions lead to, and the path round the other loops is
/// what their pairings are read off where the first one does not reach them
/// (`Explored::others`): a function that fills one of two ways, each with a loop of its own,
/// is proved with both cut.  (Only which paths are explored: what they show is checked.)
#[allow(clippy::too_many_arguments)]
pub(super) fn steered<'a>(
    ctx: &mut Ctx,
    job: &Job<'a>,
    chains: &Chains,
    pre: &[T],
    watch: &[usize],
    (loops, range): (&[CLoop], Code),
    long: bool,
    consider: &mut dyn FnMut(&mut Ctx, &SegEnd<'a>, u64) -> bool,
) -> Result<bool, String> {
    let Some(mut guide) = Guide::new(job.prog, chains, job.fid) else {
        return Ok(false);
    };
    // The loops nearest the entry first (by the way to them in the function's own body); a
    // loop the entry cannot reach is left out.
    // (distance from the entry, the block of the own body on the way, the loop's block)
    let mut all: Vec<(u32, usize, usize)> = Vec::new();
    for l in loops {
        let id = l.cands[0];
        let Some(own) = guide.own_block(id) else { continue };
        let d = guide
            .to(job.fid, own)
            .and_then(|m| m.first().copied())
            .unwrap_or(u32::MAX);
        if d != u32::MAX && guide.goal(id).is_some() && !all.iter().any(|x| x.2 == id) {
            all.push((d, own, id));
        }
    }
    all.sort_unstable();
    if all.is_empty() {
        return Ok(false);
    }
    // Four bytes per machine iteration are common in unrolled Rust
    // scans. Sample through the fifth body entry to see each back edge.
    let scans = long && paired_scans(job, loops);
    let rounds = if scans {
        5
    } else if long {
        3
    } else {
        2
    };
    // (all the loops one after the other, as far as each is reached from the one before)
    // (and whether each is gone round as often as the others)
    let mut sets: Vec<(Vec<usize>, bool)> = Vec::new();
    let mut chain = Vec::new();
    let mut prev = 0;
    for &(_, own, id) in &all {
        if guide
            .to(job.fid, own)
            .is_some_and(|m| m.get(prev).is_some_and(|&d| d != u32::MAX))
        {
            chain.push(id);
            prev = own;
        }
    }
    // Loops one after the other that count to the same bound (`for (j = n - 1; j >= 0; j--)`
    // several times over) are gone round as often as one another: no input takes the path
    // round each two more times than the one before, and a path steered to one of them alone
    // leaves the loops before it at their first test (with `n` zero, which leaves it at its
    // first test too).  Then the chain again with each loop gone round `rounds` times.  (Only
    // which path is explored: the pairings it shows are guesses the proof checks.)
    if chain.len() > 1 {
        if !scans {
            sets.push((chain.clone(), false));
        }
        sets.push((chain, true));
    } else {
        sets.push((chain, false));
    }
    if all.len() > 1 {
        sets.extend(all.iter().map(|x| (vec![x.2], false)));
    }
    let share = ctx.work_limit.saturating_sub(ctx.work()) / 2;
    let w0 = ctx.work();
    let ctl = SegCtl {
        chains: &chains.sites,
        c_cuts: watch,
        visits: long,
        ..Default::default()
    };
    // (the first path that reached every goal and ran out of its allowance on its way to a
    // return, with its goals and the decisions of its rounds)
    let mut capped: Option<((Vec<bool>, u64), Steer, usize)> = None;
    for (blocks, even) in sets {
        let one = match blocks[..] {
            [b] => loops.iter().find(|l| l.cands[0] == b),
            _ => None,
        };
        // (the arrivals wanted at each loop: more of them round one loop alone while the
        // binary has not gone round, see above)
        let mut arrivals = rounds;
        loop {
            let left = share.saturating_sub(ctx.work() - w0);
            let Some(steer) = guide.steer(&blocks, arrivals, true, even) else {
                break;
            };
            // (one path at most a third of the share)
            // (A path round one loop may make the decisions of its rounds too.  One round
            // every loop in turn is for a function with few loops: where they are many, it
            // would be several times as long as the paths round one loop each, which are what
            // is used then, and one to more arrivals than it may make decisions is not run.)
            let round = one.map_or(0, |l| guide.rounds(l, steer.goals.len()));
            let allow = guide.allow(left, share / 3, round, one.is_some());
            if steer.goals.len() > allow.depth {
                break;
            }
            // (whether a path arrived as often as wanted, and the most the binary went round
            // on such a path)
            let mut shown: Option<usize> = None;
            let ended = steer_runs(ctx, job, pre, &steer, &ctl, allow, None, &mut |ctx, end, seed| {
                if end.cx.steer.as_ref().is_some_and(|st| st.next == st.goals.len()) {
                    shown = shown.max(Some(machine_rounds(end, range).0));
                }
                consider(ctx, end, seed)
            })?;
            match ended {
                Ended::Done => return Ok(true),
                Ended::Tried(c) => {
                    if capped.is_none() {
                        capped = c.map(|c| (c, steer, round));
                    }
                }
            }
            if !long || one.is_none() || !shown.is_some_and(|n| n < 2) || arrivals >= ARRIVALS {
                break;
            }
            arrivals = (2 * arrivals - 1).min(ARRIVALS);
        }
    }
    // None wanted, and a path went round the loops as wanted but cost more than its allowance
    // after that (every way to a return goes through a copy whose length the input decides,
    // say; how much that costs depends on what the solver can tell about the pointers, which
    // depends on what it was asked before): that path again, run on from where it stopped,
    // with half of what is left of the budget.  The samples' solver kept what it found on the
    // way there, so it goes on about where it stopped.  Otherwise the blind search takes all
    // that is left looking for what this path nearly is.  (Only which path is explored: it
    // proves nothing, see the module comment.)
    if let Some((again, steer, round)) = capped {
        let left = ctx.work_limit.saturating_sub(ctx.work()) / 2;
        let allow = guide.allow(left, left, round, false);
        if let Ended::Done = steer_runs(ctx, job, pre, &steer, &ctl, allow, Some(again), consider)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A path prefix steered to arrive twice at cut block `target` of loop `of` (see `Chains`),
/// run as `explore_prefix` runs its own (`ctl`), passed to `consider` until it says it is
/// wanted.  At most a quarter of what is left of the budget.  None when the budget ran out.
pub(super) fn steered_prefix<'a>(
    ctx: &mut Ctx,
    job: &Job<'a>,
    chains: &Chains,
    pre: &[T],
    (of, target): (&CLoop, usize),
    ctl: &SegCtl,
    consider: &mut dyn FnMut(&mut Ctx, &SegEnd<'a>, u64) -> bool,
) -> Option<bool> {
    let mut guide = Guide::new(job.prog, chains, job.fid)?;
    let steer = guide.steer(&[target], 2, false, false)?;
    let share = ctx.work_limit.saturating_sub(ctx.work()) / 4;
    let round = guide.rounds(of, steer.goals.len());
    let allow = guide.allow(share, share / 2, round, false);
    match steer_runs(ctx, job, pre, &steer, ctl, allow, None, consider) {
        Ok(Ended::Done) => Some(true),
        Ok(Ended::Tried(_)) => Some(false),
        Err(_) => None,
    }
}

/// Whether a statement of the block calls a function that does not return (`raise`, `abort`):
/// the source's path ends there, whatever the block's terminator says.
fn halts(p: &Program, b: &crate::c::ast::Block) -> bool {
    b.ops.iter().any(|op| {
        let crate::c::ast::OpKind::Eval(e) = &op.kind else {
            return false;
        };
        let mut e = e;
        while let EK::Cast(x) = &e.kind {
            e = x;
        }
        let EK::Call(callee, _) = &e.kind else {
            return false;
        };
        let EK::Addr(f) = &callee.kind else { return false };
        let EK::Func(id) = f.kind else { return false };
        let name = &p.funcs[id as usize].name;
        crate::c::exec::NORETURN.contains(&&**name) || p.noreturn.contains(name)
    })
}

/// Cover the arms of a loop with a comparison in a search in its body.
/// The comparison's back edge and its early exit tend to produce opposite
/// answers, and repeating the early exit can take both paths of a flag
/// test in the caller. The goals only pick an input to sample.
pub(super) fn arms(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    outer: &CLoop,
    inner: &[CLoop],
) -> Option<(Explored, [usize; 4])> {
    let search = inner.iter().find(|l| chains.sites[cut_chain(l.head)].len() == 1)?;
    let compare = inner.iter().find(|l| chains.sites[cut_chain(l.head)].len() == 2)?;
    let [site, call] = chains.sites[cut_chain(compare.head)].as_slice() else {
        return None;
    };
    if chains.sites[cut_chain(search.head)] != [*site] || !outer.inside.contains(&site.block) {
        return None;
    }
    let (_, body) = chains.body(job.prog, outer.head)?;
    let Term::Br(_, a, b) = body.blocks[site.block].term else {
        return None;
    };
    let (pass, first, later) = [(a, b), (b, a)].into_iter().find_map(|(pass, other)| {
        let test = &body.blocks[other];
        let Term::Br(_, first, later) = test.term else {
            return None;
        };
        (test.ops.is_empty() && [pass, first, later].iter().all(|x| outer.inside.contains(x)))
            .then_some((pass, first, later))
    })?;
    let (_, test) = chains.body(job.prog, search.head)?;
    let Term::Br(_, a, b) = test.blocks[call.block].term else {
        return None;
    };
    let inner_block = |b| (search.head & !BLOCK_MASK) | b;
    let inside = |x| search.inside.contains(&inner_block(x));
    if inside(a) == inside(b) {
        return None;
    }
    let next = inner_block(if inside(a) { a } else { b });
    let (_, cmp) = chains.body(job.prog, compare.head)?;
    let local = compare.local();
    let latch = *local
        .inside
        .iter()
        .find(|&&x| matches!(cmp.blocks[x].term, Term::Jump(y) if y == local.head))?;
    let exit = local.inside.iter().filter(|&&x| x != local.head).find_map(|&x| {
        successors(&cmp.blocks[x].term)
            .into_iter()
            .find(|s| !local.inside.contains(s))
    })?;
    let at = |x| (compare.head & !BLOCK_MASK) | x;
    // Before the loop take the else arms where they too lead to the
    // loop. The blind search starts with the then arms, which can
    // specialise an argument to a constant instead of a symbolic value.
    let mut guide = Guide::new(job.prog, chains, job.fid)?;
    let distance = guide.to(job.fid, outer.head)?;
    let mut goals = Vec::new();
    let mut b = 0;
    let mut seen = HashSet::new();
    while b != outer.head && seen.insert(b) {
        let mut succ = successors(&body.blocks[b].term);
        succ.retain(|&n| distance[n] != u32::MAX);
        b = *succ.last()?;
        if succ.len() == 2 {
            goals.push(b);
        }
    }
    goals.extend([at(latch), at(exit), first, at(exit), later]);
    let arms = [pass, next, first, later];
    let mut watch = goals.clone();
    watch.extend(arms);
    watch.sort_unstable();
    watch.dedup();
    let steer = guide.steer(&goals, 1, true, true)?;
    let ctl = SegCtl {
        chains: &chains.sites,
        c_cuts: &watch,
        ..Default::default()
    };
    let share = ctx.work_limit.saturating_sub(ctx.work()) / BLIND_SHARE;
    let mut found = None;
    steer_runs(
        ctx,
        job,
        pre,
        &steer,
        &ctl,
        guide.allow(share, share, 0, false),
        None,
        &mut |ctx, end, seed| {
            if !arms.iter().all(|&x| end.cx.cut_snaps.iter().any(|s| s.block == x)) {
                return false;
            }
            found = Some((
                ctx.decisions[..ctx.pos].to_vec(),
                seed,
                end.m.leaders.clone(),
                end.m.back_targets.clone(),
            ));
            true
        },
    )
    .ok()?;
    let (dec, seed, mut targets, back) = found?;
    targets.retain(|&p| chains.range.contains(p));
    // The sampled path can fall through a join reached by a branch
    // on another path, so it is absent from the observed leaders.
    targets.extend(flow::join_targets(job.image, chains.range));
    let saved = std::mem::replace(&mut ctx.no_compare, true);
    let ex = replay(ctx, job, chains, pre, &watch, dec, back, &mut targets, Some(seed));
    ctx.no_compare = saved;
    let ex = ex.ok()?;
    Some((ex, arms))
}
