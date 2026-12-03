//! Where the equivalence driver hands over to the constant-time checker (`crate::ct`): calls,
//! the setting up of the checker of a function, and the verdict.

use super::*;
use crate::ct::{Arg, Checker, Outcome, Show};

/// The binary calls a run-time helper (or a switch dispatcher) at this point.  `from_source`:
/// the source calls a function of this name here, which `ct_event` checks instead.
pub(super) fn ct_helper(ctx: &mut Ctx, ct: &mut Checker, m: &Machine, name: &str, from_source: bool) {
    let at = m.at;
    if name.starts_with("__gnu_thumb1_case_") {
        ct.require(ctx, m.regs[0], at, Show::Value, &|| {
            format!("the index of the switch dispatcher {name} depends on secrets")
        });
        return;
    }
    if from_source {
        return;
    }
    if let Some(policy) = crate::ct::mem_policy(name) {
        let args: Vec<(T, Arg)> = policy.iter().enumerate().map(|(i, &p)| (m.regs[i], p)).collect();
        ct.call(ctx, at, name, &args);
        return;
    }
    // Division, 64-bit arithmetic, soft float, bit counts: variable time in libgcc.
    let n = crate::ct::helper_words(name).min(4);
    let args: Vec<(T, Arg)> = (0..n).map(|i| (m.regs[i], Arg::Public)).collect();
    ct.call(ctx, at, name, &args);
}

/// The binary makes the source's call `ev` (number `k`) to `name`: the arguments must be public
/// unless the callee is constant time with respect to the parameters receiving secrets.
pub(super) fn ct_event(ctx: &mut Ctx, job: &Job, ct: &mut Checker, m: &mut Machine, ev: &Event, k: usize, name: &str) {
    if ev.asm.is_some() {
        return;
    }
    let locs = call_locs(ctx, ev, job.call_map.borrow().as_ref());
    let sp = m.regs[13];
    let mut vals = Vec::new();
    let mut stack_offs = Vec::new();
    // Under the hard-float convention the arguments are where `match_call` found them.
    let hard = hard_call_words(ctx, job, ev).ok().flatten();
    for (i, loc) in locs.iter().enumerate() {
        if let Some(words) = hard.as_ref().and_then(|w| w.get(i)) {
            for w in words {
                if let Word::Stack(off) = *w {
                    stack_offs.push(off);
                }
            }
            vals.push(read_words(ctx, job.image, m, words));
            continue;
        }
        let Some(loc) = loc else {
            // (A fill byte the binary does not pass.)
            vals.push(ctx.tm.konst(32, 0));
            continue;
        };
        let v = match *loc {
            ArgLoc::Reg(n) => m.regs[n as usize],
            ArgLoc::RegPair(n) => ctx.tm.concat(m.regs[n as usize + 1], m.regs[n as usize]),
            ArgLoc::Stack(off) => {
                stack_offs.push(off);
                let a = ctx.tm.add_const(sp, off as u64);
                m.read32(ctx, job.image, a)
            }
            ArgLoc::Stack64(off) => {
                stack_offs.extend([off, off + 4]);
                let a = ctx.tm.add_const(sp, off as u64);
                let lo = m.read32(ctx, job.image, a);
                let a = ctx.tm.add_const(sp, off as u64 + 4);
                let hi = m.read32(ctx, job.image, a);
                ctx.tm.concat(hi, lo)
            }
        };
        vals.push(v);
    }
    let spec = ct.spec().clone();
    let (policy, is_ct) = crate::ct::call_policy(&spec, name, vals.len());
    let args: Vec<(T, Arg)> = vals.into_iter().zip(policy).collect();
    if !ct.call(ctx, m.at, name, &args) {
        return;
    }
    if is_ct {
        ct.callees.insert(name.to_string());
    }
    // What the callee returns or leaves behind is secret from now on.
    let mut results = Vec::new();
    if let Some((r, _)) = ev.ret {
        results.push(r);
    }
    for what in ["r0", "r1", "r2", "r3", "r12", "lr"] {
        results.push(ctx.event_sym(&format!("clob{k}.{what}"), 32));
    }
    for what in ["n", "z", "c", "v"] {
        results.push(ctx.event_sym(&format!("clob{k}.{what}"), 1));
        results.push(ctx.event_sym(&format!("clob{k}.fpflag.{what}"), 1));
    }
    for i in 0..16 {
        results.push(ctx.event_sym(&format!("clob{k}.s{i}"), 32));
    }
    for off in stack_offs {
        results.push(ctx.event_sym(&format!("clob{k}.stk{off}"), 32));
    }
    let mut havoc = Vec::new();
    for obj in &ev.escaped {
        results.extend(obj.post.iter().map(|p| p.2));
        havoc.extend(obj.dynamic.as_ref().and_then(|d| d.havoc));
    }
    ct.secret_results(ctx, &results, ev.epoch + 1, &havoc);
}

/// The checker for an attempt at function `fid`, if it is marked constant time.
pub(super) fn ct_setup(
    ctx: &mut Ctx,
    opts: &Options,
    prog: &Program,
    fid: u32,
    args: &[T],
    words: &[Vec<T>],
    pre: &[T],
) -> Option<std::rc::Rc<std::cell::RefCell<Checker>>> {
    let spec = opts.ct_spec.as_ref()?;
    let c = spec.checker(ctx, prog, fid, args, words, pre)?;
    Some(std::rc::Rc::new(std::cell::RefCell::new(c)))
}

/// Fold what the checker found into the result of the function.
pub(super) fn ct_verdict(job: &Job, out: &mut FuncOutcome, by_induction: bool) {
    let Some(ct) = &job.ct else { return };
    let c = ct.borrow();
    let rests_on: Vec<(String, String)> = c.callees.iter().map(|n| (n.clone(), String::new())).collect();
    let mut outcome = Outcome {
        claim: "proved",
        note: "constant time".into(),
        violation: None,
        source: None,
        rests_on,
        perturbed: c.predicated && !matches!(out.report.status, Status::Proved | Status::Bounded(_)),
    };
    let status = &mut out.report.status;
    if std::env::var_os("CVERIF_DEBUG").is_some() {
        eprintln!(
            "constant time of {}: equivalence {} {}; violation {:?}; unknown {:?}; in a loop step {:?}",
            out.report.name,
            status.label(),
            status.detail(),
            c.violation,
            c.unknown,
            c.prov_fail
        );
    }
    if matches!(status, Status::Mismatch(_)) {
        outcome.claim = "inconclusive";
        outcome.note = "constant time not checked: the binary differs from the source".into();
    } else if let Some(v) = &c.violation {
        let at = match job
            .image
            .symbols
            .iter()
            .find(|s| s.kind == SymKind::Func && v.addr >= s.addr && v.addr - s.addr < s.size.max(1))
        {
            Some(s) => format!("{:#x} <{}+{:#x}>", v.addr, s.name, v.addr - s.addr),
            None => format!("{:#x}", v.addr),
        };
        // The line of the instruction (debug information), else the source branch that makes
        // the same decision.
        let source = job.image.lines.at(v.addr).map(|(f, l)| (f.to_string(), l)).or_else(|| {
            let loc = job.prog.cov_info.get(v.cov? as usize)?.1;
            Some((job.prog.files.get(loc.file as usize)?.clone(), loc.line))
        });
        let src = match &source {
            Some((f, l)) => format!(" (source {f}:{l})"),
            None => String::new(),
        };
        *status = Status::CtViolation(format!("{} at {at}{src}: {}", v.reason, v.witness));
        outcome.claim = "violation";
        outcome.note = "not constant time".into();
        outcome.violation = Some(v.clone());
        outcome.source = source;
    } else {
        match status {
            Status::Proved => {
                if let Some(u) = &c.unsupported {
                    *status = Status::Unsupported(format!("constant time: {u}"));
                    outcome.claim = "unsupported";
                    outcome.note = u.clone();
                } else if let Some(u) = &c.unknown {
                    *status = Status::Inconclusive(format!("constant time: {u}"));
                    outcome.claim = "inconclusive";
                    outcome.note = u.clone();
                } else if by_induction && let Some(f) = &c.prov_fail {
                    *status = Status::Bounded(format!(
                        "equivalence proved by induction; constant time only for the loop iterations explored (in an arbitrary iteration: {f})"
                    ));
                    outcome.claim = "bounded";
                    outcome.note = "constant time on the explored loop iterations only".into();
                } else if by_induction {
                    outcome.note = "constant time (every loop iteration, by induction)".into();
                }
            }
            Status::Bounded(_) => {
                outcome.claim = "bounded";
                outcome.note = "constant time on the explored paths only".into();
            }
            Status::Inconclusive(_) => {
                outcome.claim = "inconclusive";
                outcome.note = "constant time not established".into();
            }
            _ => {
                outcome.claim = "unsupported";
                outcome.note = "constant time not established".into();
            }
        }
    }
    out.report.constant_time = Some(outcome);
}

/// A constant-time claim that rests on callees given secrets: a callee that is not constant
/// time makes the caller a violation; one that is not proved so is named on the claim.
pub(super) fn ct_callees(report: &mut Report) {
    let verdict: HashMap<String, (String, Option<String>)> = (report.funcs.iter())
        .map(|f| {
            let claim = match &f.constant_time {
                Some(o) => o.claim.to_string(),
                None => f.status.label().to_lowercase(),
            };
            let violation = matches!(f.status, Status::CtViolation(_)).then(|| f.status.detail().to_string());
            (f.name.clone(), (claim, violation))
        })
        .collect();
    for f in &mut report.funcs {
        let Some(o) = &mut f.constant_time else { continue };
        if matches!(f.status, Status::Mismatch(_) | Status::CtViolation(_)) {
            continue;
        }
        let mut bad = None;
        for (name, state) in &mut o.rests_on {
            match verdict.get(name) {
                Some((_, Some(why))) => {
                    bad.get_or_insert_with(|| format!("gives secrets to {name}, which is not constant time: {why}"));
                    *state = "violation".into();
                }
                Some((claim, None)) => *state = claim.clone(),
                None => *state = "not verified".into(),
            }
        }
        if let Some(why) = bad {
            f.status = Status::CtViolation(why);
            o.claim = "violation";
            o.note = "not constant time".into();
        }
    }
}

/// Instructions of IT blocks executed as selects on a secret condition can leave values the
/// equivalence proof cannot follow (a stack address chosen by a secret).  When that may have
/// happened and the proof did not succeed, the verdict on equivalence is taken from `plain`, a
/// run without the constant-time checks; the constant-time findings of the first run stand.
pub(super) fn ct_settle(o: FuncOutcome, plain: impl FnOnce() -> FuncOutcome) -> FuncOutcome {
    let Some(mut ct) = o.report.constant_time.clone().filter(|c| c.perturbed) else {
        return o;
    };
    let mut e = plain();
    ct.perturbed = false;
    match (&e.report.status, &ct.violation) {
        (Status::Mismatch(_), _) => {
            ct.claim = "inconclusive";
            ct.note = "constant time not checked: the binary differs from the source".into();
            ct.violation = None;
            ct.source = None;
        }
        (_, Some(_)) => e.report.status = o.report.status.clone(),
        (_, None) => {
            ct.claim = "inconclusive";
            ct.note = "constant time not established".into();
            if matches!(e.report.status, Status::Proved | Status::Bounded(_)) {
                e.report.status = Status::Inconclusive(format!(
                    "constant time not established: with the selects on secrets, {}",
                    o.report.status.detail()
                ));
            }
        }
    }
    e.report.constant_time = Some(ct);
    e.report.millis += o.report.millis;
    e.report.work += o.report.work;
    e.report.sat_calls += o.report.sat_calls;
    e.report.conflicts += o.report.conflicts;
    e
}
