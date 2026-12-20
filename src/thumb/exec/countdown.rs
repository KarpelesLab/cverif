//! Register-only countdowns in size-optimized Thumb code, including
//! Rust's zip().nth_back(n). Execute one trip, skip complete trips in
//! closed form, then execute the last iteration normally. Its first
//! comparison overwrites the flags before they can be observed.

use super::{Ctx, Image, Machine, R, Reg};

impl Machine {
    pub(super) fn countdown(&mut self, ctx: &mut Ctx, image: &Image, head: u32) -> R<()> {
        if self.ct.is_some()
            || self.remap.is_some()
            || self.sampling
            || self.asm_text
            || self.itstate != 0
            || !self.blocks.is_empty()
            || !self.cuts.is_empty()
            || self.halt_back.is_some()
            || self.watch_back.is_some()
            || !self.need.is_empty()
            || self.dyn_end
            || self.visits.is_some()
            || self.stops.is_some()
            || self.join.is_some()
        {
            return Ok(());
        }
        let n = self.pc - head + 2;
        let words = n as usize / 2;
        if self.covered.len() < words
            || !self
                .covered
                .iter()
                .rev()
                .take(words)
                .copied()
                .eq((0..words).map(|i| (self.pc - 2 * i as u32, 2)))
        {
            return Ok(());
        }
        // The bytes must come from the same segment as every fetch,
        // including in images with overlapping loads.
        if !image
            .code_span(head)
            .is_some_and(|(_, hi)| u64::from(head) + u64::from(n) <= hi)
        {
            return Ok(());
        }
        let Some(bytes) = image.read_const(head, n) else {
            return Ok(());
        };
        let half = |i: usize| u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]);
        match words {
            5 => self.counter(ctx, std::array::from_fn(half)),
            9 => self.pointers(ctx, std::array::from_fn(half))?,
            _ => {}
        }
        Ok(())
    }

    /// ```text
    /// cmp a, r; beq done; subs r, #1; cmp b, r; bne head
    /// ```
    ///
    /// From the head, the first exit can be taken after r-a more full
    /// trips. The second is reached from a head with r=b+1, after
    /// r-(b+1) trips. Both distances are unsigned modulo 2^32. In
    /// particular r=b at the head needs a full wrap to exit below.
    /// Only r and the flags change. Execute the final iteration normally
    /// so the first test wins ties and both exits set the exact flags.
    fn counter(&mut self, ctx: &mut Ctx, [top, exit, sub, bottom, back]: [u16; 5]) {
        // CMP T1, BEQ T1, SUBS immediate T2, CMP T1, BNE T1 to head.
        if sub & 0xf8ff != 0x3801 || !(0xd002..=0xd07f).contains(&exit) || back != 0xd1fa {
            return;
        }
        let r = ((sub >> 8) & 7) as u8;
        let cmp = |op: u16| {
            let other = (op & 7) as u8;
            (op & !7 == (0x4280 | (u16::from(r) << 3)) && other != r).then_some(other)
        };
        let (Some(a), Some(b)) = (cmp(top), cmp(bottom)) else {
            return;
        };
        let current = self.reg(ctx, r);
        let a = self.reg(ctx, a);
        let b = self.reg(ctx, b);
        let one = ctx.tm.konst(32, 1);
        let last = ctx.tm.add(b, one);
        let first = ctx.tm.sub(current, a);
        let second = ctx.tm.sub(current, last);
        let before = ctx.tm.ule(first, second);
        self.put(r, ctx.tm.ite(before, a, last));
    }

    /// The Thumb-1 variant also walks two addresses backwards.
    ///
    /// ```text
    /// cmp n, #0; beq done
    /// subs i, i, #4; adds t, b, i
    /// subs n, n, #1; subs x, x, #4; subs y, y, #4
    /// cmp t, #0; bne head
    /// ```
    ///
    /// The second test fires on the first trip starting at b+i == 4.
    /// If b+i is unaligned, stepping by four will never reach it.
    fn pointers(&mut self, ctx: &mut Ctx, [top, exit, di, add, dn, dx, dy, bottom, back]: [u16; 9]) -> R<()> {
        let n = ((top >> 8) & 7) as Reg;
        let t = (add & 7) as Reg;
        let b = ((add >> 3) & 7) as Reg;
        let i = ((add >> 6) & 7) as Reg;
        let x = (dx & 7) as Reg;
        let y = (dy & 7) as Reg;
        let sub = |reg: Reg, imm: u16| 0x1e00 | (imm << 6) | (u16::from(reg) * 9);
        let distinct = [n, i, b, t, x, y].into_iter().fold(0u16, |set, r| set | (1 << r));
        if distinct.count_ones() != 6
            || top & 0xf8ff != 0x2800
            || !(0xd006..=0xd07f).contains(&exit)
            || di != sub(i, 4)
            || add & 0xfe00 != 0x1800
            || dn != sub(n, 1)
            || dx != sub(x, 4)
            || dy != sub(y, 4)
            || bottom != (0x2800 | (u16::from(t) << 8))
            || back != 0xd1f6
        {
            return Ok(());
        }
        let count = self.reg(ctx, n);
        let base = self.reg(ctx, b);
        let index = self.reg(ctx, i);
        let tm = &mut ctx.tm;
        let sum = tm.add(base, index);
        let zero = tm.konst(32, 0);
        let low = tm.konst(32, 3);
        let bits = tm.and(sum, low);
        let aligned = tm.eq(bits, zero);
        let four = tm.konst(32, 4);
        let distance = tm.sub(sum, four);
        let two = tm.konst(32, 2);
        let until_bottom = tm.lshr(distance, two);
        let earlier = tm.ult(until_bottom, count);
        let use_bottom = tm.and(aligned, earlier);
        // Split by exit so that subsequent loads see a simple address
        // on each path, free of conditionals in the pointer offset.
        let trips = if ctx.branch(use_bottom)? { until_bottom } else { count };
        let tm = &mut ctx.tm;
        let bytes = tm.shl(trips, two);
        self.put(n, tm.sub(count, trips));
        for r in [i, x, y] {
            self.put(r, tm.sub(self.regs[r as usize], bytes));
        }
        // The top exit can observe the temporary from the preceding
        // trip. With no skipped trips the register is unchanged.
        let unchanged = tm.eq(trips, zero);
        let last = tm.sub(sum, bytes);
        self.put(t, tm.ite(unchanged, self.regs[t as usize], last));
        Ok(())
    }
}
