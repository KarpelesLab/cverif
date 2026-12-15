//! Bound the stores of a linked integer leaf independently of its timing (#74).
//! Only used after the call has failed its constant-time obligation. A bound
//! says neither that a byte was initialized nor that any operation took fixed time.

use super::{Callee, Ctx, Event, Exit, Image, Job, Limits, Machine, T, code_at};
use crate::ct::{Checker, Dest};
use crate::thumb::decode::{Op, decode};

/// A prefix at r0 covering every possible store outside the leaf's own frame.
/// Require the entire prefix to fit the caller's object. An assembly access is
/// not subject to C's requirement to stay within the object passed to it.
pub(super) fn extent(ctx: &mut Ctx, job: &Job, ct: &mut Checker, ev: &Event, addr: u32, dest: T) -> Option<T> {
    if ct.declares_public() || !ev.arg_masks.is_empty() || job.env.veneers.contains_key(&addr) {
        return None;
    }
    let n = (*job
        .leaf_writes
        .borrow_mut()
        .entry(addr)
        .or_insert_with(|| prove(job.image, job.mmio, addr, job.certify)))?;
    let fits = |ctx: &mut Ctx, ptr, base, size: u32| {
        ctx.tm
            .const_diff(ptr, base)
            .is_some_and(|d| d <= u64::from(size) && d + u64::from(n) <= u64::from(size))
    };
    match ct.dest_kind(ctx, dest) {
        Dest::Frame => {
            // match_call has compared the source address with the machine
            // address in the frame. Only the source object has a known size.
            let src = ev.args.first()?.0;
            if ctx.tm.width(src) != 32
                || !ev
                    .escaped
                    .iter()
                    .any(|o| o.dynamic.is_none() && fits(ctx, src, o.base, o.size))
            {
                return None;
            }
        }
        Dest::Param(i) => {
            let ty = *job.prog.funcs[job.fid as usize].ty.params.get(i)?;
            let size = job.prog.size_of(job.prog.pointee(ty)?)?;
            if !fits(ctx, dest, *job.args.get(i)?, size) {
                return None;
            }
        }
        _ => return None,
    }
    Some(ctx.tm.konst(32, u64::from(n)))
}

fn prove(image: &Image, mmio: &[(u32, u32)], addr: u32, certify: bool) -> Option<u32> {
    let sym = image.func_at(addr)?;
    if !code_at(image, addr) || image.meta.weak_funcs.contains(&sym.name) || !(2..=4096).contains(&sym.size) {
        return None;
    }
    let end = addr.checked_add(sym.size)?;
    // Restrict the proof to straight-line integer code with ordinary memory
    // operations. In particular no calls, exclusive monitor or system state.
    let mut pc = addr;
    while pc < end {
        let insn = decode(image.read(pc, (end - pc).min(4))?, pc, false)?;
        match insn.op {
            Op::Dp { .. }
            | Op::Movt { .. }
            | Op::ShiftReg { .. }
            | Op::Mul { .. }
            | Op::Mla { .. }
            | Op::MulLong { .. }
            | Op::Bfx { .. }
            | Op::Load { .. }
            | Op::Store { .. }
            | Op::LoadDual { .. }
            | Op::StoreDual { .. }
            | Op::LoadMulti { .. }
            | Op::StoreMulti { .. }
            | Op::Bx { rm: 14 }
            | Op::Nop => {}
            _ => return None,
        }
        pc += u32::from(insn.len);
    }

    let _prof = crate::workprof::begin();
    let mut ctx = Ctx::new(Limits {
        strict_stack: true,
        max_depth: 8,
        max_steps: 1024,
        ..Limits::default()
    });
    if certify {
        ctx.prover = crate::bv::Prover::configured(false, true);
    }
    ctx.set_budget(20_000, ctx.max_terms, None);
    let mut regs = std::array::from_fn(|i| ctx.named_sym(&format!("r{i}"), 32));
    regs[13] = ctx.private_base("SP0");
    regs[15] = ctx.tm.konst(32, 0);
    let mut bound = 0;
    for _ in 0..8 {
        ctx.restart(&[]);
        let mut m = Machine::new(&mut ctx, addr, regs);
        m.mmio = mmio.to_vec();
        m.set_profile(image);
        let fp = m.fregs;
        let exit = m
            .run(&mut ctx, image, regs[14], &|_| Callee::External(String::new()))
            .ok()?;
        if m.mem.epoch != 0 || m.mem.stores != m.mem.world.len() as u64 {
            return None;
        }
        match exit {
            Exit::Return if m.regs[13] == regs[13] && m.regs[4..12] == regs[4..12] && m.fregs == fp => {
                let mut pc = addr;
                for &(at, len) in &m.covered {
                    if pc != at {
                        return None;
                    }
                    pc = pc.checked_add(u32::from(len))?;
                }
                if pc != end {
                    return None;
                }
                for w in &m.mem.world {
                    if w.guard.is_some() || w.havoc.is_some() {
                        return None;
                    }
                    let off = u32::try_from(ctx.tm.const_diff(w.addr, regs[0])?).ok()?;
                    bound = bound.max(off.checked_add(u32::from(w.size))?);
                }
            }
            // No argument alignment precondition. The executor checks
            // alignment before the first transfer. Reject even that trap
            // if an earlier instruction has already changed world memory.
            Exit::Trap if m.align_trap.is_some() && m.mem.world.is_empty() => {}
            _ => return None,
        }
        if !ctx.next_path() {
            return (bound > 0).then_some(bound);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(words: &[u16]) -> Option<u32> {
        let bytes = words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>();
        let mut image = Image::from_raw(&bytes, 0x1000, &format!("00001000 {:08x} T leaf", bytes.len())).unwrap();
        image.profile = image.profile.declared(Some("cortex-m33"), None).unwrap();
        prove(&image, &[], 0x1000, true)
    }

    #[test]
    fn writes_through_the_first_argument() {
        assert_eq!(run(&[0x6002, 0x4770]), Some(4)); // str r2, [r0]
        assert_eq!(run(&[0x6042, 0x4770]), Some(8)); // str r2, [r0, #4]
        assert_eq!(run(&[0xb510, 0xc006, 0xbd10]), Some(8)); // push, stmia r0!, pop
        assert_eq!(run(&[0x7002, 0xc006, 0x4770]), None); // strb before a faulting stmia
        assert_eq!(run(&[0x600a, 0x4770]), None); // str r2, [r1]
        assert_eq!(run(&[0x6002, 0x600a, 0x4770]), None);
        assert_eq!(run(&[0x6002, 0x9200, 0x4770]), None); // caller's stack
        assert_eq!(run(&[0x6002, 0x2400, 0x4770]), None); // clobbered r4
        assert_eq!(run(&[0x6002, 0x4770, 0x600a]), None); // early return
        assert_eq!(run(&[0x6002, 0xde00]), None); // undefined instruction
        assert_eq!(run(&[0x6002, 0x4798, 0x4770]), None); // blx r3
    }
}
