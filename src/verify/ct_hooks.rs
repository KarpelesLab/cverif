//! Where the equivalence driver hands over to the constant-time checker (`crate::ct`): calls,
//! the setting up of the checker of a function, and the verdict.

use super::progress::Progress;
use super::*;
use crate::ct::{Arg, Checker, Outcome, Show, Violation};

/// The binary calls a run-time helper (or a switch dispatcher) at this point.  `from_source`:
/// the source calls a function of this name here, which `ct_event` checks instead.  `code`:
/// the call reaches the routine's code in the image (see `verify::library_code`); `meaning`:
/// a memory routine's policy may be taken (see `verify::library_meaning`).
pub(super) fn ct_helper(
    ctx: &mut Ctx,
    job: &Job,
    ct: &mut Checker,
    m: &Machine,
    name: &str,
    from_source: bool,
    (code, meaning): (bool, bool),
) {
    if ct.failing() {
        return;
    }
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
    // The stack protector's handler: the run ends there, and what the registers hold at the
    // call is not given to it (see `ct::STACK_CHK_FAIL`).
    if name == crate::ct::STACK_CHK_FAIL {
        ct.set_failing();
        return;
    }
    if let Some(policy) = crate::ct::mem_policy(name).filter(|_| meaning) {
        let args: Vec<(T, Arg)> = policy.iter().enumerate().map(|(i, &p)| (m.regs[i], p)).collect();
        if ct.call(ctx, at, name, &args) && code {
            // Given secrets: the claim rests on the routine's code taking a time that does
            // not depend on them (`verify::library_routines` checks it).
            ct.callees.insert(name.to_string());
        }
        return;
    }
    // A function of the program: the registers its prototype's parameters take (#124: not
    // a register beyond them, which is no argument).  Another register that may hold a
    // secret has the callee, where its code is checked here, checked with all such
    // registers secret (see `ct::Need::regs`).
    if let Some(mut carry) = program_arg_regs(job, name) {
        // An implicit division passes the ABI operands even if a supplied
        // prototype omits one. Its arithmetic proof says nothing about timing.
        if runtime_division(name).is_some() {
            carry[..crate::ct::helper_words(name)].fill(true);
        }
        let args: Vec<(T, Arg)> = (0..4).filter(|&i| carry[i]).map(|i| (m.regs[i], Arg::Public)).collect();
        ct.call(ctx, at, name, &args);
        if let Some(nparams) = ct.spec().body(name) {
            let others = other_registers(m, &carry, &[false; 32]);
            let regs = ct.secret_registers(ctx, &others);
            if regs != 0 {
                ct.call_regs(name, nparams, regs);
            }
        }
        return;
    }
    // Division, 64-bit arithmetic, soft float, bit counts: variable time in libgcc.
    let n = crate::ct::helper_words(name).min(4);
    let args: Vec<(T, Arg)> = (0..n).map(|i| (m.regs[i], Arg::Public)).collect();
    ct.call(ctx, at, name, &args);
}

/// The registers a call passes its callee that carry none of its parameters (`carry`: the core
/// registers that do, `scarry`: the floating-point ones), with their bits (see
/// `ct::reg_bit`): r0 to r12, s0 to s31, the condition flags and the FPSCR's.  (The flags
/// after a comparison are the terms compared: each gives all four bits.)
fn other_registers(m: &Machine, carry: &[bool; 16], scarry: &[bool; 32]) -> Vec<(T, u64)> {
    use crate::ct::{RegName, reg_bit};
    let mut out: Vec<(T, u64)> = (0..13u8)
        .filter(|&i| !carry[i as usize])
        .map(|i| (m.regs[i as usize], reg_bit(RegName::Core(i))))
        .collect();
    out.extend(
        (0..32u8)
            .filter(|&i| !scarry[i as usize])
            .map(|i| (m.fregs[i as usize], reg_bit(RegName::S(i)))),
    );
    let all = |f: fn(u8) -> RegName| (0..4).fold(0, |b, i| b | reg_bit(f(i)));
    for (ids, bits) in [
        (m.flags_id(), all(RegName::Flag)),
        (m.fpflags_id(), all(RegName::FpFlag)),
    ] {
        out.extend(ids.into_iter().filter(|&t| t < T::MAX - 2).map(|t| (t, bits)));
    }
    out
}

/// The core registers (r0 to r3) that carry the parameters of `name`, a function the program
/// declares with a prototype, without variable arguments, its parameters all of scalar type
/// (each declaration of that name agreeing), under the base procedure call standard (core
/// registers only, as soft float passes floating-point values).  `None` otherwise: then every
/// register a run-time helper of that name would read is taken as an argument.
///
/// Sound: a call reaches the callee with every register, and those the prototype gives no
/// parameter are no argument the caller passes; what the callee may do with them is checked
/// where its code is (see `ct::Need::regs`), and a callee without code here is an unknown
/// function, of which the call's arguments are all that is checked, as for any.
fn program_arg_regs(job: &Job, name: &str) -> Option<[bool; 16]> {
    let p = job.prog;
    // (The compiler's built-in of that name is no declaration of the program's function:
    // `c::ast::Func::builtin`.)
    let own = p.funcs.iter().any(|f| *f.name == *name && !f.builtin);
    let mut shapes = (p.funcs.iter())
        .filter(|f| *f.name == *name && !(own && f.builtin))
        .map(|f| &f.ty);
    let first = shapes.next()?;
    if !first.proto || first.variadic || shapes.any(|t| t.params != first.params || !t.proto || t.variadic) {
        return None;
    }
    let mut widths = Vec::new();
    for &t in &first.params {
        let scalar = matches!(
            p.ty(t),
            crate::c::ast::Type::Bool | crate::c::ast::Type::Int { .. } | crate::c::ast::Type::Ptr(_)
        ) || (!job.hard && p.is_float(t));
        if !scalar {
            return None;
        }
        widths.push(if p.size_of(t)? > 4 { 64 } else { 32 });
    }
    let mut carry = [false; 16];
    for loc in crate::sym::arg_locs(&widths) {
        match loc {
            ArgLoc::Reg(n) => carry[n as usize] = true,
            ArgLoc::RegPair(n) => {
                carry[n as usize] = true;
                carry[n as usize + 1] = true;
            }
            _ => {}
        }
    }
    Some(carry)
}

/// The binary calls the library's absolute-value routine `name` (`wide`: 64-bit), whose code
/// is in the image, where the source computes the value itself (see
/// `verify::model_value_call`): the argument may be secret, and the claim then rests on
/// `name` (`Checker::callees`), whose code is checked as constant time for every parameter
/// secret (see `verify::library_routines`).  Returns whether it was given secrets.
///
/// Soundness.  The time of the call is that of the routine's code on its arguments (it
/// reads no memory: its verification against its text finds every load an observable
/// difference, and it has none).  Checked to take a time that depends on none of its
/// parameters, it takes the same time in two runs whatever this call gives it; a verdict
/// other than proved on that check (or none, the routine not verified) weakens this claim
/// with it (`ct_callees`).  What it leaves in registers is secret after a call given
/// secrets (`value_results`, after the call), the value it returns being computed from the
/// argument in any case.
pub(super) fn ct_value_routine(ctx: &mut Ctx, ct: &mut Checker, m: &Machine, name: &str, wide: bool) -> bool {
    if ct.failing() {
        return false;
    }
    let n = if wide { 2 } else { 1 };
    let args: Vec<(T, Arg)> = (0..n).map(|i| (m.regs[i], Arg::Value)).collect();
    let passed = ct.call(ctx, m.at, name, &args);
    if passed {
        ct.callees.insert(name.to_string());
    }
    passed
}

/// After a call `ct_value_routine` found given secrets, modelled as number `k`
/// (`Machine::finish_call`): what the routine clobbers is secret.  (What it returns is the
/// value computed from the argument, as secret as the argument is.)
pub(super) fn ct_value_results(ctx: &mut Ctx, ct: &mut Checker, k: usize, wide: bool) {
    let mut results = Vec::new();
    let regs: &[&str] = if wide {
        &["r2", "r3", "r12", "lr"]
    } else {
        &["r1", "r2", "r3", "r12", "lr"]
    };
    for what in regs {
        results.push(ctx.event_sym(&format!("clob{k}.{what}"), 32));
    }
    for what in ["n", "z", "c", "v"] {
        results.push(ctx.event_sym(&format!("clob{k}.{what}"), 1));
        results.push(ctx.event_sym(&format!("clob{k}.fpflag.{what}"), 1));
    }
    for i in 0..16 {
        results.push(ctx.event_sym(&format!("clob{k}.s{i}"), 32));
    }
    ct.value_results(ctx, &results);
}

/// What the callee of `ev` can read in memory that this function may have put there: the
/// stores to world memory (address and value), and the contents of the local objects whose
/// addresses it may know.
fn memory_view(m: &Machine, ev: &Event) -> (Vec<(T, T)>, Vec<T>) {
    let writes: Vec<(T, T)> = (m.mem.world.iter().chain(&ev.writes))
        .filter(|w| w.havoc.is_none())
        .map(|w| (w.addr, w.val))
        .collect();
    let mut contents: Vec<T> = Vec::new();
    for obj in &ev.escaped {
        contents.extend(obj.pre.iter().filter_map(|p| p.2));
        if let Some(d) = &obj.dynamic {
            contents.extend(d.log.iter().filter(|w| w.havoc.is_none()).map(|w| w.val));
        }
    }
    (writes, contents)
}

/// May the callee of `ev` read secrets in memory: what this function stored in memory, where
/// the callee can find it (world memory, and the local objects whose addresses it may know),
/// or memory a call it gave secrets to may have left them in (see
/// `ct::Checker::secret_in_memory`).
fn secret_in_memory(ctx: &mut Ctx, ct: &mut Checker, m: &Machine, ev: &Event) -> bool {
    let (writes, contents) = memory_view(m, ev);
    ct.secret_in_memory(ctx, &writes, &contents)
}

/// Where the callee of `ev` may read secrets in memory (see `secret_in_memory`): only in these
/// words at fixed addresses, or anywhere (`None`); see `ct::Checker::secret_words_in_memory`.
fn secret_words_in_memory(ctx: &mut Ctx, ct: &mut Checker, m: &Machine, ev: &Event) -> Option<BTreeSet<u32>> {
    let (writes, contents) = memory_view(m, ev);
    ct.secret_words_in_memory(ctx, &writes, &contents)
}

/// When all the secrets left in memory are in private stack objects
/// handed to this callee alone, check the callee with those pointers'
/// contents secret. A nested call that receives none of them need not
/// treat unrelated globals as secret (#74).
///
/// `match_call` has checked the binary arguments, the stack slots'
/// contents and their separation. `CExec::escapes` leaves a local out
/// of `exposed` only if it was never handed over and the call only
/// borrows its address. Another route to the local (even bits of its
/// address in another object or argument) would expose it. Require a
/// single direct argument for each local, possibly pointing at one
/// of its fields, and fall back for other sources of secrets in memory.
fn borrowed_secrets(
    ctx: &mut Ctx,
    job: &Job,
    ct: &mut Checker,
    m: &Machine,
    ev: &Event,
    fid: u32,
    vals: &[T],
) -> Option<Vec<bool>> {
    let f = &job.prog.funcs[fid as usize];
    if ev.escaped.is_empty()
        || !ev.exposed.is_empty()
        || !ev.writes.is_empty()
        || !m.mem.world.is_empty()
        || ct.secret_in_memory(ctx, &[], &[])
        || !f.ty.proto
        || f.ty.variadic
        || f.nparams != ev.args.len()
        || f.nparams != vals.len()
        || f.ty.params.len() != vals.len()
        // A literal flag cannot carry a second address of the local.
        // Keep the fallback for an address passed through an integer.
        || f.ty.params.iter().enumerate().any(|(i, &ty)| {
            !job.prog.is_ptr(ty)
                && !(job.prog.is_integer(ty) && vals[i] == ev.args[i].0 && ctx.tm.as_const(vals[i]).is_some())
        })
        || ev.name != *f.name
        || !ev.arg_masks.is_empty()
        || job.call_map.borrow().is_some()
        || !ct.spec().public_params(&f.name).is_empty()
    {
        return None;
    }
    let borrowed = job.env.borrowed.get(fid as usize)?;
    let blocks = &f.body.as_ref()?.blocks;
    let mut marks = vec![false; vals.len()];
    for obj in &ev.escaped {
        // With several objects, keep requiring their complete contents
        // so we can rule out an address passed through another object.
        if obj.dynamic.is_some() || (ev.escaped.len() > 1 && obj.pre.iter().any(|p| p.2.is_none())) {
            return None;
        }
        // A field address still gives the callee a single route to the
        // same private object (#228). The pointee mark follows every
        // address derived from it, including offsets back to earlier fields.
        let i = ev.args.iter().position(|&(a, _)| {
            ctx.tm.width(a) == 32 && ctx.tm.const_diff(a, obj.base).is_some_and(|k| k < u64::from(obj.size))
        })?;
        let v = vals[i];
        if !*borrowed.get(i)?
            || unused_param(job.env, fid, i)
            || ctx.tm.width(v) != 32
            || ctx.tm.const_diff(v, job.regs[13]).is_none()
            || ct.points_secret(ctx, v)
            || ev
                .args
                .iter()
                .enumerate()
                .any(|(j, a)| j != i && ctx.address_bases(a.0).contains(&obj.base))
        {
            return None;
        }
        // Unwritten bytes can still hold secrets. Only public_mask,
        // which checks the actual stack contents, can exempt a word.
        marks[i] = obj.pre.iter().any(|p| p.2.is_none_or(|v| ct.mentions(ctx, v)));
        // A pointee mark reapplies after each call. For a record of
        // several fields a nested call can initialize one and leave a
        // different one secret. Keep the word-by-word memory summary
        // across those calls (e.g. a count beside a digest in #74).
        if marks[i]
            && let Type::Record(r) = job.prog.ty(obj.ty?)
            && job.prog.records[*r as usize].fields.len() > 1
            && !only_forwards_call(blocks)
            && blocks
                .iter()
                .any(|b| (0..=b.ops.len()).any(|k| !crate::c::exec::site_calls(b, k).is_empty()))
        {
            return None;
        }
    }
    marks.contains(&true).then_some(marks)
}

/// A wrapper ending with its only call has no subsequent access that
/// needs the word-by-word contents of the record after that call.
fn only_forwards_call(blocks: &[crate::c::ast::Block]) -> bool {
    use crate::c::ast::{EK, OpKind, Term};
    let [b] = blocks else { return false };
    let [op] = &b.ops[..] else { return false };
    matches!(b.term, Term::Ret(None))
        && matches!(&op.kind, OpKind::Eval(e) if matches!(e.kind, EK::Call(..)))
        && crate::c::exec::site_calls(b, 0).len() == 1
}

/// A caller can also lend an uninitialized output. A helper may fill
/// it with secrets before calling a second helper that cannot see it.
/// Require one direct pointer to the whole temporary, with no other
/// route to it through a previous escape, another argument, or an
/// object that accompanies it. The borrow analysis rules out publishing
/// the pointer during the call. Intersect this fact across callers, so
/// an external buffer anywhere still requires the ordinary alias checks.
#[allow(clippy::too_many_arguments)]
fn private_outputs(
    ctx: &mut Ctx,
    job: &Job,
    ct: &Checker,
    m: &Machine,
    ev: &Event,
    fid: u32,
    vals: &[T],
    facts: &mut crate::ct::Facts,
) {
    let f = &job.prog.funcs[fid as usize];
    let Some(borrowed) = job.env.borrowed.get(fid as usize) else {
        return;
    };
    if ev.name != *f.name
        || !f.ty.proto
        || f.ty.variadic
        || f.nparams != ev.args.len()
        || f.nparams != vals.len()
        || f.ty.params.len() != vals.len()
        || f.ty.params.iter().any(|&t| !job.prog.is_ptr(t))
        || !ev.arg_masks.is_empty()
        || job.call_map.borrow().is_some()
    {
        return;
    }
    for (i, &v) in vals.iter().enumerate() {
        if !borrowed.get(i).copied().unwrap_or(false) || unused_param(job.env, fid, i) || ctx.tm.width(v) != 32 {
            continue;
        }
        // On a defined execution an absent output cannot be written.
        if ctx.tm.as_const(v) == Some(0) && v == ev.args[i].0 {
            facts.private_outputs.insert(i, u32::MAX);
            continue;
        }
        // A wrapper can pass the same private output on to its
        // first callee. Keep this a fact that every caller must show.
        // A normal pointee mark would spread to other calls by union.
        if v == ev.args[i].0
            && let Some(size) = ct.private_output_size(v)
            && ev.epoch == 0
            && m.mem.epoch == 0
            && ev.exposed.is_empty()
            && ev.escaped.is_empty()
            && ev.writes.is_empty()
            && m.mem.world.is_empty()
            && !vals
                .iter()
                .zip(&ev.args)
                .enumerate()
                .any(|(j, (&b, &(a, _)))| i != j && (ctx.mentions(a, v) || ctx.mentions(b, v)))
        {
            facts.private_outputs.insert(i, size);
            continue;
        }
        // Earlier zero stores cannot have published a local address.
        if ev.exposed.is_empty()
            && ev
                .writes
                .iter()
                .chain(&m.mem.world)
                .all(|w| w.havoc.is_none() && ctx.tm.as_const(w.val) == Some(0))
            && let Some(obj) = ev.escaped.iter().find(|o| o.base == ev.args[i].0)
            && obj.dynamic.is_none()
            && obj.size > 0
            && obj.pre.iter().all(|p| p.2.is_none())
            && ctx.tm.const_diff(v, job.regs[13]).is_some()
            && !ev
                .args
                .iter()
                .enumerate()
                .any(|(j, a)| j != i && ctx.address_bases(a.0).contains(&obj.base))
            && !ev.escaped.iter().any(|o| {
                o.dynamic.is_some()
                    || o.pre
                        .iter()
                        .filter_map(|p| p.2)
                        .any(|v| ctx.address_bases(v).contains(&obj.base))
            })
        {
            facts.private_outputs.insert(i, obj.size);
        }
    }
}

/// The binary makes the source's call `ev` (number `k`) to `name`: the arguments must be public
/// unless the callee is constant time with respect to the parameters receiving secrets.
/// `name` is the source's callee, `routine` the binary's (another entry point of the same
/// routine, such as `__aeabi_memcpy` for `memcpy`): what the call reaches is the latter's code.
#[allow(clippy::too_many_arguments)]
pub(super) fn ct_event(
    ctx: &mut Ctx,
    job: &Job,
    ct: &mut Checker,
    m: &mut Machine,
    ev: &Event,
    k: usize,
    name: &str,
    routine: &str,
    called: Option<u32>,
) {
    // (An assembly statement that may change memory, in a function checked with all of
    // memory secret but some words: it is not checked here, so memory after it is secret as
    // a whole, as `ct::Checker::entry_public_at` requires of an event that may leave secrets.)
    if ev.asm == Some(true) && ct.entry_world() && !ct.failing() {
        ct.world_secret_from(ctx, ev.epoch + 1);
    }
    if ev.asm.is_some() || ct.failing() {
        return;
    }
    // A function declared not to return: the run ends in it, and has no time to compare
    // (see `ct::Checker::fatal_condition`); nothing it is given bears on the claim.
    // (The function the source calls here, as the source resolved the call
    // (`Program::is_noreturn`, which the event carries): not every function of its name.
    // A static function that returns, named like one of another unit that does not, is
    // called like any other, and what the run does after the call is checked.  Not a
    // call the source only read as the library's `abort` or `exit` (`Event::library`):
    // that function is not declared so, and is given what its policy allows.)
    if ev.noreturn && !ev.library {
        ct.set_failing();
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
    // memcpy and the like read memory through their pointers only, and their time does not
    // depend on the bytes: they are not checked for what memory holds, but what they copy
    // may be secret (below).
    let write = crate::ct::mem_write(name);
    let copies_secret = match write {
        Some((_, crate::ct::MemWrite::Copy(src))) => {
            vals.get(src).is_some_and(|&v| ct.points_secret(ctx, v)) || secret_in_memory(ctx, ct, m, ev)
        }
        _ => false,
    };
    // A function whose code is here is checked for what the call gives it: the code of the
    // one definition of that name (`ct_bodies`), which is what the call has to reach.
    // Where the binary's call goes elsewhere (to code the image does not have, or to other
    // code under the name), what that definition was checked for says nothing of the call,
    // and the callee is a function without code here.
    let body = (spec.body(name)).filter(|_| body_of(job.prog, job.env, name).is_some_and(|f| reaches(job, called, f)));
    let memory = crate::ct::mem_policy(name).is_none()
        && secret_in_memory(ctx, ct, m, ev)
        && !(ev.escaped.is_empty()
            && ev.writes.is_empty()
            && m.mem.world.is_empty()
            && ev.arg_masks.is_empty()
            && job.call_map.borrow().is_none()
            && body.is_some()
            && ct.only_private_stores(ctx, &vals, &ev.args));
    // What a local object holds where its type declares it public must be public.
    for obj in &ev.escaped {
        ct.object_declared_public(ctx, obj.ty, &obj.pre, m.at);
    }
    // Memory a parameter of the callee declares public must not be secret memory.
    // (What any function of the name declares, and what the function whose code the call
    // reaches declares, whatever its name: its check assumed it.)
    let mut declared_public = spec.public_params(name);
    if let Some(g) = super::own_definition(job, called) {
        declared_public.extend(spec.own_public_params(g));
        declared_public.sort_unstable();
        declared_public.dedup();
    }
    for i in declared_public {
        if let Some(&v) = vals.get(i) {
            ct.arg_declared_public(ctx, v, i + 1, m.at, name);
        }
    }
    // The memory behind which arguments this call marks secret (see `ct::Checker::dirty_params`).
    let mut pointees: Vec<bool> = Vec::new();
    // Where a memory routine or linked leaf may leave new secrets,
    // and an upper bound on the bytes from there when known.
    let mut secret_copy = None;
    let mut public_result_word = None;
    if let Some(nparams) = body {
        // A function whose code is here: checked as constant time for what it is given.
        // (With secrets in memory, all of memory is secret for it but the words behind its
        // pointer arguments, up to the size of what its parameter points to, that hold public
        // values here: see `ct::Checker::public_words`.  Or, where the secrets in memory can
        // only be at fixed places, only those words: see
        // `ct::Checker::secret_words_in_memory`.)
        let places = if memory {
            secret_words_in_memory(ctx, ct, m, ev)
        } else {
            None
        };
        let (all, places) = match places {
            Some(p) => (false, p),
            None => (memory, BTreeSet::new()),
        };
        let mut public = Vec::new();
        let callee = body_of(job.prog, job.env, name);
        if let Some(fid) = callee {
            let f = &job.prog.funcs[fid as usize];
            for (i, &v) in vals.iter().enumerate().take(nparams) {
                // A pointer into secret memory can still give the
                // callee a public count written before the call (#74).
                if !all && places.is_empty() && !ct.points_secret(ctx, v) {
                    public.push(0);
                    continue;
                }
                let n = (f.ty.params.get(i).copied())
                    .and_then(|t| job.prog.pointee(t))
                    .and_then(|t| job.prog.size_of(t))
                    .filter(|_| ctx.tm.width(v) == 32)
                    .unwrap_or(0);
                public.push(ct.public_mask(ctx, v, n, &mut |ctx, a| m.peek32(ctx, job.image, a)));
            }
        }
        // (Whether a register that carries none of the callee's parameters holds a secret
        // here: the callee is then checked with all of them secret, see `ct::Need::regs`.)
        let regs = {
            let proto = callee
                .map(|fid| &job.prog.funcs[fid as usize].ty)
                .is_some_and(|t| t.proto && !t.variadic);
            let (mut carry, mut scarry) = ([false; 16], [false; 32]);
            if proto {
                for (i, loc) in locs.iter().enumerate() {
                    if let Some(words) = hard.as_ref().and_then(|w| w.get(i)) {
                        for w in words {
                            match *w {
                                crate::hardfp::Word::Reg(n) => carry[n as usize] = true,
                                crate::hardfp::Word::S(n) => scarry[n as usize] = true,
                                crate::hardfp::Word::Stack(_) => {}
                            }
                        }
                        continue;
                    }
                    match *loc {
                        Some(ArgLoc::Reg(n)) => carry[n as usize] = true,
                        Some(ArgLoc::RegPair(n)) => {
                            carry[n as usize] = true;
                            carry[n as usize + 1] = true;
                        }
                        _ => {}
                    }
                }
            }
            let others = other_registers(m, &carry, &scarry);
            ct.secret_registers(ctx, &others)
        };
        // (Of the pointer parameters only: a run of addresses says nothing the callee uses of
        // another value.)
        let pointers: Vec<bool> = match callee {
            Some(fid) => (job.prog.funcs[fid as usize].ty.params.iter())
                .map(|&t| job.prog.is_ptr(t))
                .collect(),
            None => Vec::new(),
        };
        let mut facts = call_facts(ctx, ct, ev, &vals, &pointers);
        if let Some(fid) = callee
            && spec.public_params(name).is_empty()
        {
            private_outputs(ctx, job, ct, m, ev, fid, &vals, &mut facts);
        }
        // A branch that depends on secrets remains a violation. For two
        // runs taking the same path it changes no memory, and the pointer
        // word must still be public at every call on every path. Keep
        // withholding the fact after any other failed or open obligation,
        // including an opaque call given a secret against its policy.
        if !ct.world_secret()
            && ct.branch_failures_only
            && ct.cut.is_none()
            && ct.unknown.is_none()
            && ct.prov_fail.is_none()
            && ct.unsupported.is_none()
            && let Some(fid) = callee
        {
            for addr in returned_slots(job, fid) {
                let a = ctx.tm.konst(32, addr as u64);
                let v = m.peek32(ctx, job.image, a);
                if !ct.mentions(ctx, v) {
                    facts.public_slots.insert(addr);
                }
            }
        }
        public_result_word = spec.slot_return(name).filter(|a| facts.public_slots.contains(a));
        let borrowed = callee
            .filter(|_| all)
            .and_then(|fid| borrowed_secrets(ctx, job, ct, m, ev, fid, &vals));
        if !ct.call_body_masks(
            ctx,
            m.at,
            name,
            &vals,
            nparams,
            all && borrowed.is_none(),
            &public,
            &places,
            regs,
            Some(facts),
            borrowed.as_deref().unwrap_or_default(),
        ) {
            return;
        }
        pointees = ct.last_pointees().to_vec();
    } else {
        // (A memory routine's policy, that its time depends on its addresses and length only,
        // is what its code is checked for (`verify::library_routines`): where the call reaches no
        // code, the routine is an unknown function like any other.)
        let code = library_code(job.image, job.env, routine);
        let mem = crate::ct::mem_policy(name).is_some();
        // (Whether the routine's meaning is taken: its code is here, or it is given.)
        let meant = !mem || code || library_meaning(job, routine);
        let (policy, is_ct) = if !meant {
            (vec![Arg::Public; vals.len()], false)
        } else {
            if mem && !code {
                note_meaning(job, routine);
            }
            crate::ct::call_policy(&spec, name, vals.len())
        };
        let args: Vec<(T, Arg)> = vals.iter().copied().zip(policy).collect();
        let passed = ct.call(ctx, m.at, name, &args);
        if memory {
            ct.memory_to(m.at, name);
            if name == crate::c::exec::INDIRECT && !is_ct && ct.violation.is_some() {
                // No contract describes the memory the target leaves.
                // Only a path whose caller already fails can enter this
                // context. Keep the violation and check later callees
                // for the unknown memory separately (#74).
                ct.after_indirect = true;
            }
        }
        if let Some((dest, w)) = write {
            // A linked wipe can be called through a wrapper whose length
            // becomes constant only at the outer call. Take the actual
            // ABI operands and require the linked routine's contract.
            if code
                && matches!(
                    routine,
                    "explicit_bzero" | "bzero" | "__aeabi_memclr" | "__aeabi_memclr4" | "__aeabi_memclr8"
                )
                && matches!(w, crate::ct::MemWrite::Fill(None))
            {
                note_meaning(job, routine);
                ct.wrote_wipe(ctx, m.regs[0], m.regs[1]);
            }
            // (A memory routine whose meaning is taken writes every byte of its length, which
            // the source's range of a constant length says: see `ct::Checker::wrote`.)
            if meant
                && let (Some(&d), Some((_, len))) = (vals.get(dest), ev.range)
                && let Some(n) = ctx.tm.as_const(len)
            {
                ct.wrote(ctx, d, n.min(u32::MAX as u64) as u32);
            }
            // What a memory routine leaves behind is what it stores (and what it read, in
            // registers): bytes copied from where secrets may be, a secret fill byte.
            // Zeros, a public fill byte and public bytes copied leave nothing secret, the
            // addresses and the length being public (`mem_policy`): two runs store the same
            // bytes at the same places, and the registers the routine returns or clobbers
            // hold values computed from its public arguments and the public bytes it read.
            let secret = match w {
                crate::ct::MemWrite::Copy(_) => copies_secret,
                crate::ct::MemWrite::Fill(Some(i)) => vals.get(i).is_some_and(|&v| !ct.independent(ctx, v)),
                crate::ct::MemWrite::Fill(None) => false,
            };
            if !secret && !passed {
                return;
            }
            if code {
                ct.callees.insert(routine.to_string());
            }
            if !secret {
                return;
            }
            if let Some(&d) = vals.get(dest) {
                ct.copy_into_declared_public(ctx, d, m.at, name);
            }
            // A freestanding call has no source-side range. The actual
            // library entry still receives a length in its ABI register.
            // Use it only under the corresponding contract, whose proof
            // the caller depends on. This bounds possible secret writes.
            // It does not establish that a word was initialized (#74).
            let len = ev.range.map(|r| r.1).or_else(|| {
                if !meant {
                    return None;
                }
                let i = match routine {
                    "memcpy" | "memmove" | "memset" | "explicit_memset" | "__aeabi_memcpy" | "__aeabi_memcpy4"
                    | "__aeabi_memcpy8" | "__aeabi_memmove" | "__aeabi_memmove4" | "__aeabi_memmove8" => 2,
                    "__aeabi_memset" | "__aeabi_memset4" | "__aeabi_memset8" => 1,
                    _ => return None,
                };
                Some(m.regs[i])
            });
            // For a variable-length copy directly through a structure's
            // array member, treat all its bytes as possibly secret. Keep
            // the check on the actual pointer, size and copy contract
            // above. This says nothing about which bytes were written.
            secret_copy = vals.get(dest).map(|&d| {
                if meant
                    && ev.library
                    && let Some((base, size)) = ev.copy_member
                    && let crate::ct::Dest::Param(i) = ct.dest_kind(ctx, base)
                    && ct.dest_kind(ctx, d) == crate::ct::Dest::Param(i)
                {
                    (base, Some(ctx.tm.konst(32, size as u64)))
                } else {
                    (d, len)
                }
            });
        } else if !passed && !memory {
            return;
        } else if !is_ct
            && !mem
            && memory
            && ct.violation.is_some()
            && let Some(addr) = called
            && matches!(locs.first(), Some(Some(ArgLoc::Reg(0))))
            && vals.first() == Some(&m.regs[0])
            && let Some(n) = leaf_writes::extent(ctx, job, ct, ev, addr, m.regs[0])
        {
            // The unchecked call remains a violation. Bound only the
            // memory it can leave secret for later checks (#74).
            secret_copy = Some((m.regs[0], Some(n)));
        }
        if is_ct {
            ct.callees.insert(routine.to_string());
        }
    }
    // What the callee returns or leaves behind is secret from now on.
    let mut results = Vec::new();
    // (Except what a memory routine returns: its destination, as `memcpy`, `memmove` and
    // `memset` do, or what its public sizes decide, as `memset_s` does; never the bytes.
    // And the value returned by a function whose check finds it independent of the secrets
    // it is given: see `ct::Checker::returned`.)
    if let Some((r, _)) = ev.ret
        && write.is_none()
    {
        if ct.after_indirect {
            results.push(r);
        } else if body.is_some() && spec.returns_public(name) {
            ct.public_return(name);
        } else if let Some(addr) = public_result_word {
            ct.used_words.insert(name.to_string(), addr);
        } else {
            results.push(r);
        }
    }
    results.extend(ev.ret_high);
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
    // (The contents of the local objects the callee may have written, by object.)
    let mut contents: Vec<Vec<(u32, u8, T)>> = Vec::new();
    for obj in &ev.escaped {
        // (Bytes the call did not write are what they were; members declared public hold no
        // secret, see `ct::Checker::public_at`.)
        let mut here = Vec::new();
        for p in obj.post.iter().filter(|p| !obj.kept(p)) {
            if !ct.public_in_object(obj.ty, p.0, p.1 as u32) {
                here.push(*p);
            }
        }
        contents.push(here);
        havoc.extend(obj.dynamic.as_ref().and_then(|d| d.havoc));
    }
    if let Some((dest, len)) = secret_copy {
        results.extend(contents.iter().flatten().map(|p| p.2));
        // (Secrets in memory before the call stay where they were: memory after it is a new
        // snapshot, see `ct::Checker::keep_secret_stores`.)
        let memory = secret_in_memory(ctx, ct, m, ev);
        // A leaf writing into a local still starts a new world snapshot.
        if (ct.copied_to_len(ctx, dest, len, &results, &havoc, ev.epoch + 1) || write.is_none()) && memory {
            let all = m.mem.world.iter().chain(&ev.writes);
            let havoc = all.clone().any(|w| w.havoc.is_some());
            let stores: Vec<(T, T)> = all.filter(|w| w.havoc.is_none()).map(|w| (w.addr, w.val)).collect();
            if !ct.keep_secret_stores(ctx, &stores, havoc, m.mem.epoch, ev.epoch + 1) {
                ct.world_secret_from(ctx, ev.epoch + 1);
            }
        }
        return;
    }
    // No summary from the ordinary check applies to a call made
    // after an unchecked callback. Keep all its results secret.
    if ct.after_indirect {
        results.extend(contents.iter().flatten().map(|p| p.2));
        ct.secret_results(ctx, &results, ev.epoch + 1, &havoc);
        return;
    }
    // A callee that stores secrets only behind pointer parameters leaves nothing new in
    // memory this function treats as public, where this call passes for each of them memory
    // it marks secret or a local object (whose contents are among the results); memory
    // behind a parameter of this function is a store of its own there, after which all of
    // memory is secret (see `ct::Checker::secret_store_to`).  It stored them through those
    // arguments itself, as far as its own callers are concerned.
    let mut behind = spec.dirty_params(name);
    // Exclude only the stores whose own paths rule out this argument.
    // Other parameters (including aliases), fixed stores and a dirty
    // world still have their usual effects.
    if let Some(guarded) = spec.nonnull_stores(name) {
        behind.retain(|&i| {
            let null = vals
                .get(i)
                .zip(ev.args.get(i))
                .is_some_and(|(&v, &(a, _))| v == a && ctx.tm.width(v) == 32 && ctx.tm.as_const(v) == Some(0));
            !null || !guarded.contains(&i)
        });
    }
    // (The words the callee writes on every path that returns: written by this function, as
    // far as its own callers are concerned, see `ct::Checker::wrote_callee`.)
    if body.is_some() {
        ct.wrote_callee(ctx, name, &vals);
    }
    // (Into memory this function declares public, such a store is a violation, as a store of
    // its own there is: see `ct::Checker::store_declared_public`.)
    for &i in &behind {
        if let Some(&v) = vals.get(i) {
            ct.copy_into_declared_public(ctx, v, m.at, name);
        }
    }
    // (By argument: the words behind it the callee writes on every path that returns.)
    let written: Vec<crate::ct::StoreMask> = (0..vals.len())
        .map(|i| {
            if body.is_some() {
                ct.call_writes(ctx, name, i, &vals, false)
            } else {
                0
            }
        })
        .collect();
    let mut world = false;
    // (Where the callee may have stored secrets, when its extent says: the places, from the
    // address each argument holds, see `ct::Checker::dirty_extents`.)
    let mut places: Vec<(T, u32)> = Vec::new();
    // (By argument: the words behind it the callee may have made secret, `None` for all, and
    // whether it is built of a pointer parameter of this function.)
    let mut extents: Vec<(usize, Option<crate::ct::StoreMask>, bool)> = Vec::new();
    let clean = body.is_some()
        && !spec.is_dirty(name)
        && behind.iter().all(|&i| {
            let Some(&v) = vals.get(i) else { return false };
            let extent = spec.store_mask(name, i);
            let kind = ct.dest_kind(ctx, v);
            extents.push((i, extent, matches!(kind, crate::ct::Dest::Param(_))));
            // This memory is already secret here. Keep the store mask for
            // our callers, which may pass a public object instead (#74).
            if pointees.get(i).copied().unwrap_or(false) {
                return true;
            }
            let runs = |ctx: &mut Ctx| -> Vec<(T, u32)> {
                (crate::ct::store_runs(extent.unwrap_or(0)).into_iter())
                    .map(|(off, n)| (ctx.tm.add_const(v, off as u64), n))
                    .collect()
            };
            match kind {
                crate::ct::Dest::Frame => true,
                crate::ct::Dest::Param(_) if extent.is_some() => {
                    places.extend(runs(ctx));
                    true
                }
                crate::ct::Dest::Param(_) => {
                    world = true;
                    true
                }
                crate::ct::Dest::Other if extent.is_some() => {
                    places.extend(runs(ctx));
                    true
                }
                _ => false,
            }
        });
    if clean {
        // Static objects have the same addresses in both functions. Keep
        // the callee's writes there for our callers, and for our own loads
        // after the call, even at addresses that may alias a parameter.
        if let Some(words) = spec.fixed_stores(name) {
            if !ct.dirty {
                ct.fixed_stores.extend(words);
                ct.dirty = ct.fixed_stores.len() > crate::ct::PLACE_WORDS as usize;
            }
            for (lo, hi) in crate::ct::fixed_runs(words) {
                places.push((ctx.tm.konst(32, lo), (hi - lo) as u32));
            }
        }
        for &i in &behind {
            let Some(&v) = vals.get(i) else { continue };
            match extents.iter().find(|e| e.0 == i).and_then(|e| e.1) {
                // (Stores of this function's own, as far as its callers are concerned: at
                // those places.)
                Some(w) => {
                    for (off, n) in crate::ct::store_runs(w) {
                        let a = ctx.tm.add_const(v, off as u64);
                        let size = ctx.tm.konst(32, n as u64);
                        ct.secret_store_sized(ctx, a, size);
                    }
                }
                _ => ct.secret_store_to(ctx, v),
            }
        }
        // (The contents of a local object after the call: secret where the callee may have
        // stored secrets, or where the object held one at the call; the rest holds what it
        // held, or what the callee stored there, public.  See `local_secret_bytes`.)
        for (k, obj) in ev.escaped.iter().enumerate() {
            let secret = local_secret_bytes(ctx, ct, ev, name, obj, &behind, &pointees, &extents, &written);
            for p in &contents[k] {
                if secret
                    .as_ref()
                    .is_none_or(|s| (p.0..p.0 + p.1 as u32).any(|b| s.contains(&b)))
                {
                    results.push(p.2);
                }
            }
        }
        ct.clean_results(ctx, name, &results, &havoc);
        // (What was secret in memory before the call still is: the places this function
        // stored secrets at, when that is all, else all of memory.)
        if memory && !world {
            let all = m.mem.world.iter().chain(&ev.writes);
            let havoc = all.clone().any(|w| w.havoc.is_some());
            let stores: Vec<(T, T)> = all.filter(|w| w.havoc.is_none()).map(|w| (w.addr, w.val)).collect();
            world = !ct.keep_secret_stores(ctx, &stores, havoc, m.mem.epoch, ev.epoch + 1);
        }
        if world {
            ct.world_secret_from(ctx, ev.epoch + 1);
        } else {
            // The callee gives a word a public value if every returning
            // path writes it and no secret store can reach it. Stores via
            // unmarked arguments are in places. A different marked writer
            // may alias a marked argument without appearing there (#74).
            let mut fresh: Vec<(T, u32)> = Vec::new();
            let marked = |i: usize| pointees.get(i).copied().unwrap_or(false);
            for (i, &w) in written.iter().enumerate() {
                if w == 0 || (marked(i) && behind.iter().any(|&j| j != i && marked(j))) {
                    continue;
                }
                let w = if behind.contains(&i) {
                    match spec.store_mask(name, i) {
                        Some(e) => w & !e,
                        None => 0,
                    }
                } else {
                    w
                };
                for (off, n) in crate::ct::store_runs(w) {
                    fresh.push((ctx.tm.add_const(vals[i], off as u64), n));
                }
            }
            ct.fresh_from(ctx, ev.epoch + 1, name, &fresh);
            ct.secret_places_from(ctx, ev.epoch + 1, &places);
        }
    } else {
        results.extend(contents.iter().flatten().map(|p| p.2));
        ct.secret_results(ctx, &results, ev.epoch + 1, &havoc);
    }
}

/// Candidates for a caller to show public at a getter's entry (#74).
/// Check only a direct return of an internal pointer whose address is
/// never taken. This selects which words to read at the call. Even a
/// non-escaping pointer can have had a secret stored into it by name.
fn returned_slots(job: &Job, fid: u32) -> BTreeSet<u32> {
    use crate::c::ast::{EK, Term};
    let mut slots = BTreeSet::new();
    let f = &job.prog.funcs[fid as usize];
    if !job.prog.is_ptr(f.ty.ret) {
        return slots;
    }
    let Some(body) = &f.body else { return slots };
    for block in &body.blocks {
        let Term::Ret(Some(ret)) = &block.term else { continue };
        let mut e = ret;
        while let EK::Cast(x) = &e.kind
            && job.prog.is_ptr(x.ty)
        {
            e = x;
        }
        if let EK::Load(x) = &e.kind
            && let EK::Global(g) = x.kind
            && let Some(&(addr, 4)) = job.env.sealed.get(&g)
            && job.prog.is_ptr(x.ty)
            && !job.prog.globals[g as usize].is_volatile
            && !job.env.holders.values().any(|globals| globals.contains(&g))
        {
            slots.insert(addr);
        }
    }
    slots
}

/// What the call `ev` shows of the arguments it passes (`vals`, the binary's, proved equal to
/// the source's `ev.args`) for the callee's pointer parameters (`pointers[i]`), for a callee
/// whose code is checked here (see `ct::Facts`): per argument, a run of addresses from its
/// value none of which is 0.
///
/// Soundness.  Each run is shown on this path, before the call, of the value the callee
/// receives:
/// * The address of a local object of this function plus a constant `k` (on the source's
///   side, its private base plus `k`): the object's bytes, from `-k` on, `size` of them.  No
///   object holds address 0 (a pointer to an object compares unequal to a null pointer, C11
///   6.3.2.3p3) or wraps around the end of the address space (C11 6.5.6p8 defines the
///   address one past its end); the source's model takes both of a live object's address
///   (see `c::exec::CExec::truth`), and the binary's argument is proved equal to it.
/// * A value that is the entry value of a parameter of this function plus a constant, where
///   this function is checked assuming a run from that parameter (see
///   `ct::Checker::span_of`): the same run, moved by the constant.  The assumption holds at
///   every call this function's check speaks of (see `ct::Checker::implied_here`).
/// * A constant `c` other than 0: the addresses from `1 - c` to `2^32 - 1 - c` away, the
///   values 1 to 2^32 - 1.
/// * A value the path condition (with this function's own facts) shows is not 0: the one
///   address.
fn call_facts(ctx: &mut Ctx, ct: &mut Checker, ev: &Event, vals: &[T], pointers: &[bool]) -> crate::ct::Facts {
    let mut facts = crate::ct::Facts::default();
    for (i, &v) in vals.iter().enumerate() {
        if !pointers.get(i).copied().unwrap_or(false) || ctx.tm.width(v) != 32 {
            continue;
        }
        let c = ev.args.get(i).map(|a| a.0).filter(|&c| ctx.tm.width(c) == 32);
        let local = c.and_then(|c| {
            let (terms, k) = ctx.tm.linear(c);
            let [(t, 1)] = terms[..] else { return None };
            let obj = ev
                .escaped
                .iter()
                .find(|o| o.base == t && o.dynamic.is_none() && o.size > 0)?;
            Some((-(k as u32 as i32 as i64), obj.size as u64))
        });
        let span = local
            .or_else(|| ct.span_of(ctx, v))
            .or_else(|| c.and_then(|c| ct.span_of(ctx, c)))
            .or_else(|| {
                let k = ctx.tm.as_const(v).or_else(|| c.and_then(|c| ctx.tm.as_const(c)))?;
                let k = k & 0xffff_ffff;
                (k != 0).then(|| (1 - k as i64, (1u64 << 32) - 1))
            })
            .or_else(|| {
                let zero = ctx.tm.konst(32, 0);
                let ne = ctx.tm.ne(v, zero);
                ct.implied_here(ctx, ne).then_some((0, 1))
            });
        if let Some(s) = span {
            facts.spans.insert(i, s);
        }
    }
    facts
}

/// The bytes (offsets) of local object `obj` that may hold secrets after the call `ev`, to a
/// callee taken not to leave secrets in memory but behind its parameters `behind`
/// (`pointees`: those this call marks as pointing to secret memory; `extents`: for each of
/// the others, the words behind it where the callee may store secrets, see
/// `ct::Checker::dirty_extents`, and whether the argument is built of a pointer parameter of
/// this function); `None` for every byte.  `written`: by argument, the words behind it the
/// callee writes on every path that returns (see `ct::Checker::written_words`).
///
/// Soundness.  The callee is checked, for (a superset of) what this call gives it, to store
/// values that depend on the secrets nowhere but behind those parameters, and behind each
/// within the words of its extent from the address the parameter holds.  An argument that
/// is, on the source's side, the base of a local object plus a constant (the binary's
/// argument is proved equal to it) points into that object at a known offset, and those
/// words are bytes of it there.  One built of a pointer parameter of this function points
/// into no local object of its frame (which did not exist when the parameter got its
/// value).  Any other argument may point into the object: every byte is secret, and so it
/// is where the words have no bound.  Any other byte holds after the call what it held at
/// the call, or a value the callee stored that depends on nothing but what it treats as
/// public, which this function treats as public too.  A byte of the words the callee writes
/// on every path that returns, from such an argument, holds such a value (or one of its
/// extent, secret above): it is public, whatever it held at the call (the result rests on
/// the callee's check, `assumed_written`).  Any other byte is secret where the object held,
/// at the call, a value that depends on the secrets, or bytes the source left indeterminate
/// (whatever the binary held there, perhaps an earlier secret).
#[allow(clippy::too_many_arguments)]
fn local_secret_bytes(
    ctx: &mut Ctx,
    ct: &mut Checker,
    ev: &Event,
    callee: &str,
    obj: &crate::sym::Escaped,
    behind: &[usize],
    pointees: &[bool],
    extents: &[(usize, Option<crate::ct::StoreMask>, bool)],
    written: &[crate::ct::StoreMask],
) -> Option<BTreeSet<u32>> {
    if obj.dynamic.is_some() {
        return None;
    }
    // (The offset into `obj` an argument points to, where it is the object's base plus a
    // constant on the source's side; `Err(())` where it may point into it at an offset not
    // known; `Ok(None)` where it points into another object.)
    let offset = |ctx: &Ctx, i: usize| -> Result<Option<u32>, ()> {
        let c = ev.args.get(i).ok_or(())?.0;
        let (terms, k) = ctx.tm.linear(c);
        match terms[..] {
            [(t, 1)] if ev.escaped.iter().any(|o| o.base == t) => Ok((t == obj.base).then_some(k as u32)),
            _ => Err(()),
        }
    };
    let mut secret = BTreeSet::new();
    for &i in behind {
        if pointees.get(i).copied().unwrap_or(false) {
            continue;
        }
        let &(_, w, param) = extents.iter().find(|e| e.0 == i)?;
        let k = match offset(ctx, i) {
            Ok(Some(k)) => k,
            Ok(None) => continue,
            Err(()) if param => continue,
            Err(()) => return None,
        };
        for (off, n) in crate::ct::store_runs(w?) {
            secret.extend((0..n).map(|b| k.wrapping_add(off + b)));
        }
    }
    // (The bytes the callee gives a value to, on every path that returns.)
    let mut given = BTreeSet::new();
    for (i, &w) in written.iter().enumerate() {
        if w == 0 {
            continue;
        }
        let Ok(Some(k)) = offset(ctx, i) else { continue };
        for (off, n) in crate::ct::store_runs(w) {
            given.extend((0..n).map(|b| k.wrapping_add(off + b)));
        }
    }
    // (What the object held at the call: every byte covered by a value that depends on no
    // secret, or written by the callee, or secret.)
    let (mut public, mut held) = (BTreeSet::new(), BTreeSet::new());
    for &(off, size, v) in &obj.pre {
        let bytes = off..off + size as u32;
        match v {
            Some(v) if !ct.mentions(ctx, v) => public.extend(bytes),
            _ => held.extend(bytes),
        }
    }
    let held_only: Vec<u32> = (0..obj.size.max(held.last().map_or(0, |&b| b + 1)))
        .filter(|b| !given.contains(b) && (held.contains(b) || !public.contains(b)))
        .collect();
    // (Bytes the callee's written words, were they known, could make public.)
    if held_only.iter().any(|b| !secret.contains(b)) {
        ct.wants_written.insert(callee.to_string());
    }
    secret.extend(held_only);
    Some(secret)
}

/// The function returns on this path, the source's return value being `ret` (proved equal to
/// what the binary returns): whether the bits its callers read are independent of the
/// secrets (see `ct::Checker::returned`).  A structure (in memory or in registers) is not
/// checked and counts as secret, and so does a result none of the callers uses (the binary
/// need not compute it, and it is not compared).
pub(super) fn ct_return(ctx: &mut Ctx, job: &Job, ct: &mut Checker, m: &Machine, ret: Option<T>) {
    let p = job.prog;
    let f = &p.funcs[job.fid as usize];
    // (A path taken to end in a function that does not return has returned: what it did
    // was not checked, see `ct::Checker::returned_failing`.)
    ct.returned_failing();
    // (Before anything about the value: the words a path writes count for every path that
    // returns, see `ct::Checker::return_written`.)
    ct.return_written(ctx);
    let Some(v) = ret else { return };
    let ret_ty = crate::rust::unwrap_transparent(p, f.ty.ret);
    let got = if !job.result_unused
        && (crate::rust::native_slice_result(p, job.fid) || crate::rust::tagged::raw_variant(p, ret_ty).is_some())
    {
        Some(ctx.tm.concat(m.regs[1], m.regs[0]))
    } else if !job.result_unused && crate::rust::tagged::thin_variant(p, ret_ty).is_some() {
        // The private tag and pointer have one observable ABI word.
        Some(m.regs[0])
    } else if job.result_unused || matches!(p.ty(ret_ty), Type::Record(_)) {
        None
    } else if job.hard && p.is_float(ret_ty) {
        Some(if ctx.tm.width(v) == 64 {
            ctx.tm.concat(m.fregs[1], m.fregs[0])
        } else {
            m.fregs[0]
        })
    } else if ctx.tm.width(v) == 64 {
        Some(ctx.tm.concat(m.regs[1], m.regs[0]))
    } else {
        // (The caller reads the value extended from its width: see `Machine::finish_call`.)
        let w = ctx.tm.width(v);
        Some(ctx.tm.trunc(m.regs[0], w))
    };
    ct.returned(ctx, got);
}

/// The checker for an attempt at function `fid`, if it is marked constant time.
#[allow(clippy::too_many_arguments)]
pub(super) fn ct_setup(
    ctx: &mut Ctx,
    opts: &Options,
    prog: &Program,
    fid: u32,
    args: &[T],
    words: &[Vec<T>],
    pre: &[T],
    regs: &[T; 16],
) -> Option<std::rc::Rc<std::cell::RefCell<Checker>>> {
    let spec = opts.ct_spec.as_ref()?;
    // (Every other register at the entry, for a function checked with those that carry no
    // parameter secret: see `ct::Spec::checker_with`.  The machine starts from these symbols.)
    use crate::ct::{RegName, reg_bit};
    let mut others: Vec<(T, String, u64)> = (0..13)
        .map(|i| (regs[i], format!("r{i}"), reg_bit(RegName::Core(i as u8))))
        .collect();
    for i in 0..32u8 {
        others.push((
            ctx.named_sym(&format!("s{i}"), 32),
            format!("s{i}"),
            reg_bit(RegName::S(i)),
        ));
    }
    for (i, f) in ["n", "z", "c", "v"].into_iter().enumerate() {
        let i = i as u8;
        let up = f.to_uppercase();
        others.push((
            ctx.named_sym(&format!("flag.{f}"), 1),
            format!("flag {up}"),
            reg_bit(RegName::Flag(i)),
        ));
        let fp = ctx.named_sym(&format!("fpflag.{f}"), 1);
        others.push((fp, format!("FPSCR flag {up}"), reg_bit(RegName::FpFlag(i))));
    }
    let c = spec.checker_with(ctx, prog, fid, args, words, pre, &others)?;
    Some(std::rc::Rc::new(std::cell::RefCell::new(c)))
}

/// The source line of violation `v`: from the debug information, else the source branch that
/// makes the same decision.
fn ct_source(job: &Job, v: &Violation) -> Option<(String, u32)> {
    job.image.lines.at(v.addr).map(|(f, l)| (f.to_string(), l)).or_else(|| {
        let loc = job.prog.cov_info.get(v.cov? as usize)?.1;
        Some((job.prog.files.get(loc.file as usize)?.clone(), loc.line))
    })
}

/// Possible secret stores discovered before trying an inductive proof.
/// A step starts in a hypothetical state. If the proof fails, stores in
/// this state can be unreachable, e.g. the first index can put a store
/// one word before an array in a loop with a pre-increment (#74).
///
/// Only a successful proof can replace exploration. An unsuccessful
/// attempt contributes no paths to the result. Keep the stores of the
/// explored paths and collect more on any subsequent exploration. A
/// bounded result still bounds every caller relying on this summary.
/// This never rolls back a violation or a callee obligation.
pub(super) struct StoreCheckpoint {
    dirty: bool,
    fixed: BTreeSet<u32>,
    params: BTreeSet<usize>,
    nonnull: BTreeSet<usize>,
    extents: BTreeMap<usize, Option<u64>>,
    masks: BTreeMap<usize, Option<crate::ct::StoreMask>>,
}

impl StoreCheckpoint {
    pub(super) fn save(c: &Checker) -> Self {
        Self {
            dirty: c.dirty,
            fixed: c.fixed_stores.clone(),
            params: c.dirty_params.clone(),
            nonnull: c.nonnull_stores.clone(),
            extents: c.dirty_extents.clone(),
            masks: c.store_masks.clone(),
        }
    }

    pub(super) fn restore(self, c: &mut Checker) {
        c.dirty = self.dirty;
        c.fixed_stores = self.fixed;
        c.dirty_params = self.params;
        c.nonnull_stores = self.nonnull;
        c.dirty_extents = self.extents;
        c.store_masks = self.masks;
    }
}

/// The claim of a function whose timing was not checked at all: `note` says why.
pub(super) fn ct_unchecked(note: &str) -> Outcome {
    Outcome {
        claim: "inconclusive",
        note: note.into(),
        violation: None,
        source: None,
        violations: Vec::new(),
        callee_violations: Vec::new(),
        rests_on: Vec::new(),
        needs: Vec::new(),
        checked_for: Vec::new(),
        later: BTreeMap::new(),
        after_indirect: Vec::new(),
        dirty: true,
        fixed_stores: BTreeSet::new(),
        dirty_params: Vec::new(),
        nonnull_stores: BTreeSet::new(),
        dirty_extents: Vec::new(),
        store_masks: BTreeMap::new(),
        written: Vec::new(),
        writes: Default::default(),
        assumed_written: Vec::new(),
        wants_written: Vec::new(),
        fatal: Vec::new(),
        assumed_clean: Vec::new(),
        public_return: false,
        return_word: None,
        used_words: BTreeMap::new(),
        assumed_public_return: Vec::new(),
        assumed_public: Vec::new(),
        perturbed: false,
        cut_short: None,
        confirmed: None,
        open: false,
        not_reached: Vec::new(),
    }
}

/// A claim confined to completed paths, pending any independent library proof.
pub(super) const CT_PATHS: &str = "constant time on the explored paths only";
/// What the claim of a function says when `--timeout` left no time to start its check.
pub(super) const CT_NOT_STARTED: &str = "constant time not checked: no time left under --timeout";
/// The note of a function marked constant time whose verification did not end (given up for
/// memory, stopped at its cap on terms, or failed: see `guarded`).
pub(super) const CT_GIVEN_UP: &str = "constant time not checked: the verification of the function did not end";

/// Whether `r`, the result of a function's check for its own marks alone (before the
/// checks of `ct_pass`), is a violation that those checks cannot take back.
///
/// The checks of `ct_pass` give a function more secrets (what its callers give it, what
/// its callees leave in memory or return), under which a violation stays one, with one
/// exception: bytes of a local object taken as secret for want of the words a callee
/// writes (`wants_written`) become public once those words are known.  A violation of
/// such a check may be an artefact (#74: the address of a local buffer taken as a secret
/// value), and so may every violation of a callee given what that check took as secret.
fn own_violation(r: &FuncReport, spec: &crate::ct::Spec) -> bool {
    let name = r.name.split_once(" @ 0x").map_or(r.name.as_str(), |s| s.0);
    matches!(r.status, Status::CtViolation(_))
        && spec.is_ct(name)
        && r.constant_time.as_ref().is_some_and(|c| c.wants_written.is_empty())
}

/// What the status of a violation says when the checks did not settle in time.
pub(super) const CT_UNCONFIRMED: &str =
    "constant time not established: no time left under --timeout to settle the checks of its callers and callees";

/// The checks of `ct_pass` did not get the time to end, and `o` is a violation other
/// than a marked function's own (see `own_violation`).  A run with the time may take
/// it back: it is not reported as one, and no caller's verdict rests on it as one.
/// The status keeps what was found, as not confirmed.
fn ct_unconfirmed(o: &mut FuncOutcome) {
    let r = &mut o.report;
    r.status = Status::Inconclusive(format!("{CT_UNCONFIRMED} (not confirmed: {})", r.status.detail()));
    if let Some(c) = &mut r.constant_time {
        c.claim = "inconclusive";
        c.note = CT_UNCONFIRMED.into();
        c.violation = None;
        c.source = None;
        c.violations.clear();
        c.callee_violations.clear();
        c.cut_short = None;
    }
    o.cov.clear();
    o.bytes.clear();
}

/// No time was left to check `old` again for more secrets (see `ct_pass`).  A
/// violation already found is kept and asks for no further check; whether it is
/// reported as one is decided at the end (see `own_violation`).  Anything else
/// keeps its verdict on equivalence out of the claim: its timing was not checked
/// for what its callers give it.
fn ct_not_rechecked(old: &mut FuncOutcome) {
    let r = &mut old.report;
    if matches!(r.status, Status::CtViolation(_)) {
        if let Some(c) = &mut r.constant_time {
            c.assumed_clean.clear();
            c.assumed_public_return.clear();
            c.assumed_written.clear();
            c.used_words.clear();
        }
        return;
    }
    r.constant_time = Some(ct_unchecked(CT_NOT_STARTED));
    if matches!(r.status, Status::Proved) || (matches!(r.status, Status::Bounded(_)) && !r.not_started()) {
        r.status = Status::Inconclusive(format!(
            "{CT_NOT_STARTED} for the check with the secrets its callers give it"
        ));
        old.cov.clear();
        old.bytes.clear();
    }
}

/// What the deadline of the run left unchecked leaves more than itself open.  A check that
/// was not made for want of time (`unmade`: a job of `ct_pass` with no time left, one that
/// kept what the first part of the run had found, one that the deadline struck; and a
/// marked function that was never started), or that its share of the time left cut short,
/// is one that a run with the time makes, or makes to its end.  What it then gives the
/// functions it calls is not known, nor what it leaves in memory, returns or writes.  So
/// in a run with the time
///
/// * every function such a check may call, directly or through others, may be checked for
///   more (the calls of the source: the check alone could tell which of them it gives
///   secrets).  One that is constant time for the callers whose checks were made may be a
///   violation there, and each of those callers with it.  Where `top` gives `mid` a secret
///   and `top2` gives one to `mid` through three helpers, the checks cut after their second
///   round read `PROVED mid [constant time, checked for caller top]` and `PROVED top
///   [constant time]`, the last of the three helpers naming `mid` as not checked for what
///   it may give it; with the time both are violations (issue #237);
/// * every function whose check took something of such a function is checked again: that
///   it leaves no secret behind, what it returns or writes (the lists of `Outcome`).  The
///   rounds of `ct_pass` say so of the checks they could not make, and not of these.
///
/// And so for what those call, and for what took something of those.  All these are open
/// (`Outcome::open`), and none keeps a claim that the run with the time may not have: a
/// claim of constant time becomes that of a function that was not checked for what its
/// callers give it (as `ct_not_rechecked` says), or, where it is only that its check took
/// something of an open function, one that is not established, naming those functions
/// (`CT_UNCONFIRMED`).  Not the claim of the check that was cut itself, where nothing else
/// leaves it open: it says what it explored, and what cut it.
///
/// What a check gave its callees is kept, and its callees still say whom they were checked
/// for.  So a function that gives its secret to one with a violation that stands is a
/// violation (`ct_callees`), as in the run with the time: where the rounds were cut, by a
/// callee that the check of its own marks gives secrets (`Outcome::confirmed`, set before).
///
/// A violation stands, more secrets take none back, and its line of further violations says
/// that the function was not checked again.  With one exception, that of `own_violation`:
/// a check that took bytes for secret for want of the words a callee writes, where that
/// callee is open, and every function such a check gives secrets to.  A violation found
/// there is not confirmed, unless it is the function's own (`own`), and nothing is a
/// violation through what such a check gave.
///
/// Nothing here happens in a run that no deadline cut: no check is open then.
fn ct_left_open(
    prog: &Program,
    outs: &mut [FuncOutcome],
    fids: &[u32],
    ats: &[Option<u32>],
    unmade: &HashSet<(u32, Option<u32>)>,
    own: impl Fn(u32, Option<u32>) -> Option<FuncOutcome>,
) {
    fn base(n: &str) -> &str {
        n.split_once(" @ 0x").map_or(n, |s| s.0)
    }
    let of_the_run = |o: &FuncOutcome| {
        (o.report.constant_time.as_ref()).is_some_and(|c| {
            (c.claim == "inconclusive" && c.note.starts_with(CT_NOT_STARTED)) || super::cut_by_share(&o.report)
        })
    };
    let mut open: Vec<bool> = (0..outs.len())
        .map(|i| of_the_run(&outs[i]) || unmade.contains(&(fids[i], ats[i])))
        .collect();
    let mut fresh: Vec<usize> = (0..outs.len()).filter(|&i| open[i]).collect();
    if fresh.is_empty() {
        return;
    }
    // (The functions that are open, and those an open check may call.)
    let mut names: BTreeSet<String> = BTreeSet::new();
    let mut below: HashSet<u32> = HashSet::new();
    // (The open functions that the check of `outs[i]` took something of.)
    let took = |i: usize, names: &BTreeSet<String>| -> BTreeSet<String> {
        let Some(c) = &outs[i].report.constant_time else {
            return BTreeSet::new();
        };
        (c.assumed_clean.iter())
            .chain(&c.assumed_public_return)
            .chain(c.used_words.keys())
            .chain(&c.assumed_written)
            .chain(&c.wants_written)
            .filter(|n| names.contains(n.as_str()))
            .cloned()
            .collect()
    };
    while !fresh.is_empty() {
        let mut stack: Vec<u32> = Vec::new();
        for &i in &fresh {
            names.insert(base(&outs[i].report.name).to_string());
            stack.push(fids[i]);
        }
        while let Some(f) = stack.pop() {
            for g in super::direct_callees(prog, f) {
                if below.insert(g) {
                    names.insert(prog.funcs[g as usize].name.to_string());
                    stack.push(g);
                }
            }
        }
        fresh = (0..outs.len())
            .filter(|&i| !open[i] && outs[i].report.constant_time.is_some())
            .filter(|&i| below.contains(&fids[i]) || !took(i, &names).is_empty())
            .collect();
        for &i in &fresh {
            open[i] = true;
        }
    }
    // The checks that took bytes for secret for want of the words an open function writes,
    // and the functions they give secrets to, in turn.
    let mut unsure: HashSet<String> = HashSet::new();
    loop {
        let mut grew = false;
        for o in outs.iter() {
            let Some(c) = &o.report.constant_time else { continue };
            let name = base(&o.report.name);
            if c.wants_written.iter().any(|n| names.contains(n.as_str())) || unsure.contains(name) {
                grew |= unsure.insert(name.to_string());
                for (n, _) in &c.needs {
                    grew |= unsure.insert(n.clone());
                }
            }
        }
        if !grew {
            break;
        }
    }
    let taken: Vec<BTreeSet<String>> = (0..outs.len()).map(|i| took(i, &names)).collect();
    for i in (0..outs.len()).filter(|&i| open[i]) {
        let unsure = unsure.contains(base(&outs[i].report.name));
        let o = &mut outs[i];
        let Some(c) = &mut o.report.constant_time else { continue };
        // (Where the rounds were cut, what is confirmed is settled already.)
        let unsure = unsure && c.confirmed.is_none();
        if unsure {
            c.confirmed = Some(BTreeSet::new());
        }
        if matches!(o.report.status, Status::CtViolation(_)) {
            if unsure {
                match own(fids[i], ats[i]) {
                    Some(own) => *o = own,
                    None => ct_unconfirmed(o),
                }
            }
        } else if matches!(c.claim, "proved" | "bounded") && (below.contains(&fids[i]) || !taken[i].is_empty()) {
            c.claim = "inconclusive";
            let why = if below.contains(&fids[i]) {
                c.note = CT_NOT_STARTED.into();
                format!("{CT_NOT_STARTED} for the check with the secrets its callers give it")
            } else {
                const LISTED: usize = 8;
                let mut list: Vec<String> = taken[i].iter().take(LISTED).cloned().collect();
                if taken[i].len() > LISTED {
                    list.push(format!("{} more", taken[i].len() - LISTED));
                }
                c.note = CT_UNCONFIRMED.into();
                format!("{CT_UNCONFIRMED} (not settled: {})", list.join(", "))
            };
            let r = &mut o.report;
            if matches!(r.status, Status::Proved) || (matches!(r.status, Status::Bounded(_)) && !r.not_started()) {
                r.status = Status::Inconclusive(why);
                o.cov.clear();
                o.bytes.clear();
            }
        }
        let Some(c) = &mut outs[i].report.constant_time else {
            continue;
        };
        c.open = true;
        if matches!(outs[i].report.status, Status::CtViolation(_)) {
            let again = CT_AGAIN.split_once(": ").map_or(CT_AGAIN, |s| s.1);
            match &mut c.cut_short {
                Some(why) if why.contains(again) => {}
                Some(why) => *why = format!("{why}; {again}"),
                None => c.cut_short = Some(CT_AGAIN.into()),
            }
        }
    }
}

/// The checks of `ct_pass` did not get the time to end, and the violations left in `outs`
/// are the established ones: those that the first check of a marked function found for its
/// own marks (see `own_violation`).  A marked function whose first check gives secrets to
/// a function that has one is a violation too, whatever became of its later checks: that
/// it gives them is what its first check found (`Outcome::confirmed`: no later check
/// makes these callees fewer), and the callee's violation stays one under any secrets
/// added to its marks.  A complete run reports it (`ct_callees`), so a run that was cut
/// does: a violation that was established is a fact about the code, and "not checked" is
/// for what was not established.
///
/// Such a function may have been left without the callees of its first check: its check
/// was to be made again and was not (`ct_not_rechecked`, which keeps nothing of it), or
/// the clock cut the check made again before the call.  It then read `constant time not
/// checked` beside the violation it gives its secrets to, and a run cut later could lose
/// what a run cut earlier had reported (the function is checked again only once a callee
/// was).  Here it is given back the callees of its first check that have an established
/// violation, with what it gives them: `ct_callees` makes the function a violation by
/// them, in the words of a complete run.  Only those: what it gives the other callees is
/// not known to be all of it, and no claim of theirs is to rest on it.  `first(i)`: the
/// result `outs[i]` had before the checks.  Repeated, for the callers of such a function.
fn ct_established<'a>(outs: &mut [FuncOutcome], first: impl Fn(usize) -> Option<&'a FuncOutcome>) {
    fn base(n: &str) -> &str {
        n.split_once(" @ 0x").map_or(n, |s| s.0)
    }
    let violation = |o: &FuncOutcome| matches!(o.report.status, Status::CtViolation(_));
    let mut bad: HashSet<String> = (outs.iter().filter(|o| violation(o)))
        .map(|o| base(&o.report.name).to_string())
        .collect();
    loop {
        let mut grew = false;
        for (i, o) in outs.iter_mut().enumerate() {
            if matches!(o.report.status, Status::CtViolation(_) | Status::Mismatch(_)) {
                continue;
            }
            let Some(c) = &mut o.report.constant_time else { continue };
            let Some(before) = first(i) else { continue };
            let Some(checked) = &before.report.constant_time else {
                continue;
            };
            let gives = |n: &String| c.confirmed.as_ref().is_some_and(|given| given.contains(n)) && bad.contains(n);
            let through: Vec<&(String, String)> = checked.rests_on.iter().filter(|r| gives(&r.0)).collect();
            if through.is_empty() {
                continue;
            }
            // (The paths its first check proved are proved: they count again, as they do
            // for any function with a violation.)
            if c.claim == "inconclusive" && c.note == CT_NOT_STARTED && o.cov.is_empty() && o.bytes.is_empty() {
                o.cov.clone_from(&before.cov);
                o.bytes.clone_from(&before.bytes);
            }
            for (name, _) in through {
                if !c.rests_on.iter().any(|r| r.0 == *name) {
                    c.rests_on.push((name.clone(), String::new()));
                }
                if !c.needs.iter().any(|d| d.0 == *name)
                    && let Some(d) = checked.needs.iter().find(|d| d.0 == *name)
                {
                    c.needs.push(d.clone());
                }
            }
            grew |= bad.insert(base(&o.report.name).to_string());
        }
        if !grew {
            break;
        }
    }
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
        violations: Vec::new(),
        callee_violations: Vec::new(),
        rests_on,
        needs: c.needs.iter().map(|(n, d)| (n.clone(), d.clone())).collect(),
        checked_for: Vec::new(),
        later: c.later.clone(),
        after_indirect: Vec::new(),
        dirty: c.dirty,
        fixed_stores: c.fixed_stores.clone(),
        dirty_params: c.dirty_params.iter().copied().collect(),
        nonnull_stores: c.nonnull_stores.clone(),
        dirty_extents: c.dirty_extents.iter().map(|(&i, &w)| (i, w)).collect(),
        store_masks: c.store_masks.clone(),
        written: (c.written_words.iter())
            .filter_map(|(&i, &(w, nonnull))| w.filter(|&w| w != 0).map(|w| (i, w, nonnull)))
            .collect(),
        writes: crate::ct::Writes {
            direct: c
                .written_masks
                .iter()
                .filter_map(|(&i, &(w, z))| w.filter(|&w| w != 0).map(|w| (i, (w, z))))
                .collect(),
            guarded: c.guarded_words.clone().unwrap_or_default(),
            sized: c.sized_writes.clone().unwrap_or_default(),
        },
        assumed_written: c.assumed_written.iter().cloned().collect(),
        wants_written: c.wants_written.iter().cloned().collect(),
        fatal: c.fatal.iter().cloned().collect(),
        assumed_clean: c.assumed_clean.iter().cloned().collect(),
        public_return: !c.ret_secret,
        return_word: c.return_word.flatten(),
        used_words: c.used_words.clone(),
        assumed_public_return: c.assumed_public_return.iter().cloned().collect(),
        assumed_public: c.assumed_public.iter().cloned().collect(),
        perturbed: c.predicated && !matches!(out.report.status, Status::Proved | Status::Bounded(_)),
        cut_short: None,
        confirmed: None,
        open: false,
        not_reached: Vec::new(),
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
        let source = ct_source(job, v);
        *status = Status::CtViolation(v.text(job.image, source.as_ref()));
        outcome.violations = (c.violations.iter()).map(|v| (v.clone(), ct_source(job, v))).collect();
        outcome.claim = "violation";
        outcome.note = "not constant time".into();
        outcome.violation = Some(v.clone());
        outcome.source = source;
        // (The instructions not checked, past those listed for another reason.)
        outcome.cut_short = c.cut.map(|why| {
            let n = (c.unchecked.iter())
                .filter(|&&a| !c.violations.iter().any(|v| v.addr == a))
                .count();
            match n {
                0 => format!("further violations not checked: {why}"),
                1 => format!("further violations not checked: {why} (1 instruction not checked)"),
                n => format!("further violations not checked: {why} ({n} instructions not checked)"),
            }
        });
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
                outcome.note = CT_PATHS.into();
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
    set_fatal_note(&mut outcome);
    out.report.constant_time = Some(outcome);
}

/// What a claim that excludes the runs ending in a function declared not to return says
/// (see `ct::Checker::fatal_condition`), after the note of the claim itself.
const FATAL_NOTE: &str = ", for the runs that do not end in ";

/// What a claim that rests on declarations of public memory says (see
/// `ct::Checker::public_at`), after the note of the claim itself.
const PUBLIC_NOTE: &str = ", assuming public: ";

/// Put the functions of `o.fatal` and the declarations of `o.assumed_public` on the claim's
/// note.
fn set_fatal_note(o: &mut Outcome) {
    if (o.fatal.is_empty() && o.assumed_public.is_empty()) || !matches!(o.claim, "proved" | "bounded") {
        return;
    }
    for cut in [FATAL_NOTE, PUBLIC_NOTE] {
        if let Some(at) = o.note.find(cut) {
            o.note.truncate(at);
        }
    }
    if !o.fatal.is_empty() {
        o.note = format!(
            "{}{FATAL_NOTE}{} (whether they do may depend on the secrets)",
            o.note,
            o.fatal.join(", ")
        );
    }
    if !o.assumed_public.is_empty() {
        o.note = format!("{}{PUBLIC_NOTE}{}", o.note, o.assumed_public.join(", "));
    }
}

/// A library contract settles what the code does for all callers,
/// including those which give it no secrets. Once they have used that
/// proof, apply any explicit timing request to the routine's own verdict.
/// For an implicit request only the caller needs the claim (`ct_callees`).
pub(super) fn ct_library_requests(report: &mut Report, spec: &crate::ct::Spec) {
    for f in &mut report.funcs {
        if f.library.is_none() || f.status != Status::Proved || !spec.is_ct(&f.name) {
            continue;
        }
        f.status = match &f.constant_time {
            Some(c) if c.claim == "proved" => continue,
            Some(c) if c.claim == "bounded" => Status::Bounded(c.note.clone()),
            Some(c) if c.claim == "unsupported" => Status::Unsupported(c.note.clone()),
            Some(c) => Status::Inconclusive(c.note.clone()),
            None => Status::Inconclusive("the library contract does not establish constant time".into()),
        };
    }
}

type CallerChecks = Vec<HashMap<String, (String, Option<String>)>>;

/// A helper can receive a public pointer to different secret words, or
/// even a secret pointer, depending on the caller (#74). Preserve the
/// combined verdict on the helper, but try a separate check for callers
/// with public argument values and compatible memory obligations.
///
/// Only a complete proof can discharge the narrower obligation. It must
/// cover the union of these callers' memory and register secrets without
/// relying on caller facts, match the effects those callers used, and
/// require no new assumptions. There is no need to repeat the fixed point
/// for a leaf with no new effects. Its only dependencies may be library
/// routines, whose verdicts are already available.
fn public_argument_checks(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    opts: &Options,
    report: &mut Report,
) -> CallerChecks {
    let mut checks = vec![HashMap::new(); report.funcs.len()];
    let Some(spec) = &opts.ct_spec else { return checks };
    let mut calls: HashMap<String, BTreeMap<usize, crate::ct::Need>> = report
        .funcs
        .iter()
        .filter(|f| matches!(f.status, Status::CtViolation(_)))
        .map(|f| (f.name.clone(), BTreeMap::new()))
        .collect();
    if calls.is_empty() {
        return checks;
    }
    for (caller, f) in report.funcs.iter().enumerate() {
        let Some(c) = &f.constant_time else { continue };
        // Never split paths of one caller. An address that is secret on
        // even one path keeps the original obligation for this caller.
        for (name, need) in &c.needs {
            let Some(by_caller) = calls.get_mut(name) else { continue };
            if let Some(mut d) = crate::ct::add_need(by_caller.get_mut(&caller), need) {
                d.facts = None;
                by_caller.insert(caller, d);
            }
        }
    }
    for i in 0..report.funcs.len() {
        let f = &report.funcs[i];
        let Some(c) = &f.constant_time else { continue };
        let name = &f.name;
        if !matches!(f.status, Status::CtViolation(_))
            || !c.needs.is_empty()
            || c.dirty
            || !c.fixed_stores.is_empty()
            || !c.dirty_params.is_empty()
        {
            continue;
        }
        let Some(callers) = calls.get(name) else { continue };
        if callers.len() < 2 {
            continue;
        }
        let Some(fid) = body_of(prog, env, name) else { continue };
        // No alternate body or source reading for which this proof
        // would also have to be made.
        if env.clones.contains_key(&fid)
            || env.copies.values().any(|&x| x == fid)
            || report.funcs.iter().filter(|g| g.name == *name).count() != 1
            || prog.not_sure.iter().any(|(x, _)| *x == fid)
            || prog
                .readings
                .iter()
                .any(|r| r.funcs.iter().any(|(n, ..)| **n == **name) || r.callers.iter().any(|c| *c.name == **name))
        {
            continue;
        }
        let name = name.clone();
        let mut retry = |need: &crate::ct::Need| {
            if opts.deadline.is_some_and(|d| Instant::now() >= d) {
                return None;
            }
            let spec = spec.with_callees(&HashMap::from([(name.clone(), need.clone())]));
            let with = Options {
                ct_spec: Some(std::sync::Arc::new(spec)),
                ..opts.clone()
            };
            let leaf = verify_function(prog, image, env, fid, &with).report;
            let f = &report.funcs[i];
            let claim = leaf_claim(&leaf, f, f.constant_time.as_ref().unwrap(), report);
            let f = &mut report.funcs[i];
            f.millis += leaf.millis;
            f.sat_calls += leaf.sat_calls;
            f.conflicts += leaf.conflicts;
            f.work += leaf.work;
            f.cert.add(&leaf.cert);
            claim
        };
        let public: Vec<_> = callers
            .iter()
            .filter(|(_, d)| d.marks.iter().all(|m| !m.value))
            .collect();
        let Some(&(_, first)) = public.first() else { continue };
        // First try one proof for all public arguments, as for a shared
        // wiping helper. Without secret arguments the original check
        // already covered that union.
        let mut combined = first.clone();
        for &(_, need) in &public[1..] {
            combined.union(need);
        }
        if public.len() < callers.len()
            && let Some(claim) = retry(&combined)
        {
            for (&caller, _) in public {
                checks[caller].insert(name.clone(), (claim.to_string(), None));
            }
            continue;
        }
        // Keep retries bounded even for a helper with many callers.
        // Different possible secrets in spare registers are safe to
        // combine. Group only identical pointer and memory marks.
        let mut groups: Vec<(crate::ct::Need, Vec<usize>)> = Vec::new();
        for (&caller, need) in public {
            if let Some((d, members)) = groups
                .iter_mut()
                .find(|(d, _)| d.memory == need.memory && d.places == need.places && d.marks == need.marks)
            {
                d.union(need);
                members.push(caller);
            } else if groups.len() < 8 {
                groups.push((need.clone(), vec![caller]));
            }
        }
        for (need, members) in groups {
            if need != combined
                && let Some(claim) = retry(&need)
            {
                for caller in members {
                    checks[caller].insert(name.clone(), (claim.to_string(), None));
                }
            }
        }
    }
    checks
}

/// Check every dependency of the separate proof. A call to a library
/// routine requires both its functional contract (including alignment)
/// and, if given secrets, its timing check. A violation in either the
/// helper or a callee leaves the original violation in force.
fn leaf_claim(leaf: &FuncReport, original: &FuncReport, c: &Outcome, report: &Report) -> Option<&'static str> {
    let check = leaf.constant_time.as_ref()?;
    if leaf.status != Status::Proved
        || check.claim != "proved"
        || leaf.addr != original.addr
        || !check.needs.is_empty()
        || check.dirty
        || !check.dirty_params.is_empty()
        || !check.fixed_stores.is_empty()
        || check.writes != c.writes
        || (c.public_return && !check.public_return)
        || check.fatal.iter().any(|n| !c.fatal.contains(n))
        || check.assumed_public.iter().any(|n| !c.assumed_public.contains(n))
        || leaf.given.is_some()
        || leaf.library_pending.is_some()
        || leaf.assumes.iter().any(|a| !original.assumes.contains(a))
        || (leaf.no_snan && !original.no_snan)
    {
        return None;
    }
    let routine = |n: &str| {
        let mut matches = report.funcs.iter().filter(|r| r.name == n);
        let r = matches.next()?;
        (matches.next().is_none() && r.library.is_some()).then_some(r)
    };
    let mut claim = "proved";
    for (n, _) in &leaf.modulo {
        let r = routine(n)?;
        let align = leaf.call_align.iter().find(|p| p.0 == *n).map_or(1, |p| p.1);
        if r.status != Status::Proved || r.given_align > align || r.given_no_snan && !leaf.widen_non_snan {
            claim = "inconclusive";
        }
    }
    for (n, _) in &check.rests_on {
        let r = routine(n)?;
        let timing = r.constant_time.as_ref()?;
        if !timing.rests_on.is_empty() || !c.rests_on.iter().any(|p| p.0 == *n) {
            return None;
        }
        match timing.claim {
            "violation" => return None,
            "proved" => {}
            "bounded" if claim == "proved" => claim = "bounded",
            "bounded" => {}
            _ => claim = "inconclusive",
        }
    }
    Some(claim)
}

/// How the note of a check that did not run starts, whatever kept it from running.
const CT_NOT_CHECKED: &str = "constant time not checked";

/// What the line of further violations says (`Outcome::cut_short`) of a function whose
/// violation is the one its first check established, its check with the secrets of its
/// callers and callees not having been made again (see `ct_established`); what the note of
/// that check says after `CT_NOT_STARTED` follows.
const CT_AGAIN: &str = "further violations not checked: no time left under --timeout to check the function again";

/// A function whose constant-time check did not run gave no callee anything: the functions
/// it calls were not checked for the secrets it gives them.  Nothing on their lines says
/// so: they are `PROVED`, and the findings a complete run has in them are missing without
/// a word (issue #237: a marked function cut short before any path, and with it the four
/// callees whose violations were known).  So the function's own result names them
/// (`ct::Outcome::not_reached`, and its note).  So does the result of every function whose
/// check a run with the time makes again, or further (`Outcome::open`): what the check that
/// was made gave them is not all that one gives them.
///
/// Named are the functions with code in the image that the function may call (the calls of
/// the source: what it gives them, if anything, only its check could tell), directly or
/// through functions that have no code of their own, and through those whose own results
/// say nothing of constant time: a helper two calls down read `PROVED` like one that no
/// marked function reaches, and nothing named it.  Not through a function whose result
/// names its callees itself; and not those an earlier check of the function did give
/// secrets to, whose results say so (`checked_for`).  The nearest first, then by name: the
/// note has the first `LISTED` of them and how many more there are.
///
/// Where the result is a violation, the names are on its line of further violations
/// (`cut_short`).  `not_reached` has all of them whichever line says so, the ones past
/// `LISTED` too: a reader of the JSON is not left with "3 more".  (The summary of the
/// report counts the functions that were not checked among those.)
pub(super) fn ct_callees_not_reached(prog: &Program, env: &CEnv, outs: &mut [FuncOutcome], fids: &[u32]) {
    fn base(n: &str) -> &str {
        n.split_once(" @ 0x").map_or(n, |s| s.0)
    }
    let unchecked = |c: &Outcome| c.claim == "inconclusive" && c.note.starts_with(CT_NOT_CHECKED);
    let names = |o: &FuncOutcome| (o.report.constant_time.as_ref()).is_some_and(|c| unchecked(c) || c.open);
    let naming: HashSet<String> = (outs.iter().filter(|o| names(o)))
        .map(|o| base(&o.report.name).to_string())
        .collect();
    if naming.is_empty() {
        return;
    }
    let copies: HashSet<u32> = env.copies.values().copied().collect();
    let has_code = |g: u32| env.func_addr[g as usize].is_some() || copies.contains(&g);
    let mut callees: HashMap<u32, BTreeSet<u32>> = HashMap::new();
    for i in 0..outs.len() {
        if !names(&outs[i]) {
            continue;
        }
        let me = base(&outs[i].report.name);
        // (Whose results say that they were, or were to be, checked for this function.)
        let asked: HashSet<&str> = (outs.iter())
            .filter(|o| (o.report.constant_time.as_ref()).is_some_and(|c| c.checked_for.iter().any(|n| n == me)))
            .map(|o| base(&o.report.name))
            .collect();
        let (mut seen, mut level) = (HashSet::from([fids[i]]), vec![fids[i]]);
        let mut called: Vec<String> = Vec::new();
        while !level.is_empty() {
            let (mut found, mut next) = (BTreeSet::new(), Vec::new());
            for f in level {
                let direct = callees.entry(f).or_insert_with(|| super::direct_callees(prog, f));
                for &g in direct.iter().filter(|&&g| seen.insert(g)) {
                    let name = &*prog.funcs[g as usize].name;
                    if !has_code(g) {
                        if prog.funcs[g as usize].body.is_some() {
                            next.push(g);
                        }
                        continue;
                    }
                    if !asked.contains(name) && !called.iter().any(|n| n == name) {
                        found.insert(name.to_string());
                    }
                    if !naming.contains(name) {
                        next.push(g);
                    }
                }
            }
            called.extend(found);
            level = next;
        }
        if called.is_empty() {
            continue;
        }
        const LISTED: usize = 8;
        let mut list: Vec<&str> = called.iter().take(LISTED).map(String::as_str).collect();
        let more = called.len().saturating_sub(LISTED);
        let more = (more > 0).then(|| format!("{more} more"));
        list.extend(more.as_deref());
        let r = &mut outs[i].report;
        let c = r.constant_time.as_mut().expect("checked above");
        let either = if unchecked(c) || matches!(r.status, Status::CtViolation(_)) {
            " either"
        } else {
            ""
        };
        let said = format!(
            "; not checked{either}, for the secrets it may give them: {}",
            list.join(", ")
        );
        match &mut r.status {
            Status::CtViolation(_) => {
                if let Some(why) = &mut c.cut_short {
                    why.push_str(&said);
                    c.not_reached = called;
                }
                continue;
            }
            Status::Inconclusive(why) if why.starts_with(CT_NOT_CHECKED) || why.starts_with(&c.note) => {
                why.push_str(&said)
            }
            _ => {}
        }
        c.not_reached = called;
        c.note.push_str(&said);
    }
}

/// A constant-time claim that rests on callees given secrets: a callee that is not constant
/// time makes the caller a violation; one that is only bounded or not established makes the
/// caller's claim (and its verdict, where it was PROVED) as weak; a callee that is marked but
/// not verified here (code outside the image) is named on the claim.  Repeated until nothing
/// changes, so that a chain of callees passes its verdict to the first caller.
pub(super) fn ct_callees(prog: &Program, image: &Image, env: &CEnv, opts: &Options, report: &mut Report) {
    // Finish coverage reporting after independent library proofs have
    // had a chance to establish timing. A path-only claim covers nothing
    // if no path completed, regardless of which limit stopped the check.
    for f in &mut report.funcs {
        if f.paths == 0
            && let Some(c) = &mut f.constant_time
            && c.claim == "bounded"
            && c.note.starts_with(CT_PATHS)
        {
            c.claim = "inconclusive";
            let note = "constant time not checked (no completed path)";
            if let Status::Bounded(reason) = &mut f.status
                && *reason == c.note
            {
                *reason = note.into();
            }
            c.note = note.into();
        }
    }
    let public = public_argument_checks(prog, image, env, opts, report);
    // (Several copies of a function, `f @ 0x...`: the weakest verdict counts.)
    fn base(n: &str) -> &str {
        n.split_once(" @ 0x").map_or(n, |s| s.0)
    }
    fn rank(claim: &str) -> u8 {
        match claim {
            "proved" => 0,
            "not verified" => 1,
            "bounded" => 2,
            "violation" => 4,
            _ => 3,
        }
    }
    // A claim that rests on a callee's holds for the runs the callee's claim is about: the
    // functions a callee's runs may end in are the caller's too.
    // (So do the declarations of public memory a callee's claim rests on.)
    loop {
        let mut fatal: HashMap<String, (BTreeSet<String>, BTreeSet<String>)> = HashMap::new();
        for f in &report.funcs {
            if let Some(o) = &f.constant_time {
                let e = fatal.entry(base(&f.name).to_string()).or_default();
                e.0.extend(o.fatal.iter().cloned());
                e.1.extend(o.assumed_public.iter().cloned());
            }
        }
        let mut grew = false;
        for f in &mut report.funcs {
            let Some(o) = &mut f.constant_time else { continue };
            let mut all: BTreeSet<String> = o.fatal.iter().cloned().collect();
            let mut public: BTreeSet<String> = o.assumed_public.iter().cloned().collect();
            for (name, _) in &o.rests_on {
                if let Some((f, p)) = fatal.get(name.as_str()) {
                    all.extend(f.iter().cloned());
                    public.extend(p.iter().cloned());
                }
            }
            if all.len() > o.fatal.len() || public.len() > o.assumed_public.len() {
                o.fatal = all.into_iter().collect();
                o.assumed_public = public.into_iter().collect();
                set_fatal_note(o);
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    loop {
        let mut verdict: HashMap<String, (String, Option<String>)> = HashMap::new();
        for f in &report.funcs {
            let claim = match &f.constant_time {
                // (Marked, and only proved as its callers call it: see `ct_fitted`.)
                Some(o) if o.claim == "inconclusive" && o.note.starts_with(CT_FITTED) => CT_FITTED_STATE.to_string(),
                Some(o) => o.claim.to_string(),
                // (Verified without the constant-time check: a routine in assembly.)
                None if matches!(f.status, Status::Proved | Status::Bounded(_)) => "not checked".into(),
                None => f.status.label().to_lowercase(),
            };
            let violation = matches!(f.status, Status::CtViolation(_)).then(|| f.status.detail().to_string());
            let e = verdict
                .entry(base(&f.name).to_string())
                .or_insert_with(|| ("proved".into(), None));
            if rank(&claim) > rank(&e.0) {
                e.0 = claim;
            }
            if e.1.is_none() {
                e.1 = violation;
            }
        }
        let mut changed = false;
        for (f, checks) in report.funcs.iter_mut().zip(&public) {
            let Some(o) = &mut f.constant_time else { continue };
            if matches!(f.status, Status::Mismatch(_)) {
                continue;
            }
            let result = |name: &str| checks.get(name).or_else(|| verdict.get(name));
            // (Every callee given secrets that is not constant time is reported, the first
            // one the verdict's where the function's own code has no violation.)
            let bad_callees: Vec<(String, String)> = (o.rests_on.iter())
                .filter_map(|(name, _)| match result(name) {
                    Some((_, Some(why))) => Some((name.clone(), why.clone())),
                    _ => None,
                })
                .collect();
            if bad_callees != o.callee_violations {
                o.callee_violations = bad_callees;
                changed = true;
            }
            if matches!(f.status, Status::CtViolation(_)) {
                continue;
            }
            let mut bad = None;
            let mut weakest = 0u8;
            let mut open = Vec::new();
            for (name, state) in &mut o.rests_on {
                match result(name) {
                    // (Whether the callee is given secrets at all was not settled.)
                    Some((_, Some(_))) if o.confirmed.as_ref().is_some_and(|c| !c.contains(name)) => {
                        *state = "violation, not confirmed for this caller".into();
                    }
                    Some((_, Some(why))) => {
                        let what = if o.needs.iter().any(|n| n.0 == *name) {
                            "which is not constant time for the secrets its callers give it"
                        } else {
                            "which is not constant time"
                        };
                        bad.get_or_insert_with(|| format!("gives secrets to {name}, {what}: {why}"));
                        *state = "violation".into();
                    }
                    Some((claim, None)) => *state = claim.clone(),
                    None => *state = "not verified".into(),
                }
                // (A callee whose code was not checked, absent from the image or not
                // verified, establishes nothing: the claim is not established either.)
                let r = if *state == "not verified" { 3 } else { rank(state) };
                if r > 0 {
                    open.push(format!("{name}: {state}"));
                }
                weakest = weakest.max(r);
            }
            if let Some(why) = bad {
                // (Its own check was not made again for want of time, or a run with the
                // time makes it again, and the violation is one that stands all the same,
                // see `ct_established` and `ct_left_open`: what else it has was not checked,
                // and its line of further violations says so, with the callees that were
                // not checked for it.)
                let not_started = o.note.strip_prefix(CT_NOT_STARTED);
                let again = not_started.or_else(|| o.note.strip_prefix(CT_UNCONFIRMED).filter(|_| o.open));
                if o.claim == "inconclusive"
                    && let Some(why) = again
                {
                    o.cut_short = Some(format!("{CT_AGAIN}{why}"));
                }
                f.status = Status::CtViolation(why);
                o.claim = "violation";
                o.note = "not constant time".into();
                changed = true;
            } else if weakest == 2 && o.claim == "proved" {
                o.claim = "bounded";
                o.note = "constant time limited by callee coverage".into();
                set_fatal_note(o);
                if f.status == Status::Proved {
                    f.status = Status::Bounded("equivalence proved, timing depends on bounded callees".into());
                }
                changed = true;
            } else if weakest == 3 && matches!(o.claim, "proved" | "bounded") {
                o.claim = "inconclusive";
                o.note = "constant time not established".into();
                if matches!(f.status, Status::Proved | Status::Bounded(_)) {
                    f.status = Status::Inconclusive(format!(
                        "constant time not established: it rests on {}",
                        open.join(", ")
                    ));
                }
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for (f, checks) in report.funcs.iter_mut().zip(&public) {
        let Some(c) = &mut f.constant_time else { continue };
        for (name, _) in &c.needs {
            if checks.contains_key(name) {
                c.note.push_str(&format!(
                    ", {name} checked separately for public argument values and this caller's memory"
                ));
            }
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
            ct.violations.clear();
            ct.callee_violations.clear();
            ct.cut_short = None;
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

/// A result whose verdict was made weaker after its constant-time claim was settled (a build
/// fact or a reading of the source under which it is not proved, see `both_ways` and
/// `readings`): a claim that said constant time says it is not established, as the verdict
/// does.  Left as it was, callers that give it secrets rested on a claim made under one
/// reading only (`ct_callees` reads the claim, not the verdict).
pub(super) fn ct_unsettled(r: &mut FuncReport) {
    if let Some(c) = &mut r.constant_time
        && matches!(c.claim, "proved" | "bounded")
        && !matches!(r.status, Status::Proved | Status::Bounded(_))
    {
        c.claim = "inconclusive";
        c.note = "constant time not established under every reading of the build or source".into();
    }
}

/// The functions a call giving them secrets checks as constant time (see
/// [`crate::ct::Checker::call_body_public`]): those of the source whose code is in the image and is
/// verified against it, by name with their number of parameters.  Not: a routine written in
/// assembly, one the linker may replace (weak) or that is not part of this image, and a name
/// that several functions share (which one a call reaches is not told by the name): several
/// definitions, or a definition and a function that is only declared (the external function
/// of a name that a static one of another unit has too).
///
/// A definition with no code of its own in the image does not share the name: a `static`
/// function of a header that several units include, kept out of line in one unit and inlined
/// in the others, is the definition of that one unit (#78).  No call of the binary reaches the
/// other definitions: a call reaches code at an address, and they have none.  What a call is
/// checked against is the code at its target (the constant-time hooks watch the machine), so
/// the name must tell that code: every function symbol of the image with that name is the
/// remaining definition's code or one of its copies (otherwise the name stays shared).
pub(super) fn ct_bodies(prog: &Program, image: &Image, env: &CEnv) -> HashMap<String, usize> {
    // Index the definitions that have code first. On a firmware build
    // most definitions can be unused copies from a shared header. Looking
    // for a namesake by rescanning the program for each one is quadratic.
    let copied: HashSet<_> = env.copies.values().copied().collect();
    let has_code = |i: usize| env.func_addr[i].is_some() || copied.contains(&(i as u32));
    let mut bodies = HashMap::new();
    for (i, f) in prog.funcs.iter().enumerate() {
        if f.body.is_none() || !has_code(i) {
            continue;
        }
        let ok = env.func_addr[i].is_some()
            && !f.opaque
            && f.asm.is_none()
            && !env.replaceable.get(i).copied().unwrap_or(false);
        // An ineligible definition with code also disqualifies its name.
        bodies
            .entry(&*f.name)
            .and_modify(|v| *v = None)
            .or_insert(ok.then_some(i));
    }
    let mut codeless = HashSet::new();
    for (i, f) in prog.funcs.iter().enumerate() {
        if f.body.is_none() {
            // A separate declaration can denote an external function
            // sharing the name of a static definition in another unit.
            if !f.builtin {
                bodies.remove(&*f.name);
            }
        } else if !has_code(i) && matches!(bodies.get(&*f.name), Some(Some(_))) {
            codeless.insert(&*f.name);
        }
    }
    if !codeless.is_empty() {
        for s in &image.symbols {
            if s.kind == SymKind::Func
                && codeless.contains(s.name.as_str())
                && let Some(&Some(i)) = bodies.get(s.name.as_str())
                && env.func_addr[i] != Some(s.addr)
                && env.copies.get(&s.addr) != Some(&(i as u32))
            {
                bodies.remove(s.name.as_str());
            }
        }
    }
    bodies
        .into_iter()
        .filter_map(|(name, id)| Some((name.to_owned(), prog.funcs[id?].ty.params.len())))
        .collect()
}

/// The code of the image that does not return to its caller, for
/// `ct::Spec::set_noreturn`: by address (Thumb bit clear), with the name a claim names.
///
/// A branch on a secret is accepted where one arm only leads to a call of such code
/// (`ct::Checker::fatal_condition`), so which code it is has to be a fact of the function
/// whose code it is, not of a name.  This was `image.func(name)` for every name declared
/// `noreturn` anywhere: with a static function `die` that does not return in one unit
/// (inline in its callers) and a static function `die` that returns in another, the code of
/// the second was taken not to return, and a function that branched on a secret into a
/// call of it was reported constant time.
///
/// * Code of a function the source defines (`CEnv::addr_to_func`, and its copies): what
///   that function is declared (`Program::is_noreturn`).  A function that returns is
///   not made one that does not by another function of its name, nor by the name of the
///   stack protector's handler.  Where the code may be that of several functions
///   (`uncertain`: static functions of one name whose bodies the same code fits, of which
///   `verify::resolve_ambiguous` took any pairing), every one of them has to be declared
///   so: which of them a caller's source calls there is then not told by the address.
/// * Code the source defines no function for, under the name of a function of external
///   linkage the source only declares: what that function is declared.  A function of
///   external linkage is one function in every unit (C11 6.2.2p2), and the code under its
///   name that is no function's of the source is all there is to be it; a static function
///   that is only declared has no code to call.
/// * The stack protector's handler (`ct::STACK_CHK_FAIL`), defined in the image by no
///   function of the source or, in a relocatable object, external: unless the source
///   defines a function of that name that returns (a branch into a call the source makes
///   itself is then not one into a failure).
pub(super) fn ct_noreturn(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    uncertain: &HashMap<u32, Vec<u32>>,
) -> HashMap<u32, String> {
    use crate::ct::STACK_CHK_FAIL;
    let mut out: HashMap<u32, String> = HashMap::new();
    let defined = |a: u32| env.addr_to_func.get(&a).or_else(|| env.copies.get(&a)).copied();
    let returns = (prog.funcs.iter().enumerate())
        .any(|(i, f)| *f.name == *STACK_CHK_FAIL && f.body.is_some() && !prog.is_noreturn(i as u32));
    // A function that can return rules out all addresses it could
    // denote, including a copy with the Thumb bit set.
    let may_return: HashSet<u32> = uncertain
        .iter()
        .filter(|(g, _)| !prog.is_noreturn(**g))
        .flat_map(|(_, addresses)| addresses.iter().map(|a| a & !1))
        .collect();
    // For symbols without a definition, index external declarations
    // once instead of searching every unit for every symbol.
    let declared: HashSet<&str> = prog
        .funcs
        .iter()
        .enumerate()
        .filter(|(i, f)| f.body.is_none() && !f.is_static && prog.is_noreturn(*i as u32))
        .map(|(_, f)| &*f.name)
        .collect();
    for s in image.symbols.iter().filter(|s| s.kind == SymKind::Func) {
        let noreturn = match defined(s.addr).or_else(|| defined(s.addr & !1)) {
            Some(fid) => prog.is_noreturn(fid) && !may_return.contains(&(s.addr & !1)),
            None => (s.name == STACK_CHK_FAIL && !returns) || declared.contains(s.name.as_str()),
        };
        if noreturn {
            out.entry(s.addr & !1).or_insert_with(|| s.name.clone());
        }
    }
    if !returns {
        for (&a, _) in image.externals.iter().filter(|e| e.1 == STACK_CHK_FAIL) {
            out.insert(a & !1, STACK_CHK_FAIL.to_string());
        }
    }
    out
}

/// Whether the binary's call to `called` reaches the code of function `fid`: its address or
/// that of one of its copies, through a linker veneer if there is one.
fn reaches(job: &Job, called: Option<u32>, fid: u32) -> bool {
    let Some(at) = super::call_target(job, called) else {
        return false;
    };
    job.env.func_addr[fid as usize].is_some_and(|a| a & !1 == at)
        || job.env.copies.iter().any(|(&a, &g)| g == fid && a & !1 == at)
}

/// The definition named `name` that a call of the binary reaches: the one with code in the
/// image, where definitions in several units share the name (see [`ct_bodies`]).
fn body_of(prog: &Program, env: &CEnv, name: &str) -> Option<u32> {
    let has_code = |i: usize| env.func_addr[i].is_some() || env.copies.values().any(|&c| c as usize == i);
    let mut defs = (prog.funcs.iter().enumerate()).filter(|(_, f)| *f.name == *name && f.body.is_some());
    let first = defs.clone().next()?.0;
    Some(defs.find(|&(i, _)| has_code(i)).map_or(first, |d| d.0) as u32)
}

/// Whether function `n`, given secrets, is checked assuming what the calls that give them
/// show of its arguments (see `ct::Need::facts`): it is not marked (a marked function is
/// checked for any caller), its uses in the source are direct calls, no assembly or
/// skipped body names it, and its name is unique (needs and checks are by name).
///
/// Soundness.  The facts are those every call that gave the function secrets showed (see
/// `ct::Need::union`): one that showed nothing leaves none.  Its results (what it writes,
/// where it stores secrets, whether its value is public) are used at such calls only: a
/// call that gives it nothing secret takes none of them (see
/// `ct::Checker::call_body_places`), and gives two runs the same inputs, whose time in it is
/// then the same whatever its check assumed.  A call from a function that is not checked
/// here is one that gives it nothing secret in any run of a marked function (a function
/// given secrets in such a run is checked, its calls recorded), or one no such run makes:
/// either way it bears on no claim. This includes callers the front end could not read:
/// their bodies cannot supply a checked call that relies on this result. Therefore an
/// unrelated unread body need not erase the facts of all external helpers (#74). Calls
/// of the binary that are not the source's give it no facts (`ct::Checker::call_regs`).
fn facts_apply(prog: &Program, env: &CEnv, spec: &crate::ct::Spec, n: &str) -> bool {
    if spec.is_ct(n) {
        return false;
    }
    let defs = (prog.funcs.iter())
        .filter(|f| *f.name == *n && f.body.is_some())
        .count();
    if defs != 1 {
        return false;
    }
    let c = &env.callers;
    (prog.funcs.iter().enumerate())
        .filter(|(_, f)| *f.name == *n)
        .all(|(i, _)| c.direct_in_read.get(i).copied().unwrap_or(false))
}

/// What the checks of one round of `ct_pass` are given of the rounds before it: all that
/// their obligations (`spec`) add to the marks of the program.  A check is one function
/// verified under those obligations, so the same function with the same `Inputs` is the
/// same check (see `Made`).
#[derive(Clone, Default, PartialEq)]
struct Inputs {
    /// What each function given secrets is checked for, with the facts it is checked assuming.
    callees: HashMap<String, crate::ct::Need>,
    dirty: HashSet<String>,
    params: HashMap<String, BTreeSet<usize>>,
    masks: HashMap<String, BTreeMap<usize, Option<crate::ct::StoreMask>>>,
    secret_ret: HashSet<String>,
    slots: HashMap<String, u32>,
    written: HashMap<String, crate::ct::Writes>,
    nonnull: HashMap<String, BTreeSet<usize>>,
    fixed: HashMap<String, BTreeSet<u32>>,
    /// The functions that are not checked on their own: the checks follow their code from
    /// the functions that call them (see `ct_fitted`).
    followed: BTreeSet<String>,
}

impl Inputs {
    /// The obligations of the round: those of the program, `marks`, with these.
    fn spec(&self, marks: &crate::ct::Spec) -> crate::ct::Spec {
        let mut next = marks
            .with_callees(&self.callees)
            .with_dirty(&self.dirty)
            .with_dirty_params(&self.params)
            .with_store_masks(&self.masks)
            .with_secret_ret(&self.secret_ret);
        next.set_round(&self.slots, &self.written, &self.nonnull, &self.fixed);
        next.set_followed(&self.followed);
        next
    }
}

/// How the note of a claim starts that is not established because the compiler fitted a
/// function to its callers (see `ct_fitted`).
pub(super) const CT_FITTED: &str = "constant time not checked under a changed calling interface";

/// The note of a function marked constant time whose code the compiler fitted to its
/// callers (see `ct_fitted`): its marks name parameters of the source, and where the
/// binary's function takes them is not known.  `callers`: those it is proved equal to its
/// source as called from, where that is known (`private_conventions`).
pub(super) fn ct_fitted_note(callers: &[String]) -> String {
    let unknown = "where the binary's function takes what is marked secret is not known";
    match callers {
        [] => format!("{CT_FITTED}: {unknown}"),
        _ => format!(
            "{CT_FITTED}: equal to the source as called from {}, but {unknown}",
            callers.join(", ")
        ),
    }
}

/// What the claim of a function is called, by the results that rest on it, where it is
/// not checked because the compiler fitted the function to its callers.
const CT_FITTED_STATE: &str = "not checked under a changed calling interface";

/// What a result that gave secrets to `name`, a function followed from its callers (see
/// `ct_fitted`), says where a check made with it followed still gave it secrets by a call.
fn ct_rests_on_fitted(name: &str) -> String {
    format!("constant time not established: it rests on {name}: {CT_FITTED_STATE}")
}

/// What the result of a check says that followed the functions `through` (see `ct_fitted`)
/// and did not find the binary equal to the source with them, where the function's own
/// verdict is not a difference.
fn ct_followed_differs(through: &[String]) -> String {
    format!(
        "{CT_FITTED}: the code of {}, followed from this function, is not shown to be the source's",
        through.join(", ")
    )
}

/// The functions whose code the verification of `fid` follows on both sides for the checks
/// of constant time (see `ct::Spec::follows`): those the obligations of the round name
/// that the function may reach by its own calls, and by the calls of what it follows on
/// the way (a function with no code of its own to compare a call with, or one of these).
///
/// Following a function is never less than comparing its call as a call: the binary's
/// instructions of the function are then executed where the caller enters them, with the
/// registers and the memory the caller's own code leaves, and the checker sees each of
/// them with the secrets that reach it (as it does for a function the compiler put
/// inline, and for a clone no interface fits: see `bind_clones`).
pub(super) fn ct_followed(prog: &Program, env: &CEnv, opts: &Options, fid: u32) -> Vec<u32> {
    let Some(spec) = &opts.ct_spec else { return Vec::new() };
    let mut out = Vec::new();
    let mut seen = BTreeSet::from([fid]);
    let mut work = vec![fid];
    while let Some(f) = work.pop() {
        for g in super::direct_callees(prog, f) {
            let gu = g as usize;
            if prog.funcs[gu].body.is_none() || seen.len() >= 200 || !seen.insert(g) {
                continue;
            }
            // (Compared as a call unless the round says to follow it: what it calls is
            // not reached from here.)
            let compared = opts.modular && env.callable.get(gu).copied().unwrap_or(false);
            let follows = spec.follows(&prog.funcs[gu].name);
            if compared && !follows {
                continue;
            }
            if follows {
                out.push(g);
            }
            work.push(g);
        }
    }
    out
}

/// Whether `fid`, which differs from its source when it is verified alone for a check of
/// constant time, may be a function the compiler fitted to its callers: one that only the
/// calls of its translation unit enter (`private_conventions` has the same condition).
///
/// Such a function is not checked on its own.  GCC and clang give a function of internal
/// linkage that is not inlined the interface its callers need: a parameter is left out or
/// passed elsewhere, a value no caller passes is taken as never passed (a loop's entry
/// test goes).  Under the source's signature it then differs, and is the source's
/// function only as its callers call it, which is how it is proved.  The secrets a caller
/// gives it are in no register the source's signature tells: so the check of each
/// function that calls it follows its code (`ct::Spec::follows`), and it is there that
/// its instructions are checked, for the secrets that caller gives it, where the binary
/// has them.
fn ct_fitted(image: &Image, env: &CEnv, fid: u32) -> bool {
    let local = (env.func_addr[fid as usize])
        .and_then(|a| image.func_at(a))
        .is_some_and(|s| !s.global);
    local && env.callers.private.get(fid as usize).copied().unwrap_or(false)
}

/// How many functions a note names at most, before it says how many more there are.
const NAMED: usize = 8;

/// `names`, the first `NAMED` of them, then how many more there are.
fn named(names: &[String]) -> String {
    let mut list: Vec<String> = names.iter().take(NAMED).cloned().collect();
    if names.len() > NAMED {
        list.push(format!("{} more", names.len() - NAMED));
    }
    list.join(", ")
}

/// The functions with code of their own whose code holds that of `fid`, which has none: the
/// functions the source has calling it, directly (`true`) or through functions that have
/// no code either.  By name.
fn ct_holders(prog: &Program, env: &CEnv, fid: u32) -> Vec<(u32, bool)> {
    let copies: HashSet<u32> = env.copies.values().copied().collect();
    let has_code = |g: u32| env.func_addr[g as usize].is_some() || copies.contains(&g);
    let callers = |g: u32| env.callers.callers.get(g as usize).cloned().unwrap_or_default();
    let mut found: BTreeMap<u32, bool> = BTreeMap::new();
    let (mut seen, mut work) = (HashSet::from([fid]), vec![(fid, true)]);
    while let Some((g, direct)) = work.pop() {
        for c in callers(g) {
            if has_code(c) {
                *found.entry(c).or_insert(false) |= direct;
            } else if seen.insert(c) {
                work.push((c, false));
            }
        }
    }
    let mut found: Vec<(u32, bool)> = found.into_iter().collect();
    found.sort_by(|a, b| prog.funcs[a.0 as usize].name.cmp(&prog.funcs[b.0 as usize].name));
    found
}

/// Whether the check of `caller` for its own marks is a check of the code of `fid` for the
/// marks of `fid`, where `caller` has that code (the function has none of its own, and
/// `caller` calls it): `caller` is marked constant time, and every call of the function it
/// makes passes, for each parameter the function marks, a parameter of its own that it
/// marks the same way and does nothing else with than read it.  The value the function's
/// mark names is then, at each call, a value the caller's check holds secret as a whole,
/// and its instructions are checked for it there.
///
/// Decided from the source's calls alone, so it says where the marks are applied, and
/// nothing of what those checks find: that is on the results of the callers.
fn ct_marks_applied(prog: &Program, spec: &crate::ct::Spec, caller: u32, fid: u32) -> bool {
    use crate::c::ast::{EK, Expr};
    let (c, f) = (&prog.funcs[caller as usize], &prog.funcs[fid as usize]);
    let (Some(own), Some(theirs), Some(body)) = (spec.marked(&c.name), spec.marked(&f.name), &c.body) else {
        return false;
    };
    // (A parameter the caller writes, or takes the address of, may hold another value at
    // the call than the one its mark is about.)
    fn other_use(e: &Expr, local: u32, read: bool) -> bool {
        match &e.kind {
            EK::Local(l) => *l == local && !read,
            EK::Load(x) => other_use(x, local, true),
            _ => e.children().into_iter().any(|x| other_use(x, local, false)),
        }
    }
    fn calls<'e>(e: &'e Expr, fid: u32, out: &mut Vec<&'e [Expr]>) {
        if let EK::Call(callee, args) = &e.kind
            && let EK::Addr(g) = &callee.kind
            && matches!(g.kind, EK::Func(id) if id == fid)
        {
            out.push(args);
        }
        e.children().into_iter().for_each(|x| calls(x, fid, out));
    }
    fn parameter(e: &Expr) -> Option<u32> {
        match &e.kind {
            EK::Cast(x) => parameter(x),
            EK::Load(x) => match x.kind {
                EK::Local(l) => Some(l),
                _ => None,
            },
            _ => None,
        }
    }
    let mut found = Vec::new();
    body.exprs().for_each(|e| calls(e, fid, &mut found));
    !found.is_empty()
        && found.iter().all(|args| {
            (theirs.marks.iter().enumerate()).all(|(i, m)| {
                if !m.value && !m.pointee {
                    return true;
                }
                let Some(p) = args.get(i).and_then(parameter) else {
                    return false;
                };
                (p as usize) < c.nparams
                    && own.marks.get(p as usize).is_some_and(|o| (o.value || !m.value) && (o.pointee || !m.pointee))
                    // (A pointer's memory is what the mark is about: the value passed has
                    // to be the caller's pointer.  A value's mark is about the value.)
                    && !body.exprs().any(|e| other_use(e, p, false))
            })
        })
}

/// The result of a function marked constant time that no verification of the run gave
/// one: `note` says what was not checked, and why.
fn ct_no_result(image: &Image, name: &str, at: Option<(u32, u32)>, note: String) -> FuncReport {
    let (addr, size) = at.unwrap_or((0, 0));
    let mut r = super::assembly_report(image, name, addr, Status::Inconclusive(note.clone()), &[]).report;
    (r.size, r.assembly) = (size, false);
    r.constant_time = Some(ct_unchecked(&note));
    r
}

/// The functions marked constant time (in the source, by `--constant-time` or in a symbol
/// table) that have no code of their own in the image, each as a result that says so.
///
/// A marked function was checked where it had a result: verified as a function, under its
/// marks.  One with no code of its own had none, and the report said nothing of it: its
/// only code a clone that is the function under no interface (`bind_clones`: a constant
/// every caller passes is built in), a function put inline in every caller, one the link
/// left out, one the image only calls, one that is declared and never defined.  The person
/// who marked it read a report with no violation in it.  So each is a result: `INCONCLUSIVE`,
/// constant time not checked, with what the image has of it.
///
/// Where its code is inside the functions that call it, those are named, with whether their
/// checks are checks of that code for the function's own marks (`ct_marks_applied`).  A
/// function is checked for its own marks, so the code of this one is checked there for the
/// secrets of the caller, which are its own only where the caller marks them the same way.
///
/// `have`: the results the run has so far, and `no_interface` the clones that fit no
/// interface of their function, by function.  Under `--only`, for the functions it names
/// (the others are counted, see `ct_unclaimed`).  Not a name the image has as a routine
/// of the library, whose result, if it has one, comes with the contracts.
pub(super) fn ct_without_code(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    opts: &Options,
    have: &[&FuncReport],
    no_interface: &[(u32, String)],
) -> Vec<FuncReport> {
    let Some(spec) = &opts.ct_spec else { return Vec::new() };
    let selected = |name: &str| opts.only.is_empty() || opts.only.iter().any(|n| n == name);
    let copies: HashSet<u32> = env.copies.values().copied().collect();
    let has_code = |g: usize| env.func_addr[g].is_some() || copies.contains(&(g as u32));
    let has_result = |name: &str| have.iter().any(|r| base_of(&r.name) == name);
    let mut out = Vec::new();
    // (A definition once: one in a header is a function of every unit that includes it.)
    let mut seen: HashSet<(&str, u16, u32)> = HashSet::new();
    for (fid, f) in prog.funcs.iter().enumerate() {
        let name = &*f.name;
        if f.builtin || !spec.is_ct(name) || !selected(name) {
            continue;
        }
        let defined = |g: &crate::c::ast::Func| g.body.is_some() && *g.name == *name && !g.builtin;
        if f.body.is_none() {
            // Declared only: nothing of the sources to compare code with.
            // (Where the sources define a function of the name too, that one is another
            // function: a static one of a unit, this one the external function.  Its
            // results are not results of this one, which has to have its own where the
            // image shows it is part of the program: code under the name that is no
            // function's of the sources, or a call the image leaves to the link.)
            let bound = |a: u32| env.addr_to_func.contains_key(&(a & !1)) || env.copies.contains_key(&(a & !1));
            let alone = (image.symbols.iter())
                .find(|s| s.kind == SymKind::Func && s.name == name && !bound(s.addr))
                .map(|s| (s.addr, s.size));
            let skip = if prog.funcs.iter().any(defined) {
                f.is_static
                    || super::library_code(image, env, name)
                    || (alone.is_none()
                        && !image.externals.values().any(|n| n == name)
                        && !image.meta.undefined.iter().any(|u| **u == *name))
            } else {
                has_result(name) || super::library_code(image, env, name)
            };
            if skip {
                continue;
            }
            if !seen.insert((name, u16::MAX, 0)) {
                continue;
            }
            let at = if prog.funcs.iter().any(defined) {
                alone
            } else {
                image.func(name).map(|s| (s.addr, s.size))
            };
            let note = match at {
                Some(_) => format!(
                    "{CT_NOT_CHECKED}: the sources that were read do not define the function (its code in the image \
                     is compared with nothing)"
                ),
                None => format!(
                    "{CT_NOT_CHECKED}: the function is declared in the sources that were read, which do not define \
                     it, and the image has no code of it"
                ),
            };
            out.push(ct_no_result(image, name, at, note));
            continue;
        }
        // (Every function of this definition: it has code if one of them has.)
        let same = |g: &crate::c::ast::Func| defined(g) && g.loc.file == f.loc.file && g.loc.line == f.loc.line;
        if !seen.insert((name, f.loc.file, f.loc.line)) {
            continue;
        }
        let fids: Vec<usize> = (0..prog.funcs.len()).filter(|&g| same(&prog.funcs[g])).collect();
        if fids.iter().any(|&g| has_code(g)) {
            continue;
        }
        debug_assert!(fids.contains(&fid));
        let mut holders: BTreeMap<u32, bool> = BTreeMap::new();
        for &g in &fids {
            for (c, direct) in ct_holders(prog, env, g as u32) {
                // (Its marks are applied where every function of the definition that the
                // caller calls has them applied.)
                let applied = direct && ct_marks_applied(prog, spec, c, g as u32);
                holders.entry(c).and_modify(|a| *a &= applied).or_insert(applied);
            }
        }
        let mut by_name: Vec<(String, bool)> = (holders.iter())
            .map(|(&c, &applied)| (prog.funcs[c as usize].name.to_string(), applied))
            .collect();
        by_name.sort();
        by_name.dedup_by(|b, a| {
            let same = a.0 == b.0;
            a.1 &= !same || b.1;
            same
        });
        let callers: Vec<String> = by_name.iter().map(|h| h.0.clone()).collect();
        let clone = (no_interface.iter()).find(|c| fids.contains(&(c.0 as usize)));
        // (Code the image has under a name that proposes the function, and that was not
        // taken for it: a name decides nothing, and the result says what was done.)
        let mut proposed: Vec<&str> = (image.symbols.iter())
            .filter(|s| s.kind == crate::image::SymKind::Func && s.size > 0)
            .filter(|s| s.name.len() > name.len() + 1 && super::base_name(&s.name) == name)
            .map(|s| s.name.as_str())
            .collect();
        proposed.sort_unstable();
        proposed.dedup();
        let elsewhere = !f.is_static && image.meta.undefined.iter().any(|u| **u == *name);
        let from = if callers.is_empty() {
            String::new()
        } else {
            format!(", and is followed from its callers: {}", named(&callers))
        };
        let mut note = if let Some((_, clone)) = clone {
            format!(
                "{CT_NOT_CHECKED}: the function has no code of its own in the image (its code is {clone}, which \
                 is the function under no calling interface that was tried{from})"
            )
        } else if !proposed.is_empty() {
            format!(
                "{CT_NOT_CHECKED}: the function has no code of its own in the image (the code named {} was not \
                 taken for it{from})",
                proposed.join(", ")
            )
        } else if elsewhere {
            format!(
                "{CT_NOT_CHECKED}: the code of the function is not in this image, which calls it as an external function"
            )
        } else if callers.is_empty() {
            format!("{CT_NOT_CHECKED}: the function has no code in the image (no function with code calls it)")
        } else {
            format!(
                "{CT_NOT_CHECKED}: the function has no code of its own in the image (inlined into its callers: {})",
                named(&callers)
            )
        };
        if !elsewhere && !callers.is_empty() {
            let pick = |applied: bool| -> Vec<String> {
                (by_name.iter().filter(|h| h.1 == applied))
                    .map(|h| h.0.clone())
                    .collect()
            };
            let (with, without) = (pick(true), pick(false));
            let how = "marked constant time, each call passing for what it marks secret a parameter of the caller \
                       marked so";
            note.push_str(&match (with.is_empty(), without.is_empty()) {
                (false, true) => format!(
                    "; the checks of {} are checks of its code for its marks ({how})",
                    named(&with)
                ),
                (false, false) => format!(
                    "; the checks of {} are checks of its code for its marks ({how}), and nothing checks its code \
                     for them in {}",
                    named(&with),
                    named(&without)
                ),
                _ => "; nothing checks its code for its own marks there (a function is checked for its own marks: \
                      marking its callers constant time, with the same secrets, checks its code for them)"
                    .to_string(),
            });
        }
        if prog.funcs.iter().filter(|g| defined(g)).count() > fids.len() {
            let file = prog.files.get(f.loc.file as usize).map_or("", |s| s.as_str());
            let file = file.rsplit('/').next().unwrap_or(file);
            note.push_str(&format!(" (the one defined at {file}:{})", f.loc.line));
        }
        out.push(ct_no_result(image, name, None, note));
    }
    out
}

/// What the claim of a function marked constant time says where the function has a result
/// that no check of constant time gave (see `ct_unclaimed`).
fn ct_unclaimed_note(r: &FuncReport) -> String {
    if matches!(r.status, Status::Mismatch(_)) {
        format!("{CT_NOT_CHECKED}: the binary differs from the source")
    } else if r.assembly {
        format!(
            "{CT_NOT_CHECKED}: the function is written in assembly (its instructions are compared with that \
             text, and their timing is not checked)"
        )
    } else if r.library.is_some() {
        format!("{CT_NOT_CHECKED}: the library contract does not establish constant time")
    } else {
        format!("{CT_NOT_CHECKED}: the verification that gave this result made no check of constant time")
    }
}

/// Every function marked constant time ends with a result that has a claim, or is counted:
/// the last thing done to a report.
///
/// * A result of a marked function that no check of constant time gave (a routine written
///   in assembly, which is compared with its text; a routine of the library proved against
///   its contract) said nothing of its timing, and read `PROVED`.  It has the claim that
///   says so, and is not proved: the mark asks for what was not established.
/// * `absent`, the functions with no code of their own (`ct_without_code`), are results.
/// * A marked function that still has no result (the image has it as a routine of the
///   library that nothing was verified of) gets one.
/// * Under `--only`, the marked functions it leaves out that no check reached are not
///   results (the run is of the functions asked for): they are counted, by name
///   (`Report::constant_time_not_selected`), so that the summary says how many marks the
///   run did not look at.
pub(super) fn ct_unclaimed(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    opts: &Options,
    report: &mut Report,
    absent: Vec<FuncReport>,
) {
    let Some(spec) = &opts.ct_spec else { return };
    for r in &mut report.funcs {
        if r.constant_time.is_some() || !spec.is_ct(base_of(&r.name)) {
            continue;
        }
        let note = ct_unclaimed_note(r);
        if matches!(r.status, Status::Proved | Status::Bounded(_)) {
            r.status = Status::Inconclusive(note.clone());
            r.unconditional = false;
        }
        r.constant_time = Some(ct_unchecked(&note));
    }
    report.funcs.extend(absent);
    let selected = |name: &str| opts.only.is_empty() || opts.only.iter().any(|n| n == name);
    // The marked functions of a name whose functions do not carry the same marks
    // (`ct::Spec::refused`): nothing was read under the name, so none was checked, and each
    // says so, by the function its result is of (the code at its address), not by the name.
    let mut told: HashSet<(&str, u16, u32)> = HashSet::new();
    for (&fid, why) in spec.refused() {
        let f = &prog.funcs[fid as usize];
        let note = format!("{CT_NOT_CHECKED}: {why}");
        let its = |a: u32| {
            env.func_addr[fid as usize].is_some_and(|x| x & !1 == a & !1)
                || env.copies.iter().any(|(&c, &g)| g == fid && c & !1 == a & !1)
        };
        let mut found = false;
        for r in (report.funcs.iter_mut()).filter(|r| base_of(&r.name) == &*f.name && its(r.addr)) {
            found = true;
            if matches!(r.status, Status::Proved | Status::Bounded(_)) {
                r.status = Status::Inconclusive(note.clone());
                r.unconditional = false;
            }
            r.constant_time = Some(ct_unchecked(&note));
        }
        // (One with no result of its own: a line for its declaration, once.)
        if !found && told.insert((&*f.name, f.loc.file, f.loc.line)) {
            if selected(&f.name) {
                report.funcs.push(ct_no_result(image, &f.name, None, note));
            } else {
                report.constant_time_not_selected.push(f.name.to_string());
            }
        }
    }
    let mut seen: HashSet<&str> = HashSet::new();
    for f in &prog.funcs {
        let name = &*f.name;
        if f.builtin || !spec.is_ct(name) || !seen.insert(name) {
            continue;
        }
        if report.funcs.iter().any(|r| base_of(&r.name) == name) {
            continue;
        }
        if !selected(name) {
            report.constant_time_not_selected.push(name.to_string());
            continue;
        }
        let note = match image.func(name) {
            Some(_) if super::library_code(image, env, name) => format!(
                "{CT_NOT_CHECKED}: the sources that were read do not define the function, and its code in the \
                 image was verified against nothing"
            ),
            _ => format!("{CT_NOT_CHECKED}: the function was not verified in this run"),
        };
        let at = image.func(name).map(|s| (s.addr, s.size));
        report.funcs.push(ct_no_result(image, name, at, note));
    }
}

/// The name of the function a result is of: that of a further copy names its address too.
fn base_of(name: &str) -> &str {
    name.split_once(" @ 0x").map_or(name, |s| s.0)
}

/// The checks that the rounds of `ct_auto` made and that got the time to end, for the rounds
/// that are made again in the same run (see `verify_placed`: the checks that the first part
/// of a run under `--timeout` did not finish are made after the other functions, from the
/// start).  The rounds are a function of the results they start from and of what their
/// checks find, so made again they ask for the same checks, in the same rounds, up to the
/// first one that did not end; each of those is found here and is not made again, and the
/// new rounds go on where the time ran out.  Without this the second time would first cost
/// what the first did, which is the time that was missing.
///
/// A check is found by what it is: the function, the copy of it, and the `Inputs` of its
/// round, under the same marks and options (one run of `verify_placed`).  Only a result that
/// neither the clock nor memory decided stands for the check (`ct_pass`): such a result is
/// the same whenever the check is made, so taking it from here changes nothing but the time.
/// A check that the clock cut, that was given up, or that was not started is made again.
///
/// What a check of the first part had found when the clock cut it is kept too, and marked
/// so.  It is the result of the check where the rounds made again cannot make it, or cut it
/// again before it has explored as much (`earlier_stands`): made again with less time than
/// it had, a check does not lose what it found.  So is a verdict that the clock struck
/// during and that does not say so (a proof, a difference, a violation: `clock_labelled`
/// leaves those as they are): it is not known to be what the check gives every time, so the
/// check is made again, and a result that the clock cut does not replace it.  (Not the
/// result of a check given up for memory: it is not one that the clock cut, see
/// `cut_by_clock`.)
#[derive(Default)]
pub(super) struct Made {
    rounds: Vec<(Inputs, Ended)>,
    /// The rounds in progress are those made again, after the other functions.
    pub(super) again: bool,
}

/// The results of the checks of one round (see `Made`), each by its function and the
/// address of the copy of it that was checked, with whether the check got to its end:
/// neither the clock nor memory decided the result.
type Ended = HashMap<(u32, Option<u32>), (FuncOutcome, bool)>;

/// Whether the result a check of the first part had (`old`, one that is kept because the
/// clock cut the check, or struck during it) stands, the same check made again having given
/// `new`: where the run decided that one (the clock, or memory: `timing::of_the_run`), and
/// either `old` is a verdict, which such a result never replaces, or `new` explored less.
/// As for a function that is verified once more: see `share_again` in `verify_placed`.
pub(super) fn earlier_stands(old: &FuncReport, new: &FuncReport) -> bool {
    let of_the_run = |r: &FuncReport| crate::timing::of_the_run(r.status.detail());
    of_the_run(new) && (!of_the_run(old) || new.not_started() || new.paths < old.paths)
}

impl Made {
    /// The planner only replays completed checks. Keep the full reports,
    /// including the interrupted checks, in the original for the real rounds.
    fn for_forecast(&self) -> Made {
        let copy = |ended: &Ended| {
            ended
                .iter()
                .filter(|(_, (_, whole))| *whole)
                .map(|(job, (o, _))| (*job, (ct_ahead::Forecast::from(o).into_outcome(), true)))
                .collect()
        };
        Made {
            rounds: (self.rounds.iter())
                .map(|(inputs, ended)| (inputs.clone(), copy(ended)))
                .collect(),
            again: self.again,
        }
    }

    fn of(&self, inputs: &Inputs) -> Option<&Ended> {
        self.rounds.iter().find(|r| r.0 == *inputs).map(|r| &r.1)
    }

    fn keep(&mut self, inputs: Inputs, results: Ended) {
        if results.is_empty() {
            return;
        }
        match self.rounds.iter_mut().find(|r| r.0 == inputs) {
            Some(r) => r.1.extend(results),
            None => self.rounds.push((inputs, results)),
        }
    }
}

/// Functions with code in the image that constant-time functions give secrets to are checked
/// as constant time for the secrets they are given (`Outcome::needs`): each with the union of
/// what all its callers give it, and its own marks if it has any.  That check gives needs of
/// its own, so this is repeated until every function given secrets has been checked for (a
/// superset of) all it is given; the marks only grow, so this ends.  A function that calls
/// itself, or a cycle of them, is checked like any other and rests on itself: its time is
/// independent of the secrets by induction on the depth of the calls, given that each call
/// gives the callee no more secrets than it is checked for.
///
/// The same fixed point settles which functions may leave secrets in memory (`dirty`, see
/// `ct::Checker::clean_results`): every function is first taken not to; a function whose check
/// says it may joins the set, and every result that took a member not to (`assumed_clean`) is
/// checked again with the larger set.  The set only grows, and a result checked with it takes
/// none of its members not to, so this ends too; at the end, every callee a result took not
/// to leave secrets has a check saying so.  (Bounded all the same: past `ROUNDS`, a result
/// that rests on an assumption not settled is not established.)
///
/// Which functions return a value that may depend on the secrets they are given (see
/// `ct::Checker::returned`) is settled the same way: every function with code here is first
/// taken to return a public value, one whose check finds otherwise (or that could not be
/// checked) joins the set `secret_ret`, and every result that took a member's value as
/// public (`assumed_public_return`) is checked again.  At the end, every callee whose return
/// value a result took as public has a check, for (a superset of) what its callers give it,
/// that finds it independent of the secrets.  A function that calls itself may take its own
/// return value as public: by induction on the depth of the calls, the inner call returning
/// the same value in two runs that give it the same public inputs.
///
/// `outs[i]` is the result for function `fids[i]`, at address `ats[i]` for a further copy; new
/// results replace the old ones or are added (a callee that was not verified, under `--only`).
///
/// Whether the checks did not get the time they are to have (`--timeout`): some were not
/// made, and what rests on those says so, or the deadline came while one was made, or one
/// that its share of the time left cut short could not be made once more (`whole_again`).
/// With more time the results would be others.  `made`: see `Made`.
#[allow(clippy::too_many_arguments)]
pub(super) fn ct_auto(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    opts: &Options,
    outs: &mut Vec<FuncOutcome>,
    fids: &mut Vec<u32>,
    ats: &mut Vec<Option<u32>>,
    mut made: Option<&mut Made>,
    progress: &Progress,
) -> bool {
    let cut = ct_pass(
        prog,
        image,
        env,
        opts,
        outs,
        fids,
        ats,
        None,
        made.as_deref_mut(),
        progress,
    );
    let mut late = BTreeMap::new();
    let mut callers = Vec::new();
    for (i, o) in outs.iter().enumerate() {
        let Some(c) = &o.report.constant_time else { continue };
        if c.later.is_empty() || c.violation.is_none() {
            continue;
        }
        callers.push(i);
        for (n, d) in &c.later {
            if let Some(d) = crate::ct::add_need(late.get_mut(n), d) {
                late.insert(n.clone(), d);
            }
        }
    }
    if late.is_empty() {
        return cut;
    }
    // A single additional fixed point covers the union of these
    // uncertain contexts, including nested callbacks. Nothing from
    // it enters the ordinary summaries, proof or coverage.
    let mut checks = Vec::new();
    let cut = cut
        | ct_pass(
            prog,
            image,
            env,
            opts,
            &mut checks,
            &mut Vec::new(),
            &mut Vec::new(),
            Some(&late),
            made,
            progress,
        );
    let mut diagnostics: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut edges: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for o in &checks {
        let f = &o.report;
        let name = f.name.split_once(" @ 0x").map_or(f.name.as_str(), |s| s.0);
        let messages = diagnostics.entry(name).or_default();
        if let Some(c) = &f.constant_time {
            let e = edges.entry(name).or_default();
            e.extend(c.needs.iter().map(|(n, _)| n.as_str()));
            e.extend(c.later.keys().map(String::as_str));
            for (v, src) in &c.violations {
                messages.push(format!("{}: {}", f.name, v.text(image, src.as_ref())));
            }
            if let Some(cut) = &c.cut_short {
                messages.push(format!("{}: {cut}", f.name));
            }
        } else {
            messages.push(format!("{}: timing not checked", f.name));
        }
        if !matches!(f.status, Status::Proved | Status::CtViolation(_)) {
            messages.push(format!("{}: {} ({})", f.name, f.status.label(), f.status.detail()));
        }
    }
    for i in callers {
        let c = outs[i].report.constant_time.as_mut().unwrap();
        let list = c.later.keys().cloned().collect::<Vec<_>>().join(", ");
        c.after_indirect.push(format!(
            "Memory effects of the indirect call are unknown. The combined check of later calls including {list} gives no timing guarantee."
        ));
        let mut seen = BTreeSet::new();
        let mut todo: Vec<_> = c.later.keys().map(String::as_str).collect();
        while let Some(name) = todo.pop() {
            if !seen.insert(name) {
                continue;
            }
            if let Some(v) = diagnostics.get(name) {
                c.after_indirect.extend(v.iter().cloned());
            } else {
                c.after_indirect.push(format!("{name}: timing not checked"));
            }
            if let Some(e) = edges.get(name) {
                todo.extend(e.iter().copied());
            }
        }
    }
    cut
}

/// The checks of `ct_pass` that are made once more with a function's own time limit, the
/// rounds being settled otherwise: those whose result says that the limit reached was a
/// share of the time left (`cut_by_share`), each once (`whole`).  (The checks of constant
/// time: a function that is neither marked nor given secrets is not this fixed point's.)
///
/// The shares are there for the rounds to go on: a round ends with its slowest check, so
/// a check gets an eighth of the time left, and a sixty-fourth once the clock cut it short
/// (`check_limit`).  Late in a long run that is seconds, for a function with half an hour
/// of its own (`--time-limit`), and a function that is checked in less than a minute alone
/// ended `time limit` with no path explored: its violation was not found, and the callees
/// it gives secrets to were never checked for them (issue #237).  With nothing else left
/// to settle, no round waits for such a check any more, and it is given the time the
/// function has; the deadline stands.  Checked so, it has that limit in the later rounds
/// too, for as long as the limit lets it end (`slow` otherwise, as before).
fn whole_again(
    outs: &[FuncOutcome],
    fids: &[u32],
    ats: &[Option<u32>],
    slow: &mut HashSet<(u32, Option<u32>)>,
    whole: &mut HashSet<(u32, Option<u32>)>,
) -> Vec<(u32, Option<u32>)> {
    let mut jobs = Vec::new();
    for (i, o) in outs.iter().enumerate() {
        let job = (fids[i], ats[i]);
        if o.report.constant_time.is_some() && super::cut_by_share(&o.report) && whole.insert(job) {
            slow.remove(&job);
            jobs.push(job);
        }
    }
    jobs
}

/// Whether the result of a check says that the check is slow (see `check_limit`): the clock
/// cut it short.  A check given up for memory is not one: that it was says what else the run
/// held at that moment, and nothing of how long the check takes.  Its result names the time
/// limit all the same, as another limit of the run (`mem::STOPPED`: so that no cache keeps
/// it and it replaces no result), and a check was taken for slow on those words: given a
/// sixty-fourth of the time left from then on, and, where the attempt given up was the one
/// it had with the function's own time limit (`whole_again`), with a result that read
/// `time limit` for a limit the function never had (issue #237).
///
/// `given_up`: the worker's job says that the function was given up for memory in it
/// (`mem::stopped`), whatever the result reads: it may be that of another way the function
/// was tried, which the clock is then said to have decided.
fn cut_by_clock(r: &FuncReport, given_up: bool) -> bool {
    let detail = r.status.detail();
    crate::timing::of_the_run(detail)
        && !given_up
        && !detail.contains(crate::mem::STOPPED)
        // (Nor is one given up for the stack: its result names the time limit for the same
        // reason, see `stack::Exhausted::detail`.)
        && !detail.contains(crate::stack::LIMIT)
}

/// The time limit of one check of a round of `ct_pass`, a function's own being `limit`.
/// Without a run deadline it is that.  With one (`left`: the time left of the checks'
/// part of the run), a check gets at most an eighth of the time left, so that the rounds
/// after a slow one still have some.  A round ends with its slowest check, and a function
/// is checked again in many rounds: one whose check the clock cut short before (`slow`)
/// gets an eighth of that, so that it does not hold up every round it is part of.
fn check_limit(left: Option<Duration>, limit: Duration, slow: bool) -> Duration {
    match left {
        None => limit,
        Some(left) => limit.min(left / if slow { 64 } else { 8 }),
    }
}

/// Where the test hook `CVERIF_CT_CUT_AFTER` ends the time of the rounds of checks of
/// `ct_pass`, whatever the clock says.
#[derive(Debug, PartialEq)]
enum CutAfter {
    /// After this many rounds: no check of a later round is made.
    Rounds(usize),
    /// When a check of the function of this name has explored this many paths: the
    /// deadline falls on that check there (`timing::fall_after_paths`), which the clock
    /// cuts as it cuts a check in progress when the time of the rounds is over, and no
    /// check of a later round is made.  The other checks of its round are made as they
    /// are: what the hook gives does not depend on which thread was first.
    Paths(String, usize),
}

/// What the test hook `CVERIF_CT_CUT_AFTER=n` says: the time of the rounds of checks of
/// `ct_pass` ends after `n` of them.  `n,m`: after `n` rounds, and after `m` where the rounds
/// are made again after the other functions (`again`, see `Made`); one left out: no such end.
/// In place of a number of rounds, `name:k`: on the check of function `name`, after `k`
/// paths (`CutAfter::Paths`).  So `h:40,h:8` cuts the check of `h` after forty paths in the
/// first part of the run, and after eight where it is made again.
fn cut_after(value: &str, again: bool) -> Option<CutAfter> {
    let (first, second) = value.split_once(',').unwrap_or((value, value));
    let field = if again { second } else { first };
    match field.rsplit_once(':') {
        Some((name, paths)) => Some(CutAfter::Paths(name.to_string(), paths.parse().ok()?)),
        None => field.parse().ok().map(CutAfter::Rounds),
    }
}

/// How the rounds of `ct_rounds` get the results of their checks.
enum Rounds<'r, 'a> {
    /// The rounds of the run.  Each check is made by the round, or found made where
    /// results are kept (`ct_ahead::Ahead::find`): in an earlier round, or ahead of this one.
    Made(Option<&'r ct_ahead::Ahead<'a>>),
    /// The rounds as they will go on, as far as the results so far tell: nothing is made
    /// here, and nothing of the run changes (see `ct_ahead::Ahead::foresee`).
    Foreseen(&'r ct_ahead::Ahead<'a>, &'r mut ct_ahead::Look),
}

/// The fixed point of `ct_auto`, for the functions marked (or, with `late`, for those that
/// later calls give secrets to).  Whether its checks did not get the time they are to have
/// (see `ct_auto`): its time ran out before they had settled, or on one of them.
///
/// The rounds are those of `ct_rounds`. With spare capacity, the same rounds
/// are foreseen beside them from the results the pass starts from, and the
/// checks they will ask for are made ahead. See `ct_ahead`.
#[allow(clippy::too_many_arguments)]
fn ct_pass(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    opts: &Options,
    outs: &mut Vec<FuncOutcome>,
    fids: &mut Vec<u32>,
    ats: &mut Vec<Option<u32>>,
    late: Option<&BTreeMap<String, crate::ct::Need>>,
    kept: Option<&mut Made>,
    progress: &Progress,
) -> bool {
    let run = ct_ahead::Run {
        prog,
        image,
        env,
        opts,
        progress,
    };
    let Some(ahead) = ct_ahead::Ahead::new(run) else {
        return ct_rounds(&run, outs, fids, ats, late, kept, Rounds::Made(None));
    };
    if !ahead.plans() || opts.ct_spec.is_none() {
        return ct_rounds(&run, outs, fids, ats, late, kept, Rounds::Made(Some(&ahead)));
    }
    let first: Vec<_> = outs.iter().map(ct_ahead::Forecast::from).collect();
    let (first_fids, first_ats) = (fids.clone(), ats.clone());
    // (What the first part of a run under a deadline made, as it is when the pass starts:
    // what the rounds find there, the rounds foreseen find too.  What the pass adds to it,
    // it made itself: that is in what `ahead` keeps.)
    let mut before = kept.as_deref().map(Made::for_forecast);
    let ahead = &ahead;
    let no_time = std::thread::scope(|s| {
        // (The threads started here end with the pass, on whatever way out.)
        let _over = ahead.until_over();
        let foresee = move |look: &mut ct_ahead::Look| {
            let mut outs = first.iter().cloned().map(ct_ahead::Forecast::into_outcome).collect();
            let (mut fids, mut ats) = (first_fids.clone(), first_ats.clone());
            let rounds = Rounds::Foreseen(ahead, look);
            ct_rounds(&run, &mut outs, &mut fids, &mut ats, late, before.as_mut(), rounds);
        };
        // (Without the thread nothing is made ahead: the rounds are as they were.)
        let planner = std::thread::Builder::new()
            .name("cverif-ahead".into())
            .stack_size(8 << 20);
        let _ = planner.spawn_scoped(s, move || ahead.plan(s, foresee));
        ct_rounds(&run, outs, fids, ats, late, kept, Rounds::Made(Some(ahead)))
    });
    // (What one of those threads ended on, if one failed: raised here, as a worker's is.)
    ahead.finish();
    no_time
}

/// The rounds of `ct_pass`: see `ct_auto` for what they settle, and `Rounds` for where the
/// results of their checks come from.
fn ct_rounds(
    run: &ct_ahead::Run,
    outs: &mut Vec<FuncOutcome>,
    fids: &mut Vec<u32>,
    ats: &mut Vec<Option<u32>>,
    late: Option<&BTreeMap<String, crate::ct::Need>>,
    mut kept: Option<&mut Made>,
    mut mode: Rounds,
) -> bool {
    let ct_ahead::Run {
        prog,
        image,
        env,
        opts,
        progress,
    } = *run;
    let Some(spec) = opts.ct_spec.clone() else { return false };
    // (The rounds foreseen make nothing, have all the time, and say nothing.)
    let sim = matches!(mode, Rounds::Foreseen(..));
    let ahead = match &mode {
        Rounds::Made(ahead) => *ahead,
        Rounds::Foreseen(..) => None,
    };
    // (In the rounds foreseen: the functions whose checks are in progress.  Their results
    // are not known, and they are not taken as functions that could not be checked.)
    let mut in_progress: HashSet<String> = HashSet::new();
    fn base(n: &str) -> &str {
        n.split_once(" @ 0x").map_or(n, |s| s.0)
    }
    let mut extra: HashMap<String, crate::ct::Need> = HashMap::new();
    // (The facts each function given secrets was last checked assuming, see `next_facts`.)
    let mut given: HashMap<String, crate::ct::Facts> = HashMap::new();
    let mut dirty: HashSet<String> = HashSet::new();
    let mut fixed: HashMap<String, BTreeSet<u32>> = HashMap::new();
    let mut dparams: HashMap<String, BTreeSet<usize>> = HashMap::new();
    let mut nonnull: HashMap<String, BTreeSet<usize>> = HashMap::new();
    let mut dext: HashMap<String, BTreeMap<usize, Option<crate::ct::StoreMask>>> = HashMap::new();
    let mut wr: HashMap<String, crate::ct::Writes> = HashMap::new();
    // (What the restart below starts from: the results of the first run, the words found.)
    let mut seed: HashMap<String, crate::ct::Writes> = HashMap::new();
    // Initializers checked while a wipe still had public arguments.
    let mut initializers: HashMap<String, crate::ct::Writes> = HashMap::new();
    let mut restarted = false;
    let copy = |o: &FuncOutcome| FuncOutcome {
        report: o.report.clone(),
        cov: o.cov.clone(),
        bytes: o.bytes.clone(),
    };
    let first: Vec<FuncOutcome> = outs.iter().map(copy).collect();
    // (The results the fixed point settled on before it was made once more from the
    // start, under a deadline.)
    let mut settled = None;
    // The fixed point did not get the time to end (`--timeout`), see `ct_unconfirmed`.
    let mut cut = false;
    // (For tests: `CVERIF_CT_CUT_AFTER` ends the time after a number of rounds of checks,
    // or on a check after a number of paths, whatever the clock says: see `cut_after`.
    // `last`: how many rounds have the time; `fell`: the deadline fell on a check.)
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
    let second = kept.as_deref().is_some_and(|k| k.again);
    let cut_after = (std::env::var("CVERIF_CT_CUT_AFTER").ok()).and_then(|v| cut_after(&v, second));
    let (rounds_with_time, falls_on) = match &cut_after {
        Some(CutAfter::Rounds(n)) => (*n, None),
        Some(CutAfter::Paths(name, paths)) => (usize::MAX, Some((name.as_str(), *paths))),
        None => (usize::MAX, None),
    };
    let (last, fell) = (AtomicUsize::new(rounds_with_time), AtomicBool::new(false));
    let out_of_time = |made: usize| !sim && (run_deadline_reached(opts) || made >= last.load(Relaxed));
    // The deadline came while a check was made: its result is what the check had found
    // by then, and not what it finds.
    let mut struck = false;
    // (For tests: `CVERIF_CT_SHARE_MS=n` makes the share of a check under a deadline `n`
    // milliseconds, whatever time is left: see `check_limit` and `whole_again`.)
    let test_share = (std::env::var("CVERIF_CT_SHARE_MS").ok())
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis);
    // (For tests: `CVERIF_CT_GIVE_UP=name:n` gives the `n`-th check of function `name` that
    // these rounds make up as memory that runs out does (`mem::give_up_at_term`: at the
    // next term a function builds, so on one thread, `-j 1`), and `name:n-m` every one from
    // the `n`-th to the `m`-th.)
    let test_give_up = std::env::var("CVERIF_CT_GIVE_UP").ok().and_then(|v| {
        let (name, checks) = v.rsplit_once(':')?;
        let (first, last) = checks.split_once('-').unwrap_or((checks, checks));
        Some((name.to_string(), first.parse::<usize>().ok()?..=last.parse().ok()?))
    });
    let test_checks = std::sync::atomic::AtomicUsize::new(0);
    let mut made = 0;
    // (The checks that were not made for want of time, as they stand: see `ct_left_open`.)
    let mut unmade: HashSet<(u32, Option<u32>)> = HashSet::new();
    // (The checks the clock cut short, under a deadline: see the share of a check below.)
    let mut slow: HashSet<(u32, Option<u32>)> = HashSet::new();
    // (Those made once more with a function's own time limit, see `whole_again`.)
    let mut whole: HashSet<(u32, Option<u32>)> = HashSet::new();
    let (first_fids, first_ats) = (fids.clone(), ats.clone());
    // The violation the first check of a marked function found for its own marks, if it
    // is one that no later check can take back (see `own_violation`).
    let own = |fid: u32, at: Option<u32>| {
        let k = (0..first.len()).find(|&k| first_fids[k] == fid && first_ats[k] == at)?;
        own_violation(&first[k].report, &spec).then(|| copy(&first[k]))
    };
    let mut secret_ret: HashSet<String> = HashSet::new();
    let mut tried: HashSet<String> = HashSet::new();
    // The functions that differ when they are verified alone and whose verdict is not a
    // difference: not checked on their own, followed from the checks of their callers
    // (see `ct_fitted`).  What is known of one is known for the rest of the rounds.
    let mut followed: BTreeSet<String> = BTreeSet::new();
    // (The checks made again for one of them, once each: one that still gives it secrets
    // by a call then rests on a function that is not checked.)
    let mut refollowed: HashSet<(u32, Option<u32>, String)> = HashSet::new();
    let mut cur = spec.clone();
    let mut rounds = 0;
    const ROUNDS: usize = 64;
    if !sim {
        // (The time of each round is said as it ends: what came before the first one,
        // the functions themselves, is not that round's.)
        crate::timing::mark("functions, before the rounds of constant-time checks");
    }
    loop {
        let mut want = late.cloned().unwrap_or_default();
        for o in outs.iter() {
            let Some(c) = &o.report.constant_time else { continue };
            let nested = c.later.iter().filter(|_| late.is_some());
            for (n, d) in c.needs.iter().map(|(n, d)| (n, d)).chain(nested) {
                if let Some(d) = crate::ct::add_need(want.get_mut(n), d) {
                    want.insert(n.clone(), d);
                }
            }
        }
        let checked = |n: &str| {
            in_progress.contains(n) || (outs.iter()).any(|o| o.report.name == n && o.report.constant_time.is_some())
        };
        // The facts each function is to be checked assuming (see `ct::Need::facts`): what
        // every call that gives it secrets in the latest checks shows, for a function only
        // checked direct calls enter (see `facts_apply`), none otherwise. These facts are not kept
        // from one round to the next: a caller checked again may show more of its arguments
        // (once its own check assumes facts of its parameters), or less.  Either way the
        // function is checked again (and the results that took its last check in turn, as
        // what it finds changes), so that at the end every function was checked assuming
        // what every call of the last checks shows (`covers`), or the claims resting on it
        // are not established (past `ROUNDS`).
        let next_facts = |n: &str, d: &crate::ct::Need| -> Option<crate::ct::Facts> {
            if !facts_apply(prog, env, &spec, n) {
                return None;
            }
            d.facts.clone().filter(|f| !f.is_empty())
        };
        let grow: Vec<String> = (want.iter())
            .filter(|(n, _)| !followed.contains(*n))
            .filter(|(n, d)| {
                !(cur.marked(n).is_some_and(|h| h.covers(d)) && (checked(n) || tried.contains(*n)))
                    || next_facts(n, d) != given.get(*n).cloned()
            })
            .map(|(n, _)| n.clone())
            .collect();
        let grow_facts: Vec<Option<crate::ct::Facts>> = grow.iter().map(|n| next_facts(n, &want[n])).collect();
        // A function given secrets that could not be checked may leave them anywhere.
        // Add the stores from the checks below, once we know which checks are stale.
        // (So may one that is followed, where a check gave it secrets by a call.)
        let unchecked = |n: &&String| !checked(n) && (tried.contains(*n) || followed.contains(*n));
        let mut more = dirty.clone();
        more.extend(want.keys().filter(unchecked).cloned());
        // The functions whose return value may depend on the secrets: likewise.
        let mut more_ret = secret_ret.clone();
        for o in outs.iter() {
            if o.report.constant_time.as_ref().is_some_and(|c| !c.public_return) {
                more_ret.insert(base(&o.report.name).to_string());
            }
        }
        more_ret.extend(want.keys().filter(unchecked).cloned());
        // A getter can have a secret return value for one caller and a
        // public one for another. Keep only the exact entry word common
        // to every returning machine path, for a single verified body.
        // A caller still has to show that word public at the call.
        let mut slot_returns = HashMap::new();
        for (o, &fid) in outs.iter().zip(fids.iter()) {
            let f = &o.report;
            let name = &f.name;
            if more_ret.contains(name)
                && f.status == Status::Proved
                && f.paths > 0
                && let Some(c) = &f.constant_time
                && c.claim == "proved"
                && let Some(a) = c.return_word
                && !env.clones.contains_key(&fid)
                && !env.copies.values().any(|&x| x == fid)
                && facts_apply(prog, env, &spec, name)
            {
                slot_returns.insert(name.clone(), a);
            }
        }
        // Where the others store secrets behind their pointer parameters: a caller that took
        // one of them not to leave secrets in memory with fewer such parameters is checked
        // again too (the sets only grow).
        // (And where behind them: a caller that took fewer words is checked again too.)
        let mut more_fixed = fixed.clone();
        let mut more_params = dparams.clone();
        let mut more_nonnull = nonnull.clone();
        let mut more_ext = dext.clone();
        for o in outs.iter() {
            // The same for the union of static words across paths and copies.
            // A check that counted on fewer must be repeated just as for
            // a change in the words behind a pointer parameter.
            if let Some(c) = o.report.constant_time.as_ref().filter(|c| !c.fixed_stores.is_empty()) {
                let n = base(&o.report.name);
                if !more.contains(n) {
                    let words = more_fixed.entry(n.to_string()).or_default();
                    words.extend(&c.fixed_stores);
                    if words.len() > crate::ct::PLACE_WORDS as usize {
                        more.insert(n.to_string());
                    }
                }
            }
            if let Some(c) = o.report.constant_time.as_ref().filter(|c| !c.dirty_params.is_empty()) {
                let n = base(&o.report.name);
                let params = more_params.entry(n.to_string()).or_default();
                let guarded = more_nonnull.entry(n.to_string()).or_default();
                let e = more_ext.entry(n.to_string()).or_default();
                for &i in &c.dirty_params {
                    crate::ct::join_store_param(params, guarded, i, c.nonnull_stores.contains(&i));
                    let w = c.store_masks.get(&i).copied().flatten();
                    crate::ct::join_mask(e, i, w);
                }
            }
        }
        let changed: HashSet<String> = (more_params.iter())
            .filter(|(n, p)| dparams.get(*n) != Some(*p) || more_nonnull.get(*n) != nonnull.get(*n))
            .map(|(n, _)| n.clone())
            .chain(
                more_fixed
                    .iter()
                    .filter(|(n, w)| fixed.get(*n) != Some(*w))
                    .map(|(n, _)| n.clone()),
            )
            .chain(
                (more_ext.iter())
                    .filter(|(n, e)| dext.get(*n) != Some(*e))
                    .map(|(n, _)| n.clone()),
            )
            .collect();
        // The words the others write behind their pointer parameters on every path that
        // returns (see `ct::Checker::written_words`): only from a check whose claim is
        // proved (every path explored), the words every copy of the function writes.  Unlike
        // the sets above these may shrink as well as grow: a result that took one of them is
        // checked again whenever it changes, either way, so that in the end every result
        // took words its callee's last check found.
        // (A function with no check of its own in this run keeps what an earlier run of the
        // fixed point found, `seed`: see the restart below.)
        let mut more_wr = seed.clone();
        for o in outs.iter().filter(|o| o.report.constant_time.is_some()) {
            more_wr.remove(base(&o.report.name));
        }
        let mut no_wr: HashSet<String> = HashSet::new();
        for o in outs.iter() {
            let n = base(&o.report.name);
            match o.report.constant_time.as_ref() {
                None => {}
                Some(c) if c.claim == "proved" && !no_wr.contains(n) => {
                    let w = c.writes.clone();
                    match more_wr.get_mut(n) {
                        None => {
                            more_wr.insert(n.to_string(), w);
                        }
                        Some(have) => have.intersect(&w),
                    }
                }
                _ => {
                    no_wr.insert(n.to_string());
                    more_wr.remove(n);
                }
            }
        }
        more_wr.retain(|_, w| !w.is_empty());
        if !restarted {
            // A finalizer can use an initialized count as an offset in a
            // second call to the same wipe. Before that count is known,
            // this gives the wipe a secret address, invalidating the
            // initializer's earlier check (#74). Save the result across
            // all copies for the restart only. All its dependencies must
            // be checked again before it can support a verdict.
            for o in outs.iter() {
                let n = base(&o.report.name);
                if let Some(w) = more_wr.get(n)
                    && let Some(c) = &o.report.constant_time
                    && (!w.sized.is_empty()
                        || c.assumed_written
                            .iter()
                            .any(|f| wr.get(f).is_some_and(|v| !v.sized.is_empty())))
                {
                    initializers.insert(n.to_owned(), w.clone());
                }
            }
        }
        let changed_wr: HashSet<&String> = (more_wr.keys().chain(wr.keys()))
            .filter(|n| more_wr.get(*n) != wr.get(*n))
            .collect();
        let stale = |c: &Outcome| {
            c.assumed_clean.iter().any(|n| changed.contains(n))
                || c.assumed_public_return.iter().any(|n| more_ret.contains(n))
                || c.used_words.iter().any(|(n, a)| slot_returns.get(n) != Some(a))
                || c.assumed_written.iter().any(|n| changed_wr.contains(n))
        };
        // An earlier check can give a local an unknown value just before
        // its initializer proves it public. Copying that value through an
        // unknown pointer would permanently mark all memory secret for
        // every caller (#74). Defer a new unbounded store if this very
        // check is already due for replacement. Each deferred check is in
        // grow or again, so we cannot settle before seeing its replacement.
        // A store that survives the recheck still invalidates every user.
        for o in outs.iter() {
            if let Some(c) = &o.report.constant_time
                && c.dirty
                && !stale(c)
            {
                let n = base(&o.report.name);
                if !grow.iter().any(|f| f == n) {
                    more.insert(n.to_string());
                }
            }
        }
        // A check that gave secrets to a function followed from now on is made again, with
        // the function's code followed: once, see `refollowed`.
        let refollow = |i: usize, c: &Outcome| {
            (c.needs.iter().map(|n| &n.0))
                .chain(c.later.keys())
                .any(|n| followed.contains(n) && !refollowed.contains(&(fids[i], ats[i], n.clone())))
        };
        let again: Vec<usize> = (0..outs.len())
            .filter(|&i| {
                (outs[i].report.constant_time.as_ref())
                    .is_some_and(|c| c.assumed_clean.iter().any(|n| more.contains(n)) || stale(c) || refollow(i, c))
            })
            .collect();
        // Settled, but for the checks that their share of the time left cut short
        // (`check_limit`, and the shares of the marked functions themselves): those are made
        // once more, each with the time limit of a function, and what they then find (the
        // callees they give secrets to) is settled in further rounds, see `whole_again`.
        let short = if grow.is_empty()
            && again.is_empty()
            && more == dirty
            && changed.is_empty()
            && more_ret == secret_ret
            && changed_wr.is_empty()
            && !out_of_time(made)
        {
            whole_again(outs, fids, ats, &mut slow, &mut whole)
        } else {
            Vec::new()
        };
        let mut restart_jobs: Vec<(u32, Option<u32>)> = short;
        let (grow, again) = if restart_jobs.is_empty()
            && grow.is_empty()
            && again.is_empty()
            && more == dirty
            && changed.is_empty()
            && more_ret == secret_ret
            && changed_wr.is_empty()
        {
            // Settled.  Where a check took bytes of a local object as secret after a call
            // only for want of the words the callee writes, known now (`wants_written`), the
            // fixed point is made once more from the start with them known: what such a check
            // gave its callees, and what their checks found in turn, only ever grows (`extra`
            // and the sets above), so a later check of the caller alone could not take it
            // back.  The words found are kept (`seed`): each was found by a check of every
            // path of its function, whatever that function was given, and holds in any run.
            let wants = |c: &Outcome| {
                c.wants_written
                    .iter()
                    .any(|n| wr.contains_key(n) || initializers.contains_key(n))
            };
            if restarted || !outs.iter().any(|o| o.report.constant_time.as_ref().is_some_and(wants)) {
                break;
            }
            // (Not without time for it: what is settled is kept, also in case the time
            // runs out on the way, see `settled` below.  Its violations may be ones the
            // second run would take back: see `ct_unconfirmed`.)
            if out_of_time(made) {
                cut = true;
                break;
            }
            restarted = true;
            unmade.clear();
            if !sim && (opts.deadline.is_some() || cut_after.is_some()) {
                settled = Some((
                    outs.iter().map(copy).collect(),
                    fids.clone(),
                    ats.clone(),
                    unmade.clone(),
                ));
            }
            rounds = 0;
            refollowed.clear();
            seed = wr.clone();
            // These are starting guesses. The first new check of each
            // initializer replaces its seed, even if the check fails.
            // A change then schedules every user via assumed_written.
            seed.extend(std::mem::take(&mut initializers));
            outs.clear();
            outs.extend(first.iter().map(|o| FuncOutcome {
                report: o.report.clone(),
                cov: o.cov.clone(),
                bytes: o.bytes.clone(),
            }));
            *fids = first_fids.clone();
            *ats = first_ats.clone();
            extra.clear();
            given.clear();
            tried.clear();
            more = HashSet::new();
            more_fixed = HashMap::new();
            more_params = HashMap::new();
            more_nonnull = HashMap::new();
            more_ext = HashMap::new();
            more_ret = HashSet::new();
            slot_returns.clear();
            // (Every function checked in the first run, the marked ones, checked again with
            // the words known: what their checks give their callees is where the rest starts.)
            restart_jobs = (0..outs.len())
                .filter(|&i| outs[i].report.constant_time.is_some())
                .map(|i| (fids[i], ats[i]))
                .collect();
            (Vec::new(), Vec::new())
        } else {
            (grow, again)
        };
        rounds += 1;
        if rounds > ROUNDS {
            // Not settled: every check the next round would have made again (`again`: one
            // that took a callee clean whose check now says it leaves secrets in memory or
            // behind a pointer parameter, `changed`, ...; `grow`: a function to check for
            // more than it was), and every check that took what one of those says of itself
            // (its callers', in turn).  Their claims rest on checks that are out of date.
            // (Only the callees' claims were followed, through `needs`, and a caller that
            // took a callee clean whose last check found it stores the secret behind its
            // pointer parameter, `dirty_params`, kept "constant time" while it indexed a
            // table with what the callee stored.)
            let mut stale: HashSet<String> = grow.iter().cloned().collect();
            stale.extend(again.iter().map(|&i| base(&outs[i].report.name).to_string()));
            loop {
                let mut grew = false;
                for o in outs.iter() {
                    let Some(c) = &o.report.constant_time else { continue };
                    let n = base(&o.report.name);
                    if stale.contains(n) {
                        continue;
                    }
                    let took = |x: &String| stale.contains(x.as_str());
                    if c.assumed_clean.iter().any(took)
                        || c.assumed_public_return.iter().any(took)
                        || c.used_words.keys().any(took)
                        || c.assumed_written.iter().any(took)
                        || c.needs.iter().any(|(x, _)| took(x))
                        || c.rests_on.iter().any(|(x, _)| took(x))
                    {
                        stale.insert(n.to_string());
                        grew = true;
                    }
                }
                if !grew {
                    break;
                }
            }
            for o in outs.iter_mut() {
                let Some(c) = &mut o.report.constant_time else { continue };
                let open = stale.contains(base(&o.report.name))
                    || c.assumed_clean.iter().any(|n| more.contains(n) || changed.contains(n))
                    || c.assumed_public_return.iter().any(|n| more_ret.contains(n))
                    || c.assumed_written.iter().any(|n| changed_wr.contains(n))
                    || (c.needs.iter()).any(|(n, d)| !cur.marked(n).is_some_and(|h| h.covers(d)));
                if open && !matches!(o.report.status, Status::Mismatch(_) | Status::CtViolation(_)) {
                    c.claim = "inconclusive";
                    c.note = "constant time not established: the checks of its callees did not settle".into();
                    o.report.status = Status::Inconclusive(c.note.clone());
                }
            }
            break;
        }
        dirty = more;
        fixed = more_fixed;
        dparams = more_params;
        nonnull = more_nonnull;
        dext = more_ext;
        secret_ret = more_ret;
        wr = if restarted && rounds == 1 {
            seed.clone()
        } else {
            more_wr
        };
        for (n, f) in grow.iter().zip(grow_facts) {
            if let Some(d) = crate::ct::add_need(extra.get_mut(n), &want[n]) {
                extra.insert(n.clone(), d);
            }
            match f {
                Some(f) => given.insert(n.clone(), f),
                None => given.remove(n),
            };
            tried.insert(n.clone());
        }
        // (Each function checked assuming the facts its latest check assumed: `given`.)
        let mut checked_for = extra.clone();
        for (n, d) in checked_for.iter_mut() {
            d.facts = given.get(n).cloned();
        }
        let inputs = Inputs {
            callees: checked_for,
            dirty: dirty.clone(),
            params: dparams.clone(),
            masks: dext.clone(),
            secret_ret: secret_ret.clone(),
            slots: slot_returns,
            written: wr.clone(),
            nonnull: nonnull.clone(),
            fixed: fixed.clone(),
            followed: followed.clone(),
        };
        cur = std::sync::Arc::new(inputs.spec(&spec));
        // (The checks of this round that were made before, in this run: see `Made`.)
        let known = kept.as_deref().and_then(|k| k.of(&inputs));
        // (With a deadline, each check has a share of the time left: see `check_limit`.)
        let left = (opts.deadline).map(|d| d.saturating_duration_since(Instant::now()));
        let share = |slow: bool| match (left, test_share) {
            (Some(_), Some(share)) => share.min(opts.time_limit),
            _ => check_limit(left, opts.time_limit, slow),
        };
        let with = Options {
            ct_spec: Some(cur.clone()),
            time_limit: share(false),
            ..opts.clone()
        };
        let mut jobs: Vec<(u32, Option<u32>)> = again.iter().map(|&i| (fids[i], ats[i])).collect();
        for &i in &again {
            let Some(c) = &outs[i].report.constant_time else {
                continue;
            };
            for n in (c.needs.iter().map(|n| &n.0)).chain(c.later.keys()) {
                if followed.contains(n) {
                    refollowed.insert((fids[i], ats[i], n.clone()));
                }
            }
        }
        jobs.extend(restart_jobs);
        for n in &grow {
            let Some(fid) = body_of(prog, env, n) else {
                continue;
            };
            jobs.push((fid, None));
            let mut copies: Vec<u32> = (env.copies.iter()).filter(|c| *c.1 == fid).map(|c| *c.0).collect();
            copies.sort_unstable();
            jobs.extend(copies.into_iter().map(|a| (fid, Some(a))));
        }
        jobs.sort_unstable();
        jobs.dedup();
        let to_its_end = |job: &(u32, Option<u32>)| known.and_then(|k| k.get(job)).is_some_and(|c| c.1);
        let before = jobs.iter().filter(|j| to_its_end(j)).count();
        let before = match before {
            0 => String::new(),
            n => format!(", {n} of them made before"),
        };
        let idx: Vec<u32> = (0..jobs.len() as u32).collect();
        // (Once more with a function's own time limit, and from then on while that lets
        // the check end: see `whole_again`.  With the limit, the function's own where this
        // one is a share: not said of one that had the whole limit once, that one was its
        // own.)
        let limit_of = |job: &(u32, Option<u32>)| {
            let limit = if whole.contains(job) && !slow.contains(job) {
                opts.time_limit
            } else {
                share(slow.contains(job))
            };
            let share_of = (limit < opts.time_limit && !whole.contains(job)).then_some(opts.time_limit);
            (limit, share_of)
        };
        // (The checks of this round that were given up for memory: see `cut_by_clock`.)
        let given_up: std::sync::Mutex<HashSet<(u32, Option<u32>)>> = Default::default();
        // (Those made now that memory did not give up, each with whether it got to its end:
        // neither the clock nor memory decided its result.  See `Made`.)
        let ended: std::sync::Mutex<HashMap<(u32, Option<u32>), bool>> = Default::default();
        // (Those that had no time now, and have what the first part of the run had found
        // as their result, if anything: see `ct_left_open`.)
        let not_now: std::sync::Mutex<HashSet<(u32, Option<u32>)>> = Default::default();
        // A check that `--timeout` leaves no time to start says nothing: it
        // must not replace a result (#181).
        // (With other functions in progress, the workers that verify those make the
        // checks: see `Spare`.)
        let check = |i: u32| {
            let (fid, at) = jobs[i as usize];
            let job = (fid, at);
            // (Nothing is started ahead while checks of the round wait for a thread.)
            if let Some(ahead) = ahead {
                ahead.begins();
            }
            // (Made before, to its end: it needs no time.)
            let before = known.and_then(|k| k.get(&job));
            if let Some((o, true)) = before {
                if let Some(ahead) = ahead {
                    ahead.settled(job, o, false);
                }
                return Some(o.copy());
            }
            // (Cut by the clock in the first part: what it had found then is its result
            // where it is not made again.)
            let before = before.filter(|_| second);
            let earlier = || before.map(|c| c.0.copy());
            if out_of_time(made) {
                not_now.lock().unwrap_or_else(|e| e.into_inner()).insert(job);
                return earlier();
            }
            if let Some((name, checks)) = &test_give_up
                && *name == *prog.funcs[fid as usize].name
                && checks.contains(&(test_checks.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1))
            {
                crate::mem::give_up_at_term(1, 0, false);
            }
            let (limit, share_of) = limit_of(&job);
            // (For tests: the deadline falls on this check after a number of paths.)
            let falls = falls_on.filter(|on| on.0 == &*prog.funcs[fid as usize].name);
            let falling = falls.map(|on| crate::timing::fall_after_paths(on.1));
            // The same check made already, in an earlier round or ahead of this one, is
            // not made again: its result is the one this check gives (see `ct_ahead`).
            let answer = match ahead.and_then(|ahead| ahead.find(job, &cur, limit)) {
                Some(answer) => answer,
                None => {
                    let _inline = ahead.map(|ahead| ahead.inline());
                    // (What the check reads of the obligations of the round is recorded
                    // where its result may stand for a later one.)
                    let (spec, reads) = match ahead {
                        Some(_) => {
                            let (spec, reads) = cur.watched();
                            (std::sync::Arc::new(spec), Some(reads))
                        }
                        None => (cur.clone(), None),
                    };
                    let order = ct_ahead::Order {
                        job,
                        spec,
                        limit,
                        share_of,
                        round: rounds,
                        ahead: false,
                    };
                    let name = &*prog.funcs[fid as usize].name;
                    let answer = ct_ahead::make(run, &order, None, || {
                        if let Some(ahead) = ahead {
                            ahead.hold(name);
                        }
                    });
                    if let (Some(ahead), Some(reads)) = (ahead, reads) {
                        ahead.made(&order, reads, &answer);
                    }
                    answer
                }
            };
            let (o, clock) = (answer.out, answer.clock);
            if falling.is_some_and(|falling| falling.fell()) {
                fell.store(true, Relaxed);
            }
            let detail = o.report.status.detail();
            if answer.given_up {
                given_up.lock().unwrap_or_else(|e| e.into_inner()).insert(job);
            } else if !detail.contains(crate::mem::STOPPED) {
                let whole = !clock && !crate::timing::of_the_run(detail);
                ended.lock().unwrap_or_else(|e| e.into_inner()).insert(job, whole);
            }
            let o = match before {
                Some((old, _)) if earlier_stands(&old.report, &o.report) => {
                    not_now.lock().unwrap_or_else(|e| e.into_inner()).insert(job);
                    Some(old.copy())
                }
                // (A check that waited for memory until the deadline was not made either.)
                _ => (!o.report.not_started()).then_some(o),
            };
            if let (Some(ahead), Some(o)) = (ahead, &o) {
                ahead.settled(job, o, cut_by_clock(&o.report, answer.given_up));
            }
            o
        };
        // (In the rounds foreseen: the checks that the clock cut short, see `slow`.)
        let mut foreseen_slow = Vec::new();
        let results: Vec<Option<FuncOutcome>> = match &mut mode {
            Rounds::Foreseen(ahead, look) => {
                // (Made in the first part of the run, to its end: found by the round.)
                let before = |job: &(u32, Option<u32>)| {
                    let made = known.and_then(|k| k.get(job)).filter(|c| c.1);
                    made.map(|c| c.0.copy())
                };
                let given = ct_ahead::Given {
                    cur: &cur,
                    limit: &limit_of,
                    before: &before,
                };
                let found = ahead.foresee(look, &mut in_progress, made, rounds, &jobs, given);
                let Some(found) = found else { return false };
                (jobs.iter().zip(found))
                    .map(|(job, (o, slow))| {
                        if slow {
                            foreseen_slow.push(*job);
                        }
                        o
                    })
                    .collect()
            }
            Rounds::Made(ahead) => {
                if !jobs.is_empty() {
                    // Looking up each check in the previous results is only
                    // needed for a logged round, never for a forecast.
                    progress.round(rounds, jobs.len(), || {
                        jobs.iter()
                            .filter_map(|job| (0..fids.len()).find(|&i| fids[i] == job.0 && ats[i] == job.1))
                            .map(|i| outs[i].report.millis as u64)
                            .max()
                            .unwrap_or(0)
                    });
                }
                if let Some(ahead) = ahead {
                    ahead.round_starts(made, &jobs);
                }
                match &opts.spare {
                    Some(pool) => pool.checks(idx.len(), |i| check(i as u32)),
                    None => run_jobs(&idx, opts.jobs, check),
                }
            }
        };
        made += 1;
        // (The deadline that fell on a check of this round leaves the later rounds no time.)
        let fell = fell.load(Relaxed);
        if fell {
            last.fetch_min(made, Relaxed);
        }
        cut |= !sim && results.iter().any(|o| o.is_none());
        let given_up = given_up.into_inner().unwrap_or_else(|e| e.into_inner());
        let not_now = not_now.into_inner().unwrap_or_else(|e| e.into_inner());
        // (What the rounds foreseen go by: the results of this round as it took them.  It
        // went as they go if every check was made and the time of the checks is not over.)
        let found_made = ahead.map_or(0, |ahead| {
            let found: Vec<(Option<&FuncOutcome>, bool)> = (jobs.iter().zip(&results))
                .map(|(job, o)| {
                    let slow = (o.as_ref()).is_some_and(|o| cut_by_clock(&o.report, given_up.contains(job)));
                    (o.as_ref(), slow)
                })
                .collect();
            let plain = found.iter().all(|f| f.0.is_some())
                && not_now.is_empty()
                && given_up.is_empty()
                && !fell
                && !run_deadline_reached(opts);
            ahead.round_ends(&found, plain)
        });
        if !sim {
            // (The time since the last mark is this round's: what its checks took.)
            let found_made = match found_made {
                0 => String::new(),
                n => format!(" ({n} found made, in an earlier round or ahead of this one)"),
            };
            crate::timing::mark(&format!(
                "constant-time checks: round {rounds}, {} to make{before}{found_made}",
                jobs.len()
            ));
        }
        slow.extend(foreseen_slow);
        for (job, o) in jobs.iter().zip(&results).filter(|_| !sim) {
            // (A proof or a difference that the first part found is a whole result.)
            let whole = |o: &FuncOutcome| matches!(o.report.status, Status::Proved | Status::Mismatch(_));
            let mut open = (o.as_ref()).is_none_or(|o| not_now.contains(job) && !whole(o));
            if (o.as_ref()).is_some_and(|o| cut_by_clock(&o.report, given_up.contains(job))) {
                slow.insert(*job);
                let run = fell || run_deadline_reached(opts);
                struck |= run;
                open |= run;
            }
            match open {
                true => unmade.insert(*job),
                false => unmade.remove(job),
            };
        }
        if !sim && let Some(k) = kept.as_deref_mut() {
            // (What the clock cut is kept of the first part only: see `Made`.)
            let ended = ended.into_inner().unwrap_or_else(|e| e.into_inner());
            let made_now = (jobs.iter().zip(&results))
                .filter_map(|(job, o)| Some((*job, (o.as_ref()?.copy(), *ended.get(job)?))))
                .filter(|(_, (_, whole))| *whole || !second)
                .collect();
            k.keep(inputs, made_now);
        }
        // The second run of the fixed point did not get the time to end: the first stands.
        if cut && let Some((o, f, a, u)) = settled.take() {
            (*outs, *fids, *ats, unmade) = (o, f, a, u);
            break;
        }
        for ((fid, at), o) in jobs.into_iter().zip(results) {
            let found = (0..fids.len()).find(|&i| fids[i] == fid && ats[i] == at);
            let mut o = match (o, found) {
                (Some(o), _) => o,
                // (Foreseen: a check that is not made yet leaves what it would replace.)
                (None, _) if sim => continue,
                (None, Some(i)) => {
                    ct_not_rechecked(&mut outs[i]);
                    continue;
                }
                (None, None) => not_started(prog, image, env, fid, at, &with),
            };
            let differs = matches!(o.report.status, Status::Mismatch(_));
            // (The functions the check followed for the round, where it found a difference.)
            let through: Vec<String> = match differs {
                true => (ct_followed(prog, env, &with, fid).iter())
                    .map(|&g| prog.funcs[g as usize].name.to_string())
                    .collect(),
                false => Vec::new(),
            };
            match found {
                // A check cut short by the clock found less than the violation the
                // function's first, complete check found for its own marks: that one stands.
                Some(i)
                    if !matches!(o.report.status, Status::CtViolation(_) | Status::Mismatch(_))
                        && o.report.status.detail().contains("time limit")
                        && own(fid, at).is_some() =>
                {
                    outs[i] = own(fid, at).expect("checked above");
                }
                // A function that differs when it is verified alone for the check, while its
                // verdict is not a difference, or is one the later queue has yet to give (see
                // `private_conventions`): it is not checked on its own.  One that only its
                // translation unit calls is followed from the checks of its callers from now
                // on (`ct_fitted`), and has no claim of its own; a claim it had (its own marks)
                // is not established.
                Some(i) if differs && through.is_empty() && !matches!(outs[i].report.status, Status::Mismatch(_)) => {
                    let later = outs[i].report.not_started();
                    if !later || ct_fitted(image, env, fid) {
                        followed.insert(prog.funcs[fid as usize].name.to_string());
                    }
                    // (`private_conventions` has said so already of the one it proved.  A
                    // violation that an earlier check of it found stands.)
                    let r = &mut outs[i].report;
                    let said = |c: &Outcome| c.claim == "inconclusive" && c.note.starts_with(CT_FITTED);
                    let violation = matches!(r.status, Status::CtViolation(_));
                    if !later && !violation && r.constant_time.as_ref().is_some_and(|c| !said(c)) {
                        let note = ct_fitted_note(&[]);
                        r.constant_time = Some(ct_unchecked(&note));
                        if matches!(r.status, Status::Proved | Status::Bounded(_)) {
                            r.status = Status::Inconclusive(note);
                        }
                    }
                }
                // (One of the later queue, with functions followed: that queue settles it.)
                Some(i) if differs && outs[i].report.not_started() => {}
                Some(i) => {
                    // (With functions followed, a difference where the function's own
                    // verdict is none: one of them is not the source's function as this
                    // one calls it.  The verdict on equivalence stands, and says of that
                    // function what was found; constant time is not established.)
                    if differs && !matches!(outs[i].report.status, Status::Mismatch(_)) {
                        let note = ct_followed_differs(&through);
                        let ct = o.report.constant_time.take().map(|_| ct_unchecked(&note));
                        o = FuncOutcome {
                            report: FuncReport {
                                constant_time: ct,
                                ..outs[i].report.clone()
                            },
                            cov: std::mem::take(&mut outs[i].cov),
                            bytes: std::mem::take(&mut outs[i].bytes),
                        };
                        // (Its constant time not established, the result is not proved
                        // either, as everywhere else a claim is not: see `ct_verdict`.)
                        if o.report.constant_time.is_some()
                            && matches!(o.report.status, Status::Proved | Status::Bounded(_))
                        {
                            o.report.status = Status::Inconclusive(note);
                        }
                    }
                    outs[i] = o;
                }
                // (A function with no result of its own that differs alone: followed too.)
                None if differs && through.is_empty() && ct_fitted(image, env, fid) => {
                    followed.insert(prog.funcs[fid as usize].name.to_string());
                }
                None => {
                    outs.push(o);
                    fids.push(fid);
                    ats.push(at);
                }
            }
        }
    }
    if sim {
        return false;
    }
    // A check that still gave secrets by a call to a function that is followed (the call is
    // not one of the source's calls of it that the check could follow) rests on a function
    // that is not checked: its claim is not established.
    for o in outs.iter_mut() {
        let Some(c) = &mut o.report.constant_time else { continue };
        // (What it gives after an indirect call that is not checked, `later`, is what
        // the pass for those calls settles.)
        let later = c.later.keys().filter(|_| late.is_some());
        let Some(name) = (c.needs.iter().map(|n| &n.0).chain(later)).find(|n| followed.contains(*n)) else {
            continue;
        };
        if matches!(o.report.status, Status::Mismatch(_) | Status::CtViolation(_)) || c.claim == "violation" {
            continue;
        }
        let note = ct_rests_on_fitted(name);
        c.claim = "inconclusive";
        c.note = note.clone();
        if matches!(o.report.status, Status::Proved | Status::Bounded(_)) {
            o.report.status = Status::Inconclusive(note);
        }
    }
    if cut {
        for i in 0..outs.len() {
            if matches!(outs[i].report.status, Status::CtViolation(_)) {
                match own(fids[i], ats[i]) {
                    Some(o) => outs[i] = o,
                    None => ct_unconfirmed(&mut outs[i]),
                }
            }
            // The callees a marked function gives secrets to whatever the later checks
            // find: those its first check names, where no word a callee writes could
            // make them fewer (see `own_violation`).
            let given = (0..first.len())
                .find(|&k| first_fids[k] == fids[i] && first_ats[k] == ats[i])
                .and_then(|k| first[k].report.constant_time.as_ref())
                .filter(|c| spec.is_ct(base(&outs[i].report.name)) && c.wants_written.is_empty())
                .map(|c| c.rests_on.iter().map(|r| r.0.clone()).collect::<BTreeSet<String>>())
                .unwrap_or_default();
            if let Some(c) = &mut outs[i].report.constant_time {
                c.confirmed = Some(given);
            }
        }
    }
    // (Settled with no time left for the checks that their share cut short to be made
    // once more, `whole_again`: their results still name the share.)
    let short =
        out_of_time(made) && (outs.iter()).any(|o| o.report.constant_time.is_some() && super::cut_by_share(&o.report));
    if late.is_none() {
        ct_left_open(prog, outs, fids, ats, &unmade, own);
    }
    // Who each function was checked for.
    let mut callers: HashMap<String, BTreeSet<String>> = HashMap::new();
    loop {
        callers.clear();
        for o in outs.iter() {
            for (n, _) in o.report.constant_time.iter().flat_map(|c| &c.needs) {
                callers.entry(n.clone()).or_default().insert(o.report.name.clone());
            }
        }
        // Cut short, a function that is not marked may be left with a claim made for
        // a caller whose own check no longer stands: it is a claim for no caller.
        let mut dropped = false;
        for o in outs.iter_mut().filter(|_| cut && late.is_none()) {
            let name = base(&o.report.name);
            let claims = (o.report.constant_time.as_ref()).is_some_and(|c| matches!(c.claim, "proved" | "bounded"));
            if claims && !spec.is_ct(name) && !callers.contains_key(name) {
                ct_not_rechecked(o);
                dropped = true;
            }
        }
        if !dropped {
            break;
        }
    }
    let split: BTreeSet<_> = outs
        .iter()
        .filter(|o| o.report.constant_time.as_ref().is_some_and(|c| !c.later.is_empty()))
        .map(|o| o.report.name.clone())
        .collect();
    for o in outs.iter_mut() {
        let base = base(&o.report.name).to_string();
        let marked = spec.is_ct(&base);
        let (Some(ct), Some(by)) = (&mut o.report.constant_time, callers.get(&base)) else {
            continue;
        };
        ct.checked_for = by.iter().cloned().collect();
        let list = ct
            .checked_for
            .iter()
            .map(|n| {
                if split.contains(n) {
                    format!("{n} (before unchecked indirect calls)")
                } else {
                    n.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        // (A check that did not run was asked for by them, and checked nothing for them.)
        let unchecked = ct.claim == "inconclusive" && ct.note.starts_with(CT_NOT_CHECKED);
        ct.note = if unchecked {
            format!("{}, for the secrets of caller {list}", ct.note)
        } else if marked {
            format!("{}, checked for the secrets of caller {list} too", ct.note)
        } else {
            format!("{}, checked for caller {list}", ct.note)
        };
    }
    // (After the callers above: a callee given back here was not checked for the function.)
    if cut {
        ct_established(outs, |i| {
            let k = (0..first.len()).find(|&k| first_fids[k] == fids[i] && first_ats[k] == ats[i])?;
            Some(&first[k])
        });
    }
    cut || struck || short
}

#[cfg(test)]
mod tests {
    #[test]
    fn body_index_accounts_for_all_copies_and_declarations() {
        use super::{CEnv, ct_bodies};
        let src = "unsigned x(unsigned a) { return a; } unsigned y(void) { return 0; } unsigned z(void);";
        let mut p = crate::c::parse_text("bodies.c", src, &Default::default()).unwrap();
        let id = |name: &str| p.funcs.iter().position(|f| &*f.name == name).unwrap();
        let x = id("x");
        let y = id("y");
        let z = id("z");
        let image = Image::from_raw(&[0; 4], 0x1000, "1000 2 t x\n1002 2 t x\n").unwrap();
        p.funcs[y].name = "x".into();
        for (live, other) in [(x, y), (y, x)] {
            let mut env = CEnv::new(&p, &image);
            env.func_addr[live] = Some(0x1000);
            env.func_addr[other] = None;
            assert!(!ct_bodies(&p, &image, &env).contains_key("x"));
            env.copies.insert(0x1002, live as u32);
            assert_eq!(ct_bodies(&p, &image, &env)["x"], p.funcs[live].ty.params.len());
            env.copies.insert(0x1002, other as u32);
            assert!(!ct_bodies(&p, &image, &env).contains_key("x"));
            env.func_addr[other] = Some(0x1002);
            assert!(!ct_bodies(&p, &image, &env).contains_key("x"));
        }
        p.funcs[z].name = "x".into();
        let mut env = CEnv::new(&p, &image);
        env.func_addr[x] = Some(0x1000);
        env.func_addr[y] = None;
        env.copies.insert(0x1002, x as u32);
        assert!(!ct_bodies(&p, &image, &env).contains_key("x"));
    }

    /// Under a run deadline a check of a callee has a share of the time left, a smaller
    /// one after the clock cut it short once; without a deadline nothing changes.
    #[test]
    fn a_check_the_clock_cut_short_gets_less_time_in_later_rounds() {
        use super::check_limit;
        use std::time::Duration;
        let secs = Duration::from_secs;
        for slow in [false, true] {
            assert_eq!(check_limit(None, secs(300), slow), secs(300));
        }
        assert_eq!(check_limit(Some(secs(6400)), secs(300), false), secs(300));
        assert_eq!(check_limit(Some(secs(6400)), secs(1800), false), secs(800));
        assert_eq!(check_limit(Some(secs(6400)), secs(1800), true), secs(100));
        assert_eq!(check_limit(Some(secs(0)), secs(1800), true), secs(0));
    }

    /// A check is slow when the clock cut it short: by the function's own limit, by a share
    /// of the run, or in the middle of the analysis.  One given up for memory is not
    /// (issue #237), whether its result is that of a function given up, which names the time
    /// limit as another limit of the run, or the job says so of a result that reads
    /// otherwise; nor is one that a limit of its own ended.
    #[test]
    fn a_check_given_up_for_memory_is_not_a_slow_one() {
        use super::super::{Status, assembly_report};
        use super::cut_by_clock;
        use crate::timing::{shared_limit, time_limited};
        use std::time::Duration;
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "1000 T helper\n").unwrap();
        let result = |status: Status| assembly_report(&image, "helper", 0x1000, status, &[]).report;
        let own = "time limit; 0 paths proved; induction not-attempted: time limit reached first";
        let share = shared_limit(own, Duration::from_secs(18), Duration::from_secs(1800));
        for cut in [
            Status::Bounded(own.into()),
            Status::Bounded(share),
            Status::Inconclusive(time_limited("the prover gave up", false)),
        ] {
            assert!(cut_by_clock(&result(cut.clone()), false), "{cut:?}");
            assert!(
                !cut_by_clock(&result(cut.clone()), true),
                "given up in its job: {cut:?}"
            );
        }
        let given_up = Status::Bounded(crate::mem::STOPPED.into());
        assert!(given_up.detail().contains("time limit"), "the words a slow check has");
        assert!(crate::timing::of_the_run(given_up.detail()));
        // (Nor is a check given up for the stack, which reads so for the same reason.)
        let stack = crate::stack::Exhausted {
            size: 32 << 20,
            walk: "walking in a test",
        };
        let stack = Status::Inconclusive(stack.detail());
        assert!(crate::timing::of_the_run(stack.detail()), "the words a slow check has");
        for other in [
            given_up,
            stack,
            Status::Bounded("work limit; 3 paths proved".into()),
            Status::Proved,
        ] {
            for job in [false, true] {
                assert!(!cut_by_clock(&result(other.clone()), job), "{other:?}");
            }
        }
    }

    use super::StoreCheckpoint;
    use crate::ct::{Options, Spec};
    use crate::image::Image;
    use crate::sym::{Ctx, Limits};
    use std::sync::Arc;

    #[test]
    fn timing_reports_require_coverage_throughout_the_call_chain() {
        use super::super::{Report, Status, assembly_report};
        use super::{CEnv, ct_callees, ct_unchecked};
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "1000 T helper\n").unwrap();
        let p = crate::c::ast::Program::new();
        let env = CEnv::new(&p, &image);
        for paths in [0, 1] {
            let mut r = Report::default();
            for (name, callee) in [("outer", "caller"), ("caller", "helper"), ("helper", "")] {
                let mut f = assembly_report(&image, name, 0x1000, Status::Proved, &[]).report;
                let mut c = ct_unchecked("constant time");
                if callee.is_empty() {
                    f.paths = paths;
                    f.status = Status::Bounded("work limit".into());
                    c.claim = "bounded";
                    c.note = "constant time on the explored paths only".into();
                } else {
                    c.claim = "proved";
                    c.rests_on.push((callee.into(), String::new()));
                }
                f.constant_time = Some(c);
                r.funcs.push(f);
            }
            ct_callees(&p, &image, &env, &Default::default(), &mut r);
            for f in &r.funcs {
                let c = f.constant_time.as_ref().unwrap();
                assert_eq!(c.claim, if paths == 0 { "inconclusive" } else { "bounded" });
                assert_ne!(c.note, "constant time");
                if f.name == "helper" {
                    assert_eq!(c.note.contains("not checked"), paths == 0);
                    assert!(matches!(f.status, Status::Bounded(_)));
                } else if paths == 0 {
                    assert!(matches!(&f.status, Status::Inconclusive(s) if s.contains(&c.rests_on[0].0)));
                } else {
                    assert!(matches!(f.status, Status::Bounded(_)));
                }
            }
        }
    }

    /// A result that no time is left to check again for its callers' secrets keeps a
    /// violation already found.  Anything else no longer claims constant time, and a
    /// function still waiting for its own check stays so (#181).
    #[test]
    fn a_check_not_started_keeps_violations_and_claims_nothing() {
        use super::super::{NOT_STARTED, Status, assembly_report};
        use super::{CT_NOT_STARTED, ct_not_rechecked, ct_unchecked};
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "1000 T helper\n").unwrap();
        let checked = |status, claim| {
            let mut o = assembly_report(&image, "helper", 0x1000, status, &[(0x1000, 0x1002)]);
            let mut c = ct_unchecked("constant time");
            c.claim = claim;
            c.assumed_clean.push("callee".into());
            o.report.constant_time = Some(c);
            o
        };
        let mut proved = checked(Status::Proved, "proved");
        ct_not_rechecked(&mut proved);
        assert!(matches!(&proved.report.status, Status::Inconclusive(why) if why.starts_with(CT_NOT_STARTED)));
        let c = proved.report.constant_time.as_ref().unwrap();
        assert_eq!((c.claim, c.note.as_str()), ("inconclusive", CT_NOT_STARTED));
        assert!(proved.bytes.is_empty() && c.assumed_clean.is_empty());

        let mut leak = checked(Status::CtViolation("leak".into()), "violation");
        ct_not_rechecked(&mut leak);
        assert_eq!(leak.report.status, Status::CtViolation("leak".into()));
        let c = leak.report.constant_time.as_ref().unwrap();
        assert_eq!((c.claim, c.note.as_str()), ("violation", "constant time"));
        assert!(!leak.bytes.is_empty() && c.assumed_clean.is_empty());

        let mut waiting = checked(Status::Bounded(NOT_STARTED.into()), "proved");
        ct_not_rechecked(&mut waiting);
        assert!(waiting.report.not_started());
        assert_eq!(waiting.report.constant_time.as_ref().unwrap().claim, "inconclusive");
    }

    /// A check that was made is found again by what it is: the function, the copy of it,
    /// and what its round was given.  Another function, another copy, or the same function
    /// in a round given something else, is another check (issue #237).
    #[test]
    fn a_check_made_is_found_only_for_the_same_function_and_the_same_round() {
        use super::super::{Status, assembly_report};
        use super::{Inputs, Made};
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "1000 T helper\n").unwrap();
        let result = |status: Status| assembly_report(&image, "helper", 0x1000, status, &[]);
        let given = |dirty: &[&str], slot: Option<u32>| Inputs {
            dirty: dirty.iter().map(|n| n.to_string()).collect(),
            slots: slot.map(|s| ("helper".to_string(), s)).into_iter().collect(),
            ..Inputs::default()
        };
        let result = |status: Status| (result(status), true);
        let mut made = Made::default();
        assert!(!made.again && made.of(&given(&[], None)).is_none());
        made.keep(given(&["g"], None), [((10, None), result(Status::Proved))].into());
        // (A round that ended no check keeps nothing.)
        made.keep(given(&["g", "h"], None), Default::default());
        assert_eq!(made.rounds.len(), 1);
        let found = made.of(&given(&["g"], None)).expect("the round that was made");
        assert_eq!(found.len(), 1);
        assert_eq!(found[&(10, None)].0.report.status, Status::Proved);
        assert!(!found.contains_key(&(10, Some(0x2000))) && !found.contains_key(&(11, None)));
        for other in [given(&[], None), given(&["g", "h"], None), given(&["g"], Some(4))] {
            assert!(made.of(&other).is_none());
        }
        // The same round made again (the checks that had not ended before): one round still.
        let leak = Status::CtViolation("leak".into());
        made.keep(given(&["g"], None), [((10, Some(0x2000)), result(leak.clone()))].into());
        made.keep(given(&["g"], Some(4)), [((10, None), result(leak.clone()))].into());
        assert_eq!(made.rounds.len(), 2);
        let found = made.of(&given(&["g"], None)).unwrap();
        assert_eq!(found[&(10, None)].0.report.status, Status::Proved);
        assert_eq!(found[&(10, Some(0x2000))].0.report.status, leak);
        let other = made.of(&given(&["g"], Some(4))).unwrap();
        assert_eq!(other[&(10, None)].0.report.status, leak);
    }

    #[test]
    fn only_completed_checks_enter_the_forecast_for_a_resumed_pass() {
        use super::super::{Status, assembly_report};
        use super::{Inputs, Made};
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "1000 T helper\n").unwrap();
        let out = assembly_report(&image, "helper", 0x1000, Status::Proved, &[(0x1000, 0x1002)]);
        let (whole, cut) = ((0, None), (0, Some(0x2000)));
        let mut made = Made::default();
        let inputs = Inputs::default();
        made.keep(
            inputs.clone(),
            [(whole, (out.copy(), true)), (cut, (out, false))].into(),
        );
        let forecast = made.for_forecast();
        let before = forecast.of(&inputs).unwrap();
        assert_eq!(before.len(), 1);
        assert!(before[&whole].0.bytes.is_empty());
        let actual = made.of(&inputs).unwrap();
        for job in [whole, cut] {
            assert_eq!(actual[&job].0.bytes, [0x1000, 0x1001].into());
        }
    }

    /// A check that the clock cut and that is made again in the same run keeps what it had
    /// found where the clock cuts it again sooner, or where it could not start: the result
    /// that explored more stands, as for a function verified once more (issue #237).  A
    /// verdict that the run did not decide always replaces it, and is never replaced by a
    /// result that the run decided: neither by one that the clock cut, whatever it explored,
    /// nor by one given up for memory.
    #[test]
    fn a_check_cut_again_having_explored_less_keeps_its_earlier_result() {
        use super::super::{NOT_STARTED, Status, assembly_report};
        use super::earlier_stands;
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "1000 T helper\n").unwrap();
        let result = |status: Status, paths: usize| {
            let mut r = assembly_report(&image, "helper", 0x1000, status, &[]).report;
            r.paths = paths;
            r
        };
        let cut = |paths: usize| result(Status::Bounded("time limit; some paths proved".into()), paths);
        let given_up = |paths: usize| result(Status::Bounded(crate::mem::STOPPED.into()), paths);
        let waited = result(Status::Bounded(NOT_STARTED.into()), 0);
        assert!(waited.not_started());
        let old = cut(300);
        for less in [cut(299), cut(0), given_up(299), given_up(0)] {
            assert!(earlier_stands(&old, &less));
        }
        for more in [cut(300), cut(1000), given_up(300)] {
            assert!(!earlier_stands(&old, &more));
        }
        assert!(earlier_stands(&old, &waited) && earlier_stands(&cut(0), &waited));
        assert!(!earlier_stands(&cut(0), &cut(0)));
        let verdicts = |paths: usize| {
            let leak = Status::CtViolation("leak".into());
            let differs = Status::Mismatch("differs".into());
            [Status::Proved, leak, differs].map(|s| result(s, paths))
        };
        for paths in [0, 1, 300, 1000] {
            for verdict in verdicts(paths) {
                assert!(!earlier_stands(&old, &verdict), "a verdict stands, with {paths} paths");
                // (One that the clock struck during, kept from the first part.)
                for by_the_run in [cut(0), cut(5000), given_up(5000), waited.clone()] {
                    assert!(earlier_stands(&verdict, &by_the_run));
                }
                assert!(!earlier_stands(&verdict, &verdicts(0)[0]));
            }
        }
    }

    /// The test hook that ends the time of the rounds of checks names the rounds of the
    /// first part and those made again after the other functions, together or each.
    #[test]
    fn the_hook_that_cuts_the_rounds_names_each_time_they_are_made() {
        use super::CutAfter::{Paths, Rounds};
        use super::cut_after;
        for again in [false, true] {
            assert_eq!(cut_after("3", again), Some(Rounds(3)));
            assert_eq!(cut_after("", again), None);
            assert_eq!(cut_after("x", again), None);
            // (On the check of a function, after a number of its paths.)
            assert_eq!(cut_after("h:40", again), Some(Paths("h".into(), 40)));
            assert_eq!(cut_after("h:", again), None);
            assert_eq!(cut_after("h:x", again), None);
        }
        let both = |value: &str| (cut_after(value, false), cut_after(value, true));
        assert_eq!(both("1,2"), (Some(Rounds(1)), Some(Rounds(2))));
        assert_eq!(both("1,"), (Some(Rounds(1)), None));
        assert_eq!(both(",0"), (None, Some(Rounds(0))));
        assert_eq!(
            both("h:40,h:8"),
            (Some(Paths("h".into(), 40)), Some(Paths("h".into(), 8)))
        );
        assert_eq!(both("h:40,0"), (Some(Paths("h".into(), 40)), Some(Rounds(0))));
        assert_eq!(both("2,g:1"), (Some(Rounds(2)), Some(Paths("g".into(), 1))));
    }

    /// The rounds settled, a check that its share of the time left cut short is made once
    /// more with a function's own time limit (issue #237): once, and only a check of
    /// constant time.  One the function's own limit cut, or another limit, is not.
    #[test]
    fn a_check_its_share_cut_short_is_made_again_once_with_the_whole_limit() {
        use super::super::{Status, assembly_report};
        use super::{HashSet, ct_unchecked, whole_again};
        use std::time::Duration;
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "1000 T helper\n").unwrap();
        let (share, own) = (Duration::from_secs(18), Duration::from_secs(1800));
        let cut = crate::timing::shared_limit("time limit; 0 paths proved", share, own);
        let outcome = |detail: &str, checked: bool| {
            let mut o = assembly_report(&image, "helper", 0x1000, Status::Bounded(detail.into()), &[]);
            o.report.constant_time = checked.then(|| ct_unchecked("constant time not checked"));
            o
        };
        let outs = [
            outcome(&cut, true),
            outcome("time limit; 0 paths proved", true),
            outcome(&cut, false),
            outcome("work limit; 3 paths proved", true),
            outcome(&cut, true),
        ];
        let fids = [10, 11, 12, 13, 14];
        let ats = [None, None, None, None, Some(0x2000)];
        let mut slow: HashSet<(u32, Option<u32>)> = [(10, None), (11, None)].into();
        let mut whole = HashSet::new();
        let jobs = whole_again(&outs, &fids, &ats, &mut slow, &mut whole);
        assert_eq!(jobs, [(10, None), (14, Some(0x2000))]);
        // (Made with the whole limit: no longer held to the share of a slow check.)
        assert_eq!(slow, [(11, None)].into());
        assert_eq!(whole, jobs.iter().copied().collect());
        // Cut short again (by the function's limit, or by a share once the clock made it
        // slow): not a third time.
        assert!(whole_again(&outs, &fids, &ats, &mut slow, &mut whole).is_empty());
    }

    /// When the checks of callers and callees did not settle, only the violation a
    /// marked function's own first check found stands, and only if no word a callee
    /// writes could take it back.  Any other is reported as not confirmed (#181).
    #[test]
    fn unsettled_checks_confirm_only_a_marked_function_s_own_violation() {
        use super::super::{Status, assembly_report};
        use super::{CT_UNCONFIRMED, ct_unchecked, ct_unconfirmed, own_violation};
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "1000 T helper\n1000 T other\n").unwrap();
        let prog = crate::c::parse_text("a.c", "void helper(unsigned *p) {}", &Default::default()).unwrap();
        let mut opts = Options::default();
        opts.funcs.push(("helper".into(), vec!["0".into()]));
        let spec = Spec::new(&prog, &image, &[], &opts).unwrap();
        let leak = |name: &str, wants: &[&str]| {
            let mut o = assembly_report(
                &image,
                name,
                0x1000,
                Status::CtViolation("leak".into()),
                &[(0x1000, 0x1002)],
            );
            let mut c = ct_unchecked("not constant time");
            c.claim = "violation";
            c.wants_written = wants.iter().map(|w| w.to_string()).collect();
            o.report.constant_time = Some(c);
            o
        };
        assert!(own_violation(&leak("helper", &[]).report, &spec));
        assert!(own_violation(&leak("helper @ 0x2000", &[]).report, &spec));
        // A local taken as secret until the words `init` writes are known.
        assert!(!own_violation(&leak("helper", &["init"]).report, &spec));
        // Not marked: checked for what a caller's check, perhaps too coarse, gave it.
        assert!(!own_violation(&leak("other", &[]).report, &spec));
        let mut proved = leak("helper", &[]);
        proved.report.status = Status::Proved;
        assert!(!own_violation(&proved.report, &spec));

        let mut o = leak("other", &[]);
        ct_unconfirmed(&mut o);
        assert!(
            matches!(&o.report.status, Status::Inconclusive(why) if why.starts_with(CT_UNCONFIRMED) && why.ends_with("(not confirmed: leak)"))
        );
        let c = o.report.constant_time.as_ref().unwrap();
        assert_eq!((c.claim, c.note.as_str()), ("inconclusive", CT_UNCONFIRMED));
        assert!(c.violation.is_none() && c.violations.is_empty() && o.bytes.is_empty());
    }

    /// Where the checks were cut, a function whose first check gives secrets to a function
    /// with an established violation is a violation whatever became of its own later
    /// check, and so is a caller of it in turn (issue #237).  Only through the callees its
    /// first check is known to give secrets to (`confirmed`), and only by a violation that
    /// stands: one that is not confirmed, or a callee that is constant time, makes nothing
    /// a violation, and no claim comes back with the callee.
    #[test]
    fn a_caller_of_an_established_violation_is_one_whatever_was_cut() {
        use super::super::{FuncOutcome, Report, Status, assembly_report};
        use super::{CEnv, CT_NOT_STARTED, ct_callees, ct_established, ct_not_rechecked, ct_unchecked};
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "1000 T helper\n").unwrap();
        let result = |name: &str, status: Status| assembly_report(&image, name, 0x1000, status, &[(0x1000, 0x1002)]);
        // (The first check of a function: proved, constant time but for what it gives.)
        let checked = |name: &str, gives: &[&str]| {
            let mut o = result(name, Status::Proved);
            let mut c = ct_unchecked("constant time");
            c.claim = "proved";
            c.rests_on = gives.iter().map(|n| (n.to_string(), String::new())).collect();
            c.needs = (gives.iter())
                .map(|n| (n.to_string(), crate::ct::Need::default()))
                .collect();
            o.report.constant_time = Some(c);
            o
        };
        // (Its check was to be made again, and was not; `known`: what its first check is
        // known to give secrets to.)
        let cut = |first: &FuncOutcome, known: &[&str]| {
            let mut o = first.copy();
            ct_not_rechecked(&mut o);
            let c = o.report.constant_time.as_mut().unwrap();
            assert!(c.rests_on.is_empty() && c.needs.is_empty() && o.bytes.is_empty());
            c.confirmed = Some(known.iter().map(|n| n.to_string()).collect());
            o
        };
        let mut leak = result("leak", Status::CtViolation("a branch on the secret".into()));
        let mut c = ct_unchecked("not constant time");
        c.claim = "violation";
        leak.report.constant_time = Some(c);
        let first = [
            leak.copy(),
            checked("gives", &["clean", "leak"]),
            checked("above", &["gives"]),
            checked("unknown", &["leak"]),
            checked("other", &["clean"]),
            checked("clean", &[]),
        ];
        let mut outs = vec![
            leak,
            cut(&first[1], &["clean", "leak"]),
            cut(&first[2], &["gives"]),
            // (A first check that took bytes for secret for want of the words a callee
            // writes: it is not known to give anything.)
            cut(&first[3], &[]),
            cut(&first[4], &["clean"]),
            first[5].copy(),
        ];
        ct_established(&mut outs, |i| first.get(i));
        let gives = |o: &FuncOutcome| -> Vec<String> {
            let c = o.report.constant_time.as_ref().unwrap();
            assert_eq!(c.rests_on.len(), c.needs.len());
            c.rests_on.iter().map(|r| r.0.clone()).collect()
        };
        assert_eq!(gives(&outs[1]), ["leak"]);
        assert_eq!(gives(&outs[2]), ["gives"]);
        assert!(gives(&outs[3]).is_empty() && gives(&outs[4]).is_empty());
        // (The paths the first check proved count again, for these only.)
        assert!(!outs[1].bytes.is_empty() && !outs[2].bytes.is_empty());
        assert!(outs[3].bytes.is_empty() && outs[4].bytes.is_empty());
        for o in &outs[1..5] {
            let c = o.report.constant_time.as_ref().unwrap();
            assert_eq!((c.claim, c.note.as_str()), ("inconclusive", CT_NOT_STARTED));
        }
        let p = crate::c::ast::Program::new();
        let env = CEnv::new(&p, &image);
        let mut report = Report::default();
        report.funcs.extend(outs.into_iter().map(|o| o.report));
        ct_callees(&p, &image, &env, &Default::default(), &mut report);
        let said = |i: usize| {
            (
                report.funcs[i].status.label(),
                report.funcs[i].status.detail().to_string(),
            )
        };
        let leaks = "gives secrets to leak, which is not constant time for the secrets its callers give it: a branch on \
                     the secret";
        assert_eq!(said(1), ("CT-VIOLATION", leaks.to_string()));
        let above =
            format!("gives secrets to gives, which is not constant time for the secrets its callers give it: {leaks}");
        assert_eq!(said(2), ("CT-VIOLATION", above));
        for i in [1, 2] {
            let c = report.funcs[i].constant_time.as_ref().unwrap();
            assert_eq!((c.claim, c.note.as_str()), ("violation", "not constant time"));
            let again = "further violations not checked: no time left under --timeout to check the function again";
            assert_eq!(c.cut_short.as_deref(), Some(again));
        }
        for i in [3, 4] {
            let f = &report.funcs[i];
            assert!(matches!(&f.status, Status::Inconclusive(why) if why.starts_with(CT_NOT_STARTED)));
            let c = f.constant_time.as_ref().unwrap();
            assert_eq!(c.claim, "inconclusive");
            assert!(c.cut_short.is_none() && c.callee_violations.is_empty());
        }
        assert_eq!(report.funcs[5].status, Status::Proved);
        assert_eq!(report.funcs[5].constant_time.as_ref().unwrap().claim, "proved");

        // A violation that the checks did not confirm is not one a caller is a violation
        // by: nothing is given back.
        let mut found = result("leak", Status::CtViolation("a branch on the secret".into()));
        let mut c = ct_unchecked("not constant time");
        c.claim = "violation";
        found.report.constant_time = Some(c);
        super::ct_unconfirmed(&mut found);
        let mut outs = vec![found, cut(&first[1], &["clean", "leak"])];
        ct_established(&mut outs, |i| first.get(i));
        assert!(gives(&outs[1]).is_empty() && outs[1].bytes.is_empty());
    }

    /// What a check that was not made leaves open (issue #237): the functions it may call,
    /// whatever the checks that were made say of them; the functions whose checks took
    /// something of those; and what these call, in turn.  None of them keeps a claim of
    /// constant time, and each says which of the two it is.  A function that is neither
    /// keeps its claim, a violation stands and says that the function was not checked
    /// again, and a check that its share cut short keeps what it says of what it explored.
    /// A violation that may rest on bytes taken for secret for want of the words an open
    /// function writes is not confirmed, unless it is the function's own.  With no check
    /// left open, nothing changes.
    #[test]
    fn a_check_left_open_leaves_no_claim_below_it_or_resting_on_it() {
        use super::super::{FuncOutcome, Status, assembly_report};
        use super::{CT_AGAIN, CT_NOT_STARTED, CT_UNCONFIRMED, Outcome, ct_left_open, ct_unchecked};
        use crate::timing::shared_limit;
        use std::collections::HashSet;
        use std::time::Duration;
        // `cut` calls `below`, which calls `deep`; `took` and `rests` call `below`;
        // `apart` calls `far`; `wants` calls `gets`; `partial` calls nothing.
        let src = "unsigned deep(unsigned a) { return a + 1; }
            unsigned below(unsigned a) { return deep(a) ^ 3; }
            unsigned cut(unsigned a) { return below(a) + 2; }
            unsigned took(unsigned a) { return below(a) * 5; }
            unsigned far(unsigned a) { return a * 7; }
            unsigned apart(unsigned a) { return far(a) + 1; }
            unsigned gets(unsigned a) { return a ^ 9; }
            unsigned wants(unsigned a) { return gets(a) + below(1); }
            unsigned own(unsigned a) { return a + below(2); }
            unsigned partial(unsigned a) { return a >> 1; }";
        let prog = crate::c::parse_text("open.c", src, &Default::default()).unwrap();
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "1000 T helper\n").unwrap();
        let fid = |name: &str| prog.funcs.iter().position(|f| &*f.name == name).unwrap() as u32;
        let result = |name: &str, status: Status| assembly_report(&image, name, 0x1000, status, &[(0x1000, 0x1002)]);
        let checked = |name: &str, change: &dyn Fn(&mut Outcome)| {
            let mut o = result(name, Status::Proved);
            let mut c = ct_unchecked("constant time");
            c.claim = "proved";
            change(&mut c);
            o.report.constant_time = Some(c);
            o
        };
        let leak = |name: &str, change: &dyn Fn(&mut Outcome)| {
            let mut o = result(name, Status::CtViolation("a branch on the secret".into()));
            let mut c = ct_unchecked("not constant time");
            c.claim = "violation";
            change(&mut c);
            o.report.constant_time = Some(c);
            o
        };
        let gives = |c: &mut Outcome, name: &str| {
            c.rests_on.push((name.into(), String::new()));
            c.needs.push((name.into(), crate::ct::Need::default()));
        };
        let names = [
            "cut", "below", "deep", "took", "apart", "far", "wants", "gets", "own", "partial",
        ];
        let fids: Vec<u32> = names.iter().map(|n| fid(n)).collect();
        let ats = vec![None; names.len()];
        let own_time = "time limit; 3 paths proved; induction not-attempted: time limit reached first";
        let share = shared_limit(own_time, Duration::from_secs(18), Duration::from_secs(1800));
        let outs = || -> Vec<FuncOutcome> {
            let mut partial = result("partial", Status::Bounded(share.clone()));
            let mut c = ct_unchecked("constant time on the explored paths only");
            c.claim = "bounded";
            partial.report.constant_time = Some(c);
            vec![
                // (Its check was to be made again, and was not: it kept its violation.)
                leak("cut", &|c| gives(c, "below")),
                // (Constant time for all it was checked for.)
                checked("below", &|c| gives(c, "deep")),
                // (Verified, and given no secret by any check that was made.)
                result("deep", Status::Proved),
                // (Its check took `below` not to leave secrets in memory.)
                checked("took", &|c| c.assumed_clean.push("below".into())),
                checked("apart", &|c| gives(c, "far")),
                checked("far", &|_| ()),
                // (Bytes taken for secret for want of the words `below` writes, and a
                // violation in the function they were given to.)
                checked("wants", &|c| {
                    c.wants_written.push("below".into());
                    gives(c, "gets");
                }),
                leak("gets", &|_| ()),
                leak("own", &|c| c.wants_written.push("below".into())),
                partial,
            ]
        };
        let own = |f: u32, _: Option<u32>| (f == fid("own")).then(|| leak("own", &|_| ()));
        let said = |o: &FuncOutcome| {
            let c = o.report.constant_time.as_ref().unwrap();
            (o.report.status.label(), c.claim, c.note.clone(), c.open)
        };

        // No check left open: nothing changes.
        let mut all = outs();
        ct_left_open(&prog, &mut all, &fids, &ats, &HashSet::new(), own);
        // (But for the check its share cut short, which is one by its own result.)
        for (i, was) in outs().iter().enumerate().filter(|(i, _)| names[*i] != "partial") {
            assert_eq!(all[i].report.status, was.report.status, "{}", names[i]);
            assert_eq!(all[i].bytes, was.bytes, "{}", names[i]);
            if let Some(c) = &all[i].report.constant_time {
                assert_eq!(said(&all[i]), said(was), "{}", names[i]);
                assert!(c.cut_short.is_none() && c.confirmed.is_none(), "{}", names[i]);
            }
        }
        let partial = said(&all[9]);
        assert_eq!((partial.0, partial.1, partial.3), ("BOUNDED", "bounded", true));
        assert!(all[9].report.status.detail().contains(crate::timing::SHARE));

        let mut all = outs();
        let unmade = HashSet::from([(fid("cut"), None)]);
        ct_left_open(&prog, &mut all, &fids, &ats, &unmade, own);
        // The check that was not made: its violation stands, and says what was not checked.
        assert_eq!(
            all[0].report.status,
            Status::CtViolation("a branch on the secret".into())
        );
        let c = all[0].report.constant_time.as_ref().unwrap();
        assert_eq!(
            (c.claim, c.open, c.cut_short.as_deref()),
            ("violation", true, Some(CT_AGAIN))
        );
        // The function it calls: not checked for what its callers give it, whatever the
        // check that was made says, and with what that check gave still on it.
        let not_checked = format!("{CT_NOT_STARTED} for the check with the secrets its callers give it");
        assert_eq!(all[1].report.status, Status::Inconclusive(not_checked));
        assert_eq!(
            said(&all[1]),
            ("INCONCLUSIVE", "inconclusive", CT_NOT_STARTED.into(), true)
        );
        let c = all[1].report.constant_time.as_ref().unwrap();
        assert!(all[1].bytes.is_empty() && c.rests_on.len() == 1 && c.needs.len() == 1);
        // The function below that one has no claim to lose: its caller's result names it.
        assert!(all[2].report.constant_time.is_none() && all[2].report.status == Status::Proved);
        // The function whose check took something of an open one: not established.
        let unsettled = format!("{CT_UNCONFIRMED} (not settled: below)");
        assert_eq!(all[3].report.status, Status::Inconclusive(unsettled));
        assert_eq!(
            said(&all[3]),
            ("INCONCLUSIVE", "inconclusive", CT_UNCONFIRMED.into(), true)
        );
        assert!(all[3].bytes.is_empty());
        // Functions that no open check reaches keep their claims.
        for i in [4, 5] {
            assert_eq!(
                said(&all[i]),
                ("PROVED", "proved", "constant time".into(), false),
                "{}",
                names[i]
            );
            assert!(!all[i].bytes.is_empty());
        }
        // What may rest on bytes taken for secret for want of the words an open function
        // writes: the check itself is not established and gives nothing that is confirmed,
        // the violation of the function it gave them to is not confirmed, and that of a
        // function with one of its own is the one of its own check.
        assert_eq!(said(&all[6]).1, "inconclusive");
        let c = all[6].report.constant_time.as_ref().unwrap();
        assert_eq!(c.confirmed.as_ref().map(|known| known.len()), Some(0));
        assert!(matches!(&all[7].report.status, Status::Inconclusive(why) if why.starts_with(CT_UNCONFIRMED)));
        assert_eq!(
            all[8].report.status,
            Status::CtViolation("a branch on the secret".into())
        );
        let c = all[8].report.constant_time.as_ref().unwrap();
        assert!(c.wants_written.is_empty() && c.open && c.cut_short.as_deref() == Some(CT_AGAIN));
        // The check its share cut short keeps what it says of the paths it explored.
        assert_eq!(said(&all[9]), partial);
        assert!(!all[9].bytes.is_empty());

        // Where the rounds were cut, what a function is known to give is settled before:
        // it is kept, and a violation that was confirmed stays.
        let mut all = outs();
        for o in &mut all {
            if let Some(c) = &mut o.report.constant_time {
                c.confirmed = Some(["deep".to_string()].into());
            }
        }
        ct_left_open(&prog, &mut all, &fids, &ats, &unmade, own);
        for i in [1, 6] {
            let c = all[i].report.constant_time.as_ref().unwrap();
            assert_eq!(c.confirmed.as_ref().map(|known| known.len()), Some(1), "{}", names[i]);
        }
        assert_eq!(
            all[7].report.status,
            Status::CtViolation("a branch on the secret".into())
        );
    }

    #[test]
    fn failed_loop_drops_only_the_trial_stores() {
        let src = "void helper(unsigned *p, unsigned key) { p[10] = key; }";
        let prog = crate::c::parse_text("loop.c", src, &Default::default()).unwrap();
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "1000 T helper\n").unwrap();
        let mut opts = Options::default();
        opts.funcs.push(("helper".into(), vec!["1".into()]));
        let spec = Arc::new(Spec::new(&prog, &image, &[], &opts).unwrap());
        let fid = prog.funcs.iter().position(|f| &*f.name == "helper").unwrap() as u32;
        let mut ctx = Ctx::new(Limits::default());
        let p = ctx.tm.sym("p", 32);
        let key = ctx.tm.sym("key", 32);
        let mut c = spec
            .checker(&mut ctx, &prog, fid, &[p, key], &[vec![p], vec![key]], &[])
            .unwrap();
        let data = ctx.tm.add_const(p, 40);
        let count = ctx.tm.add_const(p, 36);
        let zero = ctx.tm.konst(32, 0);
        let ne = ctx.tm.ne(p, zero);
        ctx.pc.push(ne);
        c.stored(&mut ctx, data, key);
        assert!(c.nonnull_stores.contains(&0));
        ctx.pc.pop();
        let before = StoreCheckpoint::save(&c);
        c.begin_step_from(&mut ctx, &[], None, &Default::default());
        c.stored(&mut ctx, count, key);
        assert_eq!(c.store_masks[&0], Some(0x600));
        assert!(c.nonnull_stores.is_empty());
        c.end_steps(&mut ctx);
        before.restore(&mut c);
        assert_eq!(c.store_masks[&0], Some(0x400));
        assert_eq!(c.dirty_extents[&0], Some(0x400));
        assert!(c.nonnull_stores.contains(&0));
        // A write to the same counter from an actual path must survive.
        // Checking p + 36 says nothing about p itself. A guarded
        // store seen again afterwards cannot restore the guard.
        ctx.pc.push(ctx.tm.ne(count, zero));
        c.stored(&mut ctx, count, key);
        assert_eq!(c.store_masks[&0], Some(0x600));
        assert!(c.nonnull_stores.is_empty());
        ctx.pc.push(ne);
        c.stored(&mut ctx, data, key);
        assert!(c.nonnull_stores.is_empty());
    }

    /// The result of a marked function with no code of its own, for the source `text`
    /// (`inner` is that function; the others have code, each a `bx lr` under its name):
    /// what `ct_without_code` says of it.
    fn without_code(text: &str, with_code: &[&str]) -> String {
        use super::super::{CEnv, Options as Run};
        let symbols: String = (with_code.iter().enumerate())
            .map(|(i, name)| format!("{:x} T {name}\n", 0x1000 + 2 * i))
            .collect();
        let code: Vec<u8> = with_code.iter().flat_map(|_| [0x70, 0x47]).collect();
        let image = Image::from_raw(&code, 0x1000, &symbols).unwrap();
        let prog = crate::c::parse_text("a.c", text, &Default::default()).unwrap();
        let mut env = CEnv::new(&prog, &image);
        env.callers = crate::c::callers::callers_except(&prog, &vec![false; prog.funcs.len()]);
        let spec = Spec::new(&prog, &image, &[], &Options::default()).expect("a function is marked");
        let opts = Run {
            ct_spec: Some(std::sync::Arc::new(spec)),
            ..Run::default()
        };
        let found = super::ct_without_code(&prog, &image, &env, &opts, &[], &[]);
        let [r] = &found[..] else {
            panic!("{} results", found.len())
        };
        assert_eq!(r.name, "inner");
        assert_eq!((r.addr, r.size, r.paths), (0, 0, 0));
        let c = r.constant_time.as_ref().expect("a claim");
        assert_eq!(c.claim, "inconclusive");
        assert_eq!(r.status.detail(), c.note);
        c.note.clone()
    }

    const CT: &str = "__attribute__((cverif_constant_time))";
    const SECRET: &str = "__attribute__((cverif_secret))";

    /// Where the code of a marked function is inside its callers, the check of a caller is
    /// a check of that code for the function's own marks only where the caller is marked
    /// itself and passes, for each parameter the function marks, a parameter of its own
    /// marked the same way that it does nothing else with than read it.  Anything else (a
    /// caller that is not marked, another value, the same parameter after the caller wrote
    /// it, a value where the memory is marked) is said not to be one: the claim is open.
    #[test]
    fn the_marks_of_a_function_without_code_are_applied_where_a_caller_passes_its_own_secrets() {
        let inner = format!("{CT} static unsigned inner({SECRET} unsigned s, unsigned p) {{ return s ^ p; }}");
        let applied = "; the checks of top are checks of its code for its marks (";
        let nowhere = "; nothing checks its code for its own marks there (";
        let top = |params: &str, body: &str| format!("{inner}\n{CT} unsigned top({params}) {{ {body} }}");
        let says = |params: &str, body: &str| without_code(&top(params, body), &["top"]);
        let secret = format!("{SECRET} unsigned k, unsigned a");
        // Its own secret, as it got it (also through a conversion).
        assert!(says(&secret, "return inner(k, a) + 1;").contains(applied));
        assert!(says(&secret, "return inner((unsigned char)k, a);").contains(applied));
        assert!(says(&secret, "return inner(k, 1) + inner(k, a + 2);").contains(applied));
        // Another value: a parameter it does not mark, something computed, a constant.
        assert!(says(&secret, "return inner(a, k);").contains(nowhere));
        assert!(says(&secret, "return inner(k + 1, a);").contains(nowhere));
        assert!(says(&secret, "return inner(k ^ a, a);").contains(nowhere));
        assert!(says(&secret, "return inner(7, a);").contains(nowhere));
        // One call of several that passes something else.
        assert!(says(&secret, "return inner(k, a) + inner(a, a);").contains(nowhere));
        // Its secret parameter, which it wrote first, or whose address it took.
        assert!(says(&secret, "k = a; return inner(k, a);").contains(nowhere));
        assert!(says(&secret, "k += 1; return inner(k, a);").contains(nowhere));
        assert!(says(&secret, "unsigned *q = &k; *q = a; return inner(k, a);").contains(nowhere));
        // A caller that marks nothing, and one that is not marked at all.
        assert!(says("unsigned k, unsigned a", "return inner(k, a);").contains(nowhere));
        let plain = format!("{inner}\nunsigned top(unsigned k, unsigned a) {{ return inner(k, a); }}");
        assert!(without_code(&plain, &["top"]).contains(nowhere));
        // The memory a pointer points to is not its value, and the other way round.
        let deref = format!("{CT} static unsigned inner(const unsigned char *{SECRET} s) {{ return s[0]; }}");
        let over = |params: &str, arg: &str| {
            let text = format!("{deref}\n{CT} unsigned top({params}) {{ return inner({arg}); }}");
            without_code(&text, &["top"])
        };
        let pointer = format!("const unsigned char *{SECRET} key, const unsigned char *pub");
        assert!(over(&pointer, "key").contains(applied));
        assert!(over(&pointer, "pub").contains(nowhere));
        assert!(over(&pointer, "key + 1").contains(nowhere));
        assert!(over(&format!("{SECRET} unsigned v"), "(const unsigned char *)v").contains(nowhere));
    }

    /// The callers named are the functions with code that hold the function's: those that
    /// call it, and those that call a function with no code that does.  Each is said to
    /// apply the marks or not; one that reaches the function through another without code
    /// does not.
    #[test]
    fn the_callers_that_hold_the_code_of_a_marked_function_are_named() {
        let text = format!(
            "{CT} static unsigned inner({SECRET} unsigned s) {{ return s * 3; }}\n\
             static unsigned mid(unsigned s) {{ return inner(s) + 1; }}\n\
             {CT} unsigned far({SECRET} unsigned k) {{ return mid(k); }}\n\
             {CT} unsigned near({SECRET} unsigned k) {{ return inner(k); }}\n\
             unsigned apart(unsigned k) {{ return k; }}"
        );
        let note = without_code(&text, &["far", "near", "apart"]);
        assert_eq!(
            note,
            "constant time not checked: the function has no code of its own in the image (inlined into its \
             callers: far, near); the checks of near are checks of its code for its marks (marked constant time, \
             each call passing for what it marks secret a parameter of the caller marked so), and nothing checks \
             its code for them in far"
        );
        // Every caller applies them.
        let text = format!(
            "{CT} static unsigned inner({SECRET} unsigned s) {{ return s * 3; }}\n\
             {CT} unsigned near({SECRET} unsigned k) {{ return inner(k); }}"
        );
        assert_eq!(
            without_code(&text, &["near"]),
            "constant time not checked: the function has no code of its own in the image (inlined into its \
             callers: near); the checks of near are checks of its code for its marks (marked constant time, each \
             call passing for what it marks secret a parameter of the caller marked so)"
        );
        // Nothing with code calls it.
        let text = format!(
            "{CT} static unsigned inner({SECRET} unsigned s) {{ return s * 3; }}\nunsigned apart(void) {{ return 1; }}"
        );
        assert_eq!(
            without_code(&text, &["apart"]),
            "constant time not checked: the function has no code in the image (no function with code calls it)"
        );
    }
}
