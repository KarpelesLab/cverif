//! Loops in `--compare` mode, proved by induction: machine loop against machine loop.
//!
//! The same rule as for a source against a binary (see `verify::loops`), with the old image in
//! the place of the source.  A loop head of each image is paired (a *cut point*), and a relation
//! between the two machine states there is proved to hold whenever both first arrive and to be
//! preserved by every round of the two loops, with the same observable effects on both sides in
//! between.  The relation says which registers and frame slots of the old code keep their value,
//! which ones of the new code hold the value of a location of the old code (or a linear
//! function of it, for counters that move in other steps), and a few facts about the values
//! (alignment and remaining distance of the counters of an unrolled loop).  One round of one
//! loop may be several of the other (a rolled loop against an unrolled one); a remainder loop
//! that one side runs after it leaves its loop is followed to the return.
//!
//! World memory is either untouched by the loops (both sides keep what they had at the first
//! arrival) or proved equal at every arrival, and then unknown but the same on both sides at the
//! start of a round — which is only right when the two images start with the same data, so the
//! latter is only used when they do.  Any difficulty makes the attempt fail; nothing found here
//! is reported as a difference.

// Both sides are indexed by number throughout.
#![allow(clippy::needless_range_loop)]

use super::*;
use crate::sym::Mem;
use crate::thumb::exec::MachSnap;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Reg(u8),
    /// A floating-point register (s0-s31): the step must not take them to keep their values
    /// at entry unless the relation says so.
    FReg(u8),
    /// A frame slot: offset from the stack pointer at entry, size.
    Slot(i64, u8),
}

#[derive(Clone, Debug)]
enum Cand {
    /// Keeps this value.
    Inv(T),
    /// Holds the value of location `.0` of the old code.
    Rel(usize),
    /// Holds `a * (location .0 of the old code) + b`.
    Lin(usize, u64, T),
}

#[derive(Clone, Debug)]
struct Loc {
    place: Place,
    cands: Vec<Cand>,
    active: usize,
}

/// A fact about values at the cut point: (side, location) pairs.
#[derive(Clone, Copy, Debug, PartialEq)]
enum VFact {
    Ult((usize, usize), (usize, usize)),
    Ule((usize, usize), (usize, usize)),
    /// `a & mask == c`.
    Low((usize, usize), u64, u64),
    /// `(b - a) & mask == c`.
    DiffLow((usize, usize), (usize, usize), u64, u64),
    /// `b - a >= d`.
    Gap((usize, usize), (usize, usize), u64),
}

struct Cut {
    pc: [u32; 2],
    lead: [usize; 2],
    ratio: [usize; 2],
    locs: [Vec<Loc>; 2],
    vfacts: Vec<VFact>,
    /// World memory is not modified in the loops: both sides keep their memory of the first arrival.
    world_same: bool,
    /// The two images start with the same data: unknown memory may be the same on both sides.
    data_same: bool,
    world: [Vec<crate::sym::Write>; 2],
    epoch: [u32; 2],
    fail: [BTreeSet<usize>; 2],
    fail_v: BTreeSet<usize>,
    fail_world: bool,
    grew: bool,
}

fn fail(what: &str) -> Stop {
    Stop::Unsupported(format!("loop proof: {what}"))
}

/// What a recorded run leaves behind.
#[derive(Default)]
pub(super) struct Recorded {
    pub snaps: [Vec<MachSnap>; 2],
    pub targets: [Vec<u32>; 2],
    pub visits: [HashMap<u32, u32>; 2],
}

fn read(ctx: &mut Ctx, job: &Job, side: usize, (regs, fregs): (&[T; 16], &[T; 32]), mem: &Mem, place: Place) -> T {
    match place {
        Place::Reg(r) => regs[r as usize],
        Place::FReg(r) => fregs[r as usize],
        Place::Slot(off, size) => {
            let a = ctx.tm.add_const(job.regs[0][13], off as u64);
            let data = job.sp.data(side).clone();
            let mut init = image_init(&data, mem.epoch, None);
            ctx.mem_read(mem, a, size, &mut init)
        }
    }
}

/// Frame slots written so far: (offset, size).  None if a write is at an unknown offset or
/// outside the frame.
fn slots(ctx: &mut Ctx, job: &Job, mem: &Mem) -> Option<Vec<(i64, u8)>> {
    let sp0 = job.regs[0][13];
    let mut out = Vec::new();
    // (The frame is the only base allowed: asked first, so that which terms `const_diff`
    // builds does not depend on a hashed map's order.)
    if mem.private.keys().any(|b| *b != sp0) {
        return None;
    }
    if let Some(log) = mem.private.get(&sp0) {
        for w in log {
            let d = ctx.tm.const_diff(w.addr, sp0)?;
            out.push((d as u32 as i32 as i64, w.size));
        }
    }
    Some(out)
}

/// Add a location for every slot not yet covered.  Returns whether any was added.
fn cover(locs: &mut Vec<Loc>, found: &[(i64, u8)]) -> bool {
    let mut grew = false;
    for &(off, size) in found {
        let covered = (off..off + size as i64).all(|b| {
            locs.iter()
                .any(|l| matches!(l.place, Place::Slot(o, s) if b >= o && b < o + s as i64))
        });
        if covered {
            continue;
        }
        // Whole aligned words where possible, single bytes otherwise.
        for b in off..off + size as i64 {
            let taken = locs
                .iter()
                .any(|l| matches!(l.place, Place::Slot(o, s) if b >= o && b < o + s as i64));
            if taken {
                continue;
            }
            let word = b & 3 == 0
                && b + 4 <= off + size as i64
                && !locs
                    .iter()
                    .any(|l| matches!(l.place, Place::Slot(o, s) if o < b + 4 && b < o + s as i64));
            let place = if word { Place::Slot(b, 4) } else { Place::Slot(b, 1) };
            if word || !locs.iter().any(|l| l.place == place) {
                locs.push(Loc {
                    place,
                    cands: Vec::new(),
                    active: 0,
                });
                grew = true;
            }
        }
    }
    grew
}

fn expected(ctx: &mut Ctx, cand: &Cand, old: &[T]) -> T {
    match cand {
        Cand::Inv(v) => *v,
        Cand::Rel(j) => old[*j],
        Cand::Lin(j, a, b) => {
            let s = ctx.tm.scale(old[*j], *a);
            ctx.tm.add(s, *b)
        }
    }
}

fn vfact_cond(ctx: &mut Ctx, f: VFact, vals: &[Vec<T>; 2]) -> T {
    let v = |r: (usize, usize)| vals[r.0][r.1];
    let k = |ctx: &mut Ctx, c: u64| ctx.tm.konst(32, c);
    match f {
        VFact::Ult(a, b) => ctx.tm.ult(v(a), v(b)),
        VFact::Ule(a, b) => ctx.tm.ule(v(a), v(b)),
        VFact::Low(a, mask, c) => {
            let m = k(ctx, mask);
            let x = ctx.tm.and(v(a), m);
            let c = k(ctx, c);
            ctx.tm.eq(x, c)
        }
        VFact::DiffLow(a, b, mask, c) => {
            let d = ctx.tm.sub(v(b), v(a));
            let m = k(ctx, mask);
            let x = ctx.tm.and(d, m);
            let c = k(ctx, c);
            ctx.tm.eq(x, c)
        }
        VFact::Gap(a, b, d) => {
            let x = ctx.tm.sub(v(b), v(a));
            let d = k(ctx, d);
            ctx.tm.ule(d, x)
        }
    }
}

/// Facts that hold at both arrivals of the explored path (`env`, a model of it), on one side:
/// see `verify::loops::guess_vfacts`.
#[allow(clippy::too_many_arguments)]
fn guess_vfacts(
    ctx: &mut Ctx,
    job: &Job,
    side: usize,
    locs: &[Loc],
    v1: &[T],
    v2: &[T],
    env: &Env,
    out: &mut Vec<VFact>,
) {
    let start = out.len();
    // Registers that keep the caller's value and stack addresses say nothing about the loop;
    // floating-point values are not counters.
    let idx: Vec<usize> = (0..v1.len())
        .filter(|&i| !matches!(locs[i].place, Place::FReg(_)))
        .filter(|&i| ctx.tm.width(v1[i]) == 32 && ctx.tm.width(v2[i]) == 32)
        .filter(|&i| {
            !job.regs[side][4..15].contains(&v1[i])
                && !job.stack.iter().any(|w| w.1 == v1[i])
                && !ctx.mentions_private(v1[i])
        })
        .collect();
    let mut memo = HashMap::new();
    let vals: Vec<(u64, u64)> = idx
        .iter()
        .map(|&i| {
            (
                ctx.tm.eval(v1[i], env, &mut memo) & 0xffff_ffff,
                ctx.tm.eval(v2[i], env, &mut memo) & 0xffff_ffff,
            )
        })
        .collect();
    for (a, &x) in idx.iter().enumerate() {
        let Some(d) = ctx.tm.const_diff(v2[x], v1[x]).map(|d| d & 0xffff_ffff) else {
            continue;
        };
        if d == 0 {
            continue;
        }
        let mask = (1u64 << d.trailing_zeros().min(16)) - 1;
        let step = d.min(d.wrapping_neg() & 0xffff_ffff);
        let (x1, x2) = vals[a];
        if mask != 0 && x1 & mask == x2 & mask {
            out.push(VFact::Low((side, x), mask, x1 & mask));
        }
        for (b, &y) in idx.iter().enumerate() {
            if v1[y] != v2[y] || ctx.tm.as_const(v1[y]).is_some() && mask == 0 {
                continue;
            }
            let (y1, y2) = vals[b];
            let (xr, yr) = ((side, x), (side, y));
            if mask != 0 && y1.wrapping_sub(x1) & mask == y2.wrapping_sub(x2) & mask {
                out.push(VFact::DiffLow(xr, yr, mask, y1.wrapping_sub(x1) & mask));
            }
            if x1 < y1 && x2 < y2 {
                out.push(VFact::Ult(xr, yr));
                if y1 - x1 >= step && y2 - x2 >= step {
                    out.push(VFact::Gap(xr, yr, step));
                }
            }
            if x1 <= y1 && x2 <= y2 {
                out.push(VFact::Ule(xr, yr));
            }
            if y1 < x1 && y2 < x2 {
                out.push(VFact::Ult(yr, xr));
                if x1 - y1 >= step && x2 - y2 >= step {
                    out.push(VFact::Gap(yr, xr, step));
                }
            }
            if y1 <= x1 && y2 <= x2 {
                out.push(VFact::Ule(yr, xr));
            }
        }
    }
    out.truncate(start + 32);
}

/// One complete path on which both loops go round, replayed with their heads watched.
fn explore(ctx: &mut Ctx, job: &Job, pre: &[T], ranges: [(u32, u32); 2]) -> Option<(Recorded, Option<Box<Env>>)> {
    let mut facts = Facts::default();
    let mut best: Option<(usize, Vec<bool>, [Vec<u32>; 2])> = None;
    for depth in [12usize, 20] {
        ctx.limits.max_depth = depth;
        ctx.decisions.clear();
        for _ in 0..48 {
            ctx.restart(pre);
            let rec = RefCell::new(Recorded::default());
            let ctl = SegCtl {
                visits: true,
                record: Some(&rec),
                ..Default::default()
            };
            if let Ok(None) = run_seg(ctx, job, &mut facts, &ctl) {
                let rec = rec.into_inner();
                let mut rounds = [0usize; 2];
                let mut all = 0usize;
                let mut targets: [Vec<u32>; 2] = Default::default();
                for side in 0..2 {
                    targets[side] = rec.targets[side]
                        .iter()
                        .copied()
                        .filter(|&a| a >= ranges[side].0 && a < ranges[side].1)
                        .collect();
                    rounds[side] = targets[side]
                        .iter()
                        .map(|t| rec.visits[side].get(t).copied().unwrap_or(0) as usize)
                        .max()
                        .unwrap_or(0);
                    all += targets[side]
                        .iter()
                        .map(|t| (rec.visits[side].get(t).copied().unwrap_or(0) as usize).min(3))
                        .sum::<usize>();
                }
                // Every loop of both sides going round several times (an unrolled loop and its
                // remainder loop alike): the whole budget of paths is searched for the best.
                let score = 100 * (rounds[0].min(3) + rounds[1].min(3)) + all;
                if rounds.iter().all(|&r| r >= 2) && best.as_ref().is_none_or(|b| score > b.0) {
                    best = Some((score, ctx.decisions[..ctx.pos].to_vec(), targets));
                }
            }
            if !ctx.next_path() {
                break;
            }
        }
    }
    let (_, decisions, targets) = best?;
    ctx.limits.max_depth = decisions.len();
    ctx.decisions = decisions;
    ctx.restart(pre);
    let rec = RefCell::new(Recorded::default());
    let ctl = SegCtl {
        cuts: [&targets[0], &targets[1]],
        record: Some(&rec),
        ..Default::default()
    };
    if !matches!(run_seg(ctx, job, &mut facts, &ctl), Ok(None)) {
        return None;
    }
    let f = ctx.tm.fals();
    let r = ctx.check(f);
    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
        eprintln!(
            "explore model: {:?} pc {:?}",
            r.as_ref().map_err(|e| e.as_ref().map(|e| e.syms.len())),
            ctx.pc.iter().map(|&c| ctx.tm.show(c)).collect::<Vec<_>>()
        );
    }
    let env = match r {
        Err(Some(env)) => Some(env),
        _ => None,
    };
    Some((rec.into_inner(), env))
}

/// The arrivals of side `of` that correspond to the first two arrivals of the other side:
/// those at which the most registers of the other side hold a value this side has in a
/// register too.
fn align(snaps: &[Vec<&MachSnap>; 2], of: usize) -> Option<(usize, usize)> {
    let other = 1 - of;
    let mut best = Vec::new();
    for m in snaps[other].iter().take(2) {
        let score = |s: &MachSnap| (0..13).filter(|&r| s.regs[..13].contains(&m.regs[r])).count();
        let scores: Vec<usize> = snaps[of].iter().map(|s| score(s)).collect();
        let top = *scores.iter().max()?;
        let hits: Vec<usize> = (0..scores.len()).filter(|&i| scores[i] == top).collect();
        if top == 0 || hits.len() != 1 {
            return None;
        }
        best.push(hits[0]);
    }
    (best.len() == 2).then(|| (best[0], best[1]))
}

#[allow(clippy::too_many_arguments)]
fn build_cut(
    ctx: &mut Ctx,
    job: &Job,
    rec: &Recorded,
    env: Option<&Env>,
    pc: [u32; 2],
    lead: [usize; 2],
    ratio: [usize; 2],
    data_same: bool,
) -> Option<Cut> {
    let mut first: Vec<&MachSnap> = Vec::new();
    let mut second: Vec<&MachSnap> = Vec::new();
    for side in 0..2 {
        let all: Vec<&MachSnap> = rec.snaps[side].iter().filter(|s| s.pc == pc[side]).collect();
        first.push(all.get(lead[side] - 1)?);
        second.push(all.get(lead[side] - 1 + ratio[side])?);
    }
    let mut locs: [Vec<Loc>; 2] = Default::default();
    for side in 0..2 {
        locs[side] = (0..15)
            .map(Place::Reg)
            .chain((0..32).map(Place::FReg))
            .map(|place| Loc {
                place,
                cands: Vec::new(),
                active: 0,
            })
            .collect();
        for s in [first[side], second[side]] {
            let found = slots(ctx, job, &s.mem)?;
            cover(&mut locs[side], &found);
        }
    }
    let vals = |ctx: &mut Ctx, side: usize, s: &MachSnap, locs: &[Loc]| -> Vec<T> {
        locs.iter()
            .map(|l| read(ctx, job, side, (&s.regs, &s.fregs), &s.mem, l.place))
            .collect()
    };
    let a1 = vals(ctx, 0, first[0], &locs[0]);
    let a2 = vals(ctx, 0, second[0], &locs[0]);
    let b1 = vals(ctx, 1, first[1], &locs[1]);
    let b2 = vals(ctx, 1, second[1], &locs[1]);
    // A location of the old code keeps its value, or moves with another one (a copy of a
    // counter in a register; only with a later location — frame slots come after registers and
    // hold the variables of unoptimised code — so that the relation has no cycles).
    for i in 0..a1.len() {
        if a1[i] == a2[i] {
            locs[0][i].cands.push(Cand::Inv(a1[i]));
            continue;
        }
        let w = ctx.tm.width(a1[i]);
        for j in 0..a1.len() {
            if j <= i || a1[j] == a2[j] || ctx.tm.width(a1[j]) != w {
                continue;
            }
            if a1[j] == a1[i] && a2[j] == a2[i] {
                locs[0][i].cands.push(Cand::Rel(j));
                continue;
            }
            let (Some(di), Some(dj)) = (ctx.tm.const_diff(a2[i], a1[i]), ctx.tm.const_diff(a2[j], a1[j])) else {
                continue;
            };
            let (di, dj) = (crate::term::sext64(di, w), crate::term::sext64(dj, w));
            if dj == 0 || di % dj != 0 {
                continue;
            }
            let a = (di / dj) as u64 & crate::term::mask(w);
            let sc = ctx.tm.scale(a1[j], a);
            let b = ctx.tm.sub(a1[i], sc);
            locs[0][i].cands.push(Cand::Lin(j, a, b));
        }
    }
    for (i, l) in locs[1].iter_mut().enumerate() {
        if b1[i] == b2[i] {
            l.cands.push(Cand::Inv(b1[i]));
        }
        let w = ctx.tm.width(b1[i]);
        for j in 0..a1.len() {
            if ctx.tm.width(a1[j]) != w {
                continue;
            }
            if a1[j] == b1[i] && a2[j] == b2[i] {
                if a1[j] != a2[j] || b1[i] != b2[i] {
                    l.cands.push(Cand::Rel(j));
                }
                continue;
            }
            if w != 32 {
                continue;
            }
            let (Some(db), Some(da)) = (ctx.tm.const_diff(b2[i], b1[i]), ctx.tm.const_diff(a2[j], a1[j])) else {
                continue;
            };
            let (db, da) = (db as u32 as i32 as i64, da as u32 as i32 as i64);
            if da == 0 || db == 0 || db % da != 0 {
                continue;
            }
            let a = (db / da) as u64 & 0xffff_ffff;
            let s = ctx.tm.scale(a1[j], a);
            let b = ctx.tm.sub(b1[i], s);
            l.cands.push(Cand::Lin(j, a, b));
        }
    }
    let mut vfacts = Vec::new();
    if let Some(env) = env {
        guess_vfacts(ctx, job, 0, &locs[0], &a1, &a2, env, &mut vfacts);
        guess_vfacts(ctx, job, 1, &locs[1], &b1, &b2, env, &mut vfacts);
    }
    let same_log = |x: &[crate::sym::Write], y: &[crate::sym::Write]| {
        x.len() == y.len()
            && x.iter()
                .zip(y)
                .all(|(p, q)| p.addr == q.addr && p.size == q.size && p.val == q.val && p.guard == q.guard)
    };
    let world_same = (0..2)
        .all(|s| same_log(&first[s].mem.world, &second[s].mem.world) && first[s].mem.epoch == second[s].mem.epoch);
    Some(Cut {
        pc,
        lead,
        ratio,
        locs,
        vfacts,
        world_same,
        data_same,
        world: [first[0].mem.world.clone(), first[1].mem.world.clone()],
        epoch: [first[0].mem.epoch, first[1].mem.epoch],
        fail: Default::default(),
        fail_v: BTreeSet::new(),
        fail_world: false,
        grew: false,
    })
}

/// Both sides arrived: check the relation in the state reached.
fn arrive(ctx: &mut Ctx, job: &Job, cut: &mut Cut, p: &Pair) -> R<()> {
    if p.escaped.is_some() {
        return Err(fail(
            "the address of a stack object is known to a callee at the loop head",
        ));
    }
    for side in 0..2 {
        let Some(found) = slots(ctx, job, &p.m[side].mem) else {
            return Err(fail("a store at an unknown place of the frame"));
        };
        cut.grew |= cover(&mut cut.locs[side], &found);
    }
    if cut.grew {
        return Ok(());
    }
    let mut vals: [Vec<T>; 2] = Default::default();
    for side in 0..2 {
        let m = &p.m[side];
        vals[side] = cut.locs[side]
            .iter()
            .map(|l| read(ctx, job, side, (&m.regs, &m.fregs), &m.mem, l.place))
            .collect();
    }
    for side in 0..2 {
        for i in 0..cut.locs[side].len() {
            let got = vals[side][i];
            let l = &cut.locs[side][i];
            match l.cands.get(l.active) {
                Some(cand) => {
                    let want = expected(ctx, cand, &vals[0]);
                    if ctx.tm.width(want) != ctx.tm.width(got)
                        || !(want == got || {
                            let e = ctx.tm.eq(want, got);
                            ctx.implied(e)
                        })
                    {
                        cut.fail[side].insert(i);
                    }
                }
                None => {
                    if ctx.mentions_private(got) {
                        return Err(fail(
                            "a stack address changes in the loop in a way that is not understood",
                        ));
                    }
                }
            }
        }
    }
    for (k, &f) in cut.vfacts.iter().enumerate() {
        let c = vfact_cond(ctx, f, &vals);
        if !(ctx.tm.is_true(c) || ctx.implied(c)) {
            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                eprintln!("    fact {f:?} fails: {}", ctx.tm.show(c));
            }
            cut.fail_v.insert(k);
        }
    }
    if cut.world_same {
        let same = (0..2).all(|s| {
            let (x, y) = (&p.m[s].mem.world, &cut.world[s]);
            p.m[s].mem.epoch == cut.epoch[s]
                && x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|(a, b)| a.addr == b.addr && a.size == b.size && a.val == b.val)
        });
        if !same {
            cut.fail_world = true;
        }
    } else if !cut.data_same {
        return Err(fail(
            "the loops write memory and the two images start with different data",
        ));
    }
    // Otherwise `run_seg` proved the memory both sides wrote the same at the loop head.
    Ok(())
}

/// An arbitrary state satisfying the relation, with the conditions its facts state.
fn start_state(ctx: &mut Ctx, job: &Job, cut: &Cut, id: usize, facts: &mut Facts) -> SegInit {
    let tag = format!("bhv{id}");
    let mut vals: [Vec<T>; 2] = Default::default();
    let mut regs = [[ctx.tm.konst(32, 0); 16]; 2];
    // Every floating-point register is a location of the relation: each gets its value from it.
    let mut fregs = [[ctx.tm.konst(32, 0); 32]; 2];
    let mut mem: [Mem; 2] = Default::default();
    let fresh = 0x4000_0000 + ((id as u32) << 16);
    for side in 0..2 {
        if cut.world_same {
            mem[side].world = cut.world[side].clone();
            mem[side].epoch = cut.epoch[side];
        } else {
            mem[side].epoch = fresh;
        }
        let n = cut.locs[side].len();
        // The old code's locations that keep their value or are unknown first, then those
        // that move with one of them (one that moves with another still is left unknown: the
        // state is only more general).
        let mut have: Vec<Option<T>> = vec![None; n];
        for pass in 0..2 {
            for i in 0..n {
                let l = &cut.locs[side][i];
                let w = match l.place {
                    Place::Reg(_) | Place::FReg(_) => 32,
                    Place::Slot(_, s) => s * 8,
                };
                let cand = l.cands.get(l.active);
                let root = side == 1 || !matches!(cand, Some(Cand::Rel(_) | Cand::Lin(..)));
                if (pass == 0) != root {
                    continue;
                }
                let target = match cand {
                    Some(Cand::Rel(j) | Cand::Lin(j, ..)) => {
                        let src = if side == 0 { have[*j] } else { Some(vals[0][*j]) };
                        src.filter(|_| {
                            side == 1 || {
                                let t = &cut.locs[0][*j];
                                !matches!(t.cands.get(t.active), Some(Cand::Rel(_) | Cand::Lin(..)))
                            }
                        })
                    }
                    _ => None,
                };
                let v = match (cand, target) {
                    (Some(Cand::Inv(v)), _) => *v,
                    (Some(Cand::Rel(_)), Some(t)) => t,
                    (Some(Cand::Lin(_, a, b)), Some(t)) => {
                        let s = ctx.tm.scale(t, *a);
                        ctx.tm.add(s, *b)
                    }
                    _ => {
                        let v = ctx.named_sym(&format!("{tag}.{side}.{i}"), w);
                        // Conservatively, it may depend on every input word.
                        facts.inputs.insert(v, 0xff);
                        v
                    }
                };
                let v = if ctx.tm.width(v) == w {
                    v
                } else {
                    ctx.tm.resize(v, w, false)
                };
                have[i] = Some(v);
            }
        }
        for i in 0..n {
            let l = &cut.locs[side][i];
            let v = have[i].expect("every location has a value");
            vals[side].push(v);
            match l.place {
                Place::Reg(r) => regs[side][r as usize] = v,
                Place::FReg(r) => fregs[side][r as usize] = v,
                Place::Slot(off, size) => {
                    let a = ctx.tm.add_const(job.regs[0][13], off as u64);
                    ctx.mem_write(&mut mem[side], a, size, v);
                }
            }
        }
    }
    regs[0][15] = ctx.tm.konst(32, 0);
    regs[1][15] = regs[0][15];
    SegInit {
        pc: cut.pc,
        regs,
        fregs,
        mem,
        tag,
        first_call: 100_000 * (id + 1),
    }
}

/// Try to prove the function with the given cut point; the number of paths on success.
fn attempt(ctx: &mut Ctx, job: &Job, facts: &mut Facts, pre: &[T], cut: &mut Cut) -> R<usize> {
    ctx.limits.max_depth = 16;
    for round in 0..40 {
        let mut paths = 0;
        for step in [false, true] {
            if step && (cut.fail.iter().any(|f| !f.is_empty()) || !cut.fail_v.is_empty() || cut.fail_world || cut.grew)
            {
                break;
            }
            let init = step.then(|| start_state(ctx, job, cut, round, facts));
            let conds: Vec<T> = match &init {
                Some(init) => {
                    let mut vals: [Vec<T>; 2] = Default::default();
                    for side in 0..2 {
                        vals[side] = cut.locs[side]
                            .iter()
                            .map(|l| {
                                read(
                                    ctx,
                                    job,
                                    side,
                                    (&init.regs[side], &init.fregs[side]),
                                    &init.mem[side],
                                    l.place,
                                )
                            })
                            .collect();
                    }
                    cut.vfacts.iter().map(|&f| vfact_cond(ctx, f, &vals)).collect()
                }
                None => Vec::new(),
            };
            ctx.decisions.clear();
            let pcs = [[cut.pc[0]], [cut.pc[1]]];
            let mut n = 0;
            loop {
                ctx.restart(pre);
                ctx.pc.extend(conds.iter().copied());
                let ctl = SegCtl {
                    init: init.as_ref(),
                    cuts: [&pcs[0], &pcs[1]],
                    stop: if step { cut.ratio } else { cut.lead },
                    ..Default::default()
                };
                match run_seg(ctx, job, facts, &ctl) {
                    Ok(Some(p)) => {
                        // (Each side has one cut address: the arrival is at the loop heads.)
                        arrive(ctx, job, cut, &p)?;
                        paths += 1;
                    }
                    Ok(None) => paths += 1,
                    Err(Stop::Undefined) | Err(Stop::Halt) => {}
                    Err(e) => {
                        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                            eprintln!("  round {round} {}: {e:?}", if step { "step" } else { "base" });
                        }
                        return Err(e);
                    }
                }
                n += 1;
                if n > 400 {
                    return Err(Stop::Truncated("too many paths through a loop body".into()));
                }
                if !ctx.next_path() {
                    break;
                }
            }
        }
        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
            eprintln!(
                "  round {round}: refuted old {:?} new {:?} facts {:?}/{} world {} grew {}",
                cut.fail[0],
                cut.fail[1],
                cut.fail_v,
                cut.vfacts.len(),
                cut.fail_world,
                cut.grew
            );
        }
        let mut changed = std::mem::take(&mut cut.grew);
        for side in 0..2 {
            for i in std::mem::take(&mut cut.fail[side]) {
                cut.locs[side][i].active += 1;
                changed = true;
            }
        }
        let dead = std::mem::take(&mut cut.fail_v);
        if !dead.is_empty() {
            let mut k = 0;
            cut.vfacts.retain(|_| {
                k += 1;
                !dead.contains(&(k - 1))
            });
            changed = true;
        }
        if std::mem::take(&mut cut.fail_world) {
            cut.world_same = false;
            changed = true;
        }
        if !changed {
            return Ok(paths);
        }
    }
    Err(Stop::Truncated("the loop relation did not stabilise".into()))
}

/// Prove the function by induction over its loops: the number of paths if it was proved,
/// with `facts` replaced by what those paths establish.
pub(super) fn prove(ctx: &mut Ctx, job: &Job, facts: &mut Facts, pre: &[T]) -> Option<usize> {
    let debug = std::env::var_os("CVERIF_DEBUG_LOOPS").is_some();
    let mut ranges = [(0u32, 0u32); 2];
    for (side, r) in ranges.iter_mut().enumerate() {
        let s = job.sp.image(side).func_at(job.entry[side])?;
        *r = (s.addr, s.addr + s.size.max(2));
    }
    let data_same = {
        let mut c = Comparison::default();
        compare_data(job.sp, &mut c);
        c.data.is_empty() && c.data_added.is_empty() && c.data_removed.is_empty()
    };
    let saved = ctx.limits;
    let result = (|| {
        let (rec, env) = explore(ctx, job, pre, ranges)?;
        let mut plans: Vec<([u32; 2], [usize; 2], [usize; 2])> = Vec::new();
        for &ta in &rec.targets[0] {
            for &tb in &rec.targets[1] {
                let snaps: [Vec<&MachSnap>; 2] = [
                    rec.snaps[0].iter().filter(|s| s.pc == ta).collect(),
                    rec.snaps[1].iter().filter(|s| s.pc == tb).collect(),
                ];
                if snaps.iter().any(|s| s.len() < 2) {
                    continue;
                }
                let pc = [ta, tb];
                if let Some((a1, a2)) = align(&snaps, 0)
                    && a2 > a1
                {
                    plans.push((pc, [a1 + 1, 1], [a2 - a1, 1]));
                }
                if let Some((b1, b2)) = align(&snaps, 1)
                    && b2 > b1
                {
                    plans.push((pc, [1, b1 + 1], [1, b2 - b1]));
                }
                plans.push((pc, [1, 1], [1, 1]));
            }
        }
        plans.dedup();
        for (id, (pc, lead, ratio)) in plans.into_iter().take(12).enumerate() {
            ctx.check_deadline().ok()?;
            let Some(mut cut) = build_cut(ctx, job, &rec, env.as_deref(), pc, lead, ratio, data_same) else {
                continue;
            };
            if debug {
                eprintln!("cut {pc:x?} lead {lead:?} ratio {ratio:?} facts {:?}", cut.vfacts);
                for side in 0..2 {
                    for (i, l) in cut.locs[side].iter().enumerate() {
                        let c: Vec<String> = l
                            .cands
                            .iter()
                            .map(|c| match c {
                                Cand::Inv(v) => format!("= {}", ctx.tm.show(*v)),
                                Cand::Rel(j) => format!("= old {j}"),
                                Cand::Lin(j, a, b) => format!("= {}*old {j} + {}", *a as i32, ctx.tm.show(*b)),
                            })
                            .collect();
                        eprintln!("  {side}.{i} {:?}: {}", l.place, c.join(" | "));
                    }
                }
            }
            let _ = id;
            let mut scratch = facts.clone();
            match attempt(ctx, job, &mut scratch, pre, &mut cut) {
                // A difference in a register that may be dead, seen only on a path that starts
                // from an arbitrary state of the relation, may be one no execution reaches: the
                // proof then does not settle the function.
                Ok(_)
                    if (scratch.ret0_diff.is_some() && facts.ret0_diff.is_none())
                        || (scratch.ret1_diff && !facts.ret1_diff)
                        || (scratch.fret0_diff.is_some() && facts.fret0_diff.is_none())
                        || (scratch.fret_hi_diff && !facts.fret_hi_diff)
                        || (scratch.fcall_diff.is_some() && facts.fcall_diff.is_none())
                        || (scratch.slot_diff.is_some() && facts.slot_diff.is_none())
                        || scratch.needs.len() > facts.needs.len()
                        || scratch
                            .needs
                            .iter()
                            .any(|(k, v)| facts.needs.get(k).is_none_or(|w| w.0 != v.0)) =>
                {
                    if debug {
                        eprintln!("compare loop proof {pc:x?}: a register that may be dead differs");
                    }
                }
                Ok(paths) => {
                    *facts = scratch;
                    return Some(paths);
                }
                Err(e) => {
                    if debug {
                        eprintln!("compare loop proof {pc:x?} lead {lead:?} ratio {ratio:?} failed: {e:?}");
                    }
                }
            }
        }
        None
    })();
    ctx.limits = saved;
    ctx.decisions.clear();
    result
}
