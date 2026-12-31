//! Memory effects of Rust's slice methods on scalar elements. Both the
//! receiver and each argument have already been evaluated in source order.

use super::*;

// Maximum number of elements to enumerate for a dynamic slice length.
const MAX_DYNAMIC_ELEMENTS: u64 = 16;

fn byte_count(ctx: &mut Ctx, count: T, stride: u32) -> R<u32> {
    inline_bytes(ctx, count, stride)?
        .ok_or_else(|| Stop::Unsupported("Rust slice operation requires a small bounded length".into()))
}

// For a copied slice iterator, keep examining short extensions even
// if another path may append more than we can enumerate.
fn deque_bytes(ctx: &mut Ctx, n: T) -> R<u32> {
    if let Some(count) = inline_bytes(ctx, n, 1)? {
        return Ok(count);
    }
    let limit = ctx.tm.konst(32, MAX_DYNAMIC_ELEMENTS);
    let short = ctx.tm.ule(n, limit);
    if !ctx.branch(short)? {
        return Err(Stop::Truncated(format!(
            "Rust VecDeque extension beyond the {MAX_DYNAMIC_ELEMENTS}-byte enumeration limit"
        )));
    }
    byte_count(ctx, n, 1)
}

fn inline_bytes(ctx: &mut Ctx, count: T, stride: u32) -> R<Option<u32>> {
    let count = ctx.settle(count)?;
    let limit = MAX_MEM_INLINE / u64::from(stride);
    if let Some(n) = ctx.unique_value(count).filter(|&n| n <= limit) {
        return Ok(Some(n as u32 * stride));
    }

    // For a short dynamic range, explore each feasible size. Prove the
    // outer limit before splitting paths, so no length is silently lost.
    let (mut lo, mut hi) = (0u64, limit.min(MAX_DYNAMIC_ELEMENTS));
    let upper = ctx.tm.konst(32, hi);
    let bounded = ctx.tm.ule(count, upper);
    if !ctx.implied(bounded) {
        return Ok(None);
    }
    while lo < hi {
        let mid = (lo + hi) / 2;
        let k = ctx.tm.konst(32, mid);
        let lower = ctx.tm.ule(count, k);
        ctx.fork_kind = 4;
        if ctx.branch(lower)? {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    Ok(Some(lo as u32 * stride))
}

fn offset(ctx: &mut Ctx, addr: T, index: T, stride: u32) -> T {
    let bytes = ctx.tm.scale(index, u64::from(stride));
    ctx.tm.add(addr, bytes)
}

impl CExec<'_> {
    /// External Rust references are non-null even for empty slices.
    /// The one-past address must stay representable, so a valid suffix
    /// can never acquire the null encoding of a missing reference.
    pub(super) fn assume_slice_input(&mut self, ctx: &mut Ctx, view: T, stride: u32, optional: bool) -> R<()> {
        let data = self.read(ctx, view, 4);
        let addr = ctx.tm.add_const(view, 4);
        let len = self.read(ctx, addr, 4);
        let limit = ctx.tm.konst(32, u64::from(i32::MAX as u32 / stride) + 1);
        let fits = ctx.tm.ult(len, limit);
        let nonnull = ctx.tm.nonzero(data);
        let bytes = ctx.tm.scale(len, stride.into());
        let end = ctx.tm.add(data, bytes);
        let nowrap = ctx.tm.ule(data, end);
        if optional {
            // With no payload the length word is completely unspecified.
            let absent = ctx.tm.not(nonnull);
            let valid = ctx.tm.and(fits, nowrap);
            let valid = ctx.tm.or(absent, valid);
            return ctx.assume(valid);
        }
        ctx.assume(fits)?;
        ctx.assume(nonnull)?;
        ctx.assume(nowrap)
    }

    /// An explicit mutable borrow is exclusive on entry. Check record
    /// references of the same type and fixed numeric arrays separately
    /// from primitive slices. Arrays can have different byte lengths.
    /// For slices, entry checks already bound each end, and either empty
    /// range may start anywhere inside the other one.
    pub(super) fn assume_input_borrows(
        &mut self,
        ctx: &mut Ctx,
        locals: &[T],
        params: &[TypeId],
        borrows: &[(usize, bool)],
    ) -> R<()> {
        let mut spans: Vec<(T, T, T, bool)> = Vec::new();
        let mut records = Vec::new();
        for &(index, mutable) in borrows {
            let Some(&ty) = params.get(index) else {
                return Err(Stop::Unsupported("inconsistent Rust borrow parameter".into()));
            };
            let view = locals[index];
            let start = self.read(ctx, view, 4);
            if let Some(size) = crate::rust::borrow_size(self.prog(), ty) {
                for &(other_ty, other, other_size, exclusive) in &records {
                    if size == 0 || other_size == 0 || !(mutable || exclusive) {
                        continue;
                    }
                    if ty == other_ty {
                        ctx.rust.record_disjoint = true;
                    } else if crate::rust::numeric_array_borrow(self.prog(), ty)
                        && crate::rust::numeric_array_borrow(self.prog(), other_ty)
                    {
                        ctx.rust.array_disjoint = true;
                    } else {
                        continue;
                    }
                    self.assume_disjoint(ctx, start, size, other, other_size)?;
                }
                records.push((ty, start, size, mutable));
                continue;
            }
            let Some(stride) = crate::rust::slice_stride(self.prog(), ty) else {
                return Err(Stop::Unsupported("inconsistent Rust slice parameter".into()));
            };
            let address = ctx.tm.add_const(view, 4);
            let len = self.read(ctx, address, 4);
            let end = offset(ctx, start, len, stride);
            let zero = ctx.tm.konst(32, 0);
            let empty = ctx.tm.eq(len, zero);
            for &(other, limit, other_empty, exclusive) in &spans {
                if !mutable && !exclusive {
                    continue;
                }
                let before = ctx.tm.ule(end, other);
                let after = ctx.tm.ule(limit, start);
                let separate = ctx.tm.or(before, after);
                let either_empty = ctx.tm.or(empty, other_empty);
                let valid = ctx.tm.or(separate, either_empty);
                ctx.assume(valid)?;
                // Expose the first-byte consequence directly for address
                // comparisons and loads after stores through the other slice.
                let same = ctx.tm.eq(start, other);
                let distinct = ctx.tm.not(same);
                let different_or_empty = ctx.tm.or(distinct, either_empty);
                ctx.assume(different_or_empty)?;
                ctx.rust.slice_disjoint = true;
            }
            spans.push((start, end, empty, mutable));
        }
        Ok(())
    }

    /// Convert the private logical tag to the ABI's nullable pointer.
    pub(crate) fn borrow_result_word(&mut self, ctx: &mut Ctx, view: T, offset: u64, set: bool) -> (T, T) {
        let data = self.read(ctx, view, 4);
        let addr = ctx.tm.add_const(view, offset);
        let tag = self.read(ctx, addr, 1);
        let flag = ctx.tm.nonzero(tag);
        let active = if set { flag } else { ctx.tm.not(flag) };
        let null = ctx.tm.konst(32, 0);
        (ctx.tm.ite(active, data, null), active)
    }

    /// A missing slice has no observable length.
    pub(crate) fn slice_result_words(&mut self, ctx: &mut Ctx, view: T, ty: TypeId) -> (T, T, Option<T>) {
        let address = ctx.tm.add_const(view, 4);
        let len = self.read(ctx, address, 4);
        let Some((_, set)) = crate::rust::tagged::slice_variant(self.prog(), ty) else {
            return (self.read(ctx, view, 4), len, None);
        };
        let (data, active) = self.borrow_result_word(ctx, view, 8, set);
        (data, len, Some(active))
    }

    /// A returned reference may point into a caller's array. The callee's
    /// own local array dies on return, even if it was passed by value.
    pub(super) fn check_borrow_return(&mut self, ctx: &mut Ctx, e: &Expr, data: T, active: Option<T>) -> R<()> {
        let frame = self.frames.last().expect("an activation");
        if ctx.address_bases(data).into_iter().any(|base| {
            frame.locals.contains(&base) || self.local_shapes.contains_key(&base) && !self.objs.contains_key(&base)
        }) {
            return self.unsupported("returned Rust borrow refers to expired local storage", e);
        }
        if let Some(live) = active {
            let nonnull = ctx.tm.nonzero(data);
            let represented = ctx.tm.eq(nonnull, live);
            if !ctx.implied(represented) {
                return self.unsupported("active Rust borrow variant may have a null pointer", e);
            }
        }
        Ok(())
    }

    pub(super) fn check_slice_return(&mut self, ctx: &mut Ctx, e: &Expr, view: T, ty: TypeId, max: u32) -> R<()> {
        let (data, len, active) = self.slice_result_words(ctx, view, ty);
        self.check_borrow_return(ctx, e, data, active)?;
        // A view passed back to the caller of an inlined helper is
        // still local. Carry the full length through the caller, without
        // assuming any bound, just as for a view it constructed itself.
        // Only a result leaving the verified function crosses the ABI.
        if self.frames.len() > 1 {
            return Ok(());
        }
        let limit = ctx.tm.konst(32, u64::from(max));
        let mut fits = ctx.tm.ule(len, limit);
        if let Some(live) = active {
            let absent = ctx.tm.not(live);
            fits = ctx.tm.or(absent, fits);
        }
        if !ctx.implied(fits) {
            return self.unsupported("returned Rust slice may exceed isize::MAX bytes", e);
        }
        Ok(())
    }

    pub(super) fn rust_deque_extend(&mut self, ctx: &mut Ctx, args: &[Expr], vals: &[(T, bool)]) -> R<()> {
        let &[
            (src, _),
            (n, _),
            (header, _),
            (len_addr, _),
            (cap, _),
            (head, _),
            (base, _),
            (len, _),
        ] = vals
        else {
            return Err(Stop::Unsupported("invalid VecDeque extension".into()));
        };
        let p = self.prog();
        let Some(header_size) = p.pointee(args[2].ty).and_then(|ty| p.size_of(ty)) else {
            return Err(Stop::Unsupported("unknown VecDeque descriptor size".into()));
        };
        // A shared input stays readable throughout this call. A local
        // slice made from raw memory need not carry that obligation.
        let input = BorrowedBytes::Slice(src, n);
        if !self.frames.last().is_some_and(|f| f.borrowed_bytes.contains(&input)) {
            return Err(Stop::Unsupported(
                "Rust VecDeque extension requires a shared byte slice parameter".into(),
            ));
        }
        ctx.rust.deque_extend = true;
        let fits = ctx.tm.ule(len, cap);
        ctx.assume(fits)?;
        let zero = ctx.tm.konst(32, 0);
        let empty = ctx.tm.eq(cap, zero);
        let head_zero = ctx.tm.eq(head, zero);
        let no_storage = ctx.tm.and(empty, head_zero);
        let inside = ctx.tm.ult(head, cap);
        let valid = ctx.tm.or(no_storage, inside);
        ctx.assume(valid)?;
        let spare = ctx.tm.sub(cap, len);
        let room = ctx.tm.ule(n, spare);
        if !ctx.branch(room)? {
            return Err(Stop::Truncated(
                "Rust VecDeque growth (insufficient spare capacity)".into(),
            ));
        }
        let count = deque_bytes(ctx, n)?;
        if count == 0 {
            return Ok(());
        }
        self.range_in_object(ctx, src, n)?;
        self.assume_disjoint(ctx, src, count, len_addr, 4)?;
        ctx.rust.deque_slot = true;
        // The spare slots are contiguous, or split once at the end
        // of the allocation. Keep offsets relative to each run.
        let index = ctx.tm.add(head, len);
        let inside = ctx.tm.ult(index, cap);
        let reduced = ctx.tm.sub(index, cap);
        let tail = if ctx.branch(inside)? { index } else { reduced };
        let available = ctx.tm.sub(cap, tail);
        let wraps = ctx.tm.ult(available, n);
        let first = if count > 1 && ctx.branch(wraps)? {
            deque_bytes(ctx, available)?
        } else {
            count
        };
        let Some(rest) = count.checked_sub(first) else {
            return Err(Stop::Unsupported("inconsistent Rust VecDeque copy length".into()));
        };
        let start = ctx.tm.add(base, tail);
        for (dst, offset, bytes) in [(start, 0, first), (base, first, rest)] {
            if bytes == 0 {
                continue;
            }
            self.assume_disjoint(ctx, header, header_size, dst, bytes)?;
            self.assume_disjoint(ctx, src, count, dst, bytes)?;
            let width = ctx.tm.konst(32, u64::from(bytes));
            self.range_in_object(ctx, dst, width)?;
            let from = ctx.tm.add_const(src, u64::from(offset));
            self.inline_mem.push((self.events.len(), "memcpy", u64::from(bytes)));
            self.copy(ctx, dst, from, bytes);
        }
        let new_len = ctx.tm.add(len, n);
        self.store(ctx, len_addr, UINT, None, new_len)
    }

    fn swap_elements(&mut self, ctx: &mut Ctx, a: T, b: T, size: u8) {
        if size == 16 {
            // Preserve both halves of both inputs before writing either.
            let ah = ctx.tm.add_const(a, 8);
            let bh = ctx.tm.add_const(b, 8);
            let (lo_a, hi_a) = (self.read(ctx, a, 8), self.read(ctx, ah, 8));
            let (lo_b, hi_b) = (self.read(ctx, b, 8), self.read(ctx, bh, 8));
            ctx.mem_write(&mut self.mem, a, 8, lo_b);
            ctx.mem_write(&mut self.mem, ah, 8, hi_b);
            ctx.mem_write(&mut self.mem, b, 8, lo_a);
            ctx.mem_write(&mut self.mem, bh, 8, hi_a);
            return;
        }
        let (va, vb) = (self.read(ctx, a, size), self.read(ctx, b, size));
        ctx.mem_write(&mut self.mem, a, size, vb);
        ctx.mem_write(&mut self.mem, b, size, va);
    }

    /// A variable-size copy can be checked as a call instead of enumerating
    /// its bytes. Only the code of a verified memory routine gives this event
    /// its meaning. Unknown calls and inlined loops cannot discharge it.
    pub(super) fn rust_copy_event(
        &mut self,
        ctx: &mut Ctx,
        dst: T,
        src: T,
        count: T,
        stride: u32,
        allow_overlap: bool,
    ) -> R<()> {
        let limit = ctx.tm.konst(32, u64::from(i32::MAX as u32 / stride));
        let fits = ctx.tm.ule(count, limit);
        let n = ctx.tm.scale(count, u64::from(stride));
        let src_end = ctx.tm.add(src, n);
        let dst_end = ctx.tm.add(dst, n);
        let reads = ctx.tm.ule(src, src_end);
        let writes = ctx.tm.ule(dst, dst_end);
        if !ctx.implied(fits) || !ctx.implied(reads) || !ctx.implied(writes) {
            return Err(Stop::Unsupported("Rust copy byte range may wrap".into()));
        }
        let zero = ctx.tm.konst(32, 0);
        let empty = ctx.tm.eq(n, zero);
        if !allow_overlap {
            // A memcpy contract is only available for disjoint ranges.
            // Require the input and path facts to establish this even
            // when the method came from an unsafe pointer operation.
            let before = ctx.tm.ule(src_end, dst);
            let after = ctx.tm.ule(dst_end, src);
            let separate = ctx.tm.or(before, after);
            let valid = ctx.tm.or(empty, separate);
            if !ctx.implied(valid) {
                return Err(Stop::Unsupported("Rust copy ranges may overlap".into()));
            }
        }
        self.range_in_object(ctx, src, n)?;
        let routine = if allow_overlap { "memmove" } else { "memcpy" };
        self.rust_mem_event(ctx, routine, dst, src, n)
    }

    fn rust_fill_event(&mut self, ctx: &mut Ctx, dst: T, count: T, stride: u32, words: &[T]) -> R<()> {
        // The library writes a repeated byte. Prove this for the entire
        // Rust value, including both halves of a wide integer. write_bytes
        // already supplies a single byte regardless of its pointer type.
        let byte = ctx.tm.trunc(words[0], 8);
        for &word in words {
            for i in (0..ctx.tm.width(word)).step_by(8) {
                let part = ctx.tm.extract(word, i, 8);
                let same = ctx.tm.eq(byte, part);
                if !ctx.implied(same) {
                    return Err(Stop::Unsupported(
                        "Rust fill needs a repeated byte or a small bounded length".into(),
                    ));
                }
            }
        }
        let limit = ctx.tm.konst(32, u64::from(i32::MAX as u32 / stride));
        let fits = ctx.tm.ule(count, limit);
        let n = ctx.tm.scale(count, u64::from(stride));
        let end = ctx.tm.add(dst, n);
        let nowrap = ctx.tm.ule(dst, end);
        if !ctx.implied(fits) || !ctx.implied(nowrap) {
            return Err(Stop::Unsupported("Rust fill byte range may wrap".into()));
        }
        let value = ctx.tm.zext(byte, 32);
        self.rust_mem_event(ctx, "memset", dst, value, n)
    }

    fn rust_mem_event(&mut self, ctx: &mut Ctx, routine: &str, dst: T, arg: T, n: T) -> R<()> {
        self.range_in_object(ctx, dst, n)?;
        // The compiler can elide an empty operation. Keep timing checks on
        // the original path so a branch on the length remains observable.
        let zero = ctx.tm.konst(32, 0);
        let empty = ctx.tm.eq(n, zero);
        if self.search_split && ctx.branch(empty)? {
            return Ok(());
        }
        self.pending_library = true;
        self.pending_fp = Default::default();
        self.pending_fp.groups = vec![(1, None); 3];
        self.pending_masks.clear();
        if routine == "memset" {
            self.pending_masks.push((1, 0xff));
        }
        if ctx.region(dst).is_some() {
            self.pending_range = Some((dst, Some(n)));
        } else {
            self.pending_world = Some((dst, n));
        }
        self.event(ctx, routine, vec![(dst, false), (arg, false), (n, false)], None, false);
        let ev = self.events.last_mut().expect("Rust memory event");
        if ev.name != routine {
            return Err(Stop::Unsupported("aliased Rust memory helper".into()));
        }
        ev.rust_memory = true;
        Ok(())
    }

    pub(super) fn rust_slice_write(
        &mut self,
        ctx: &mut Ctx,
        e: &Expr,
        method: &str,
        args: &[Expr],
        values: &[(T, bool)],
    ) -> R<T> {
        let p = self.prog();
        let Some(elem) = args.first().and_then(|a| p.pointee(a.ty)) else {
            return self.unsupported("expected Rust slice elements", e);
        };
        let Some(stride @ (1 | 2 | 4 | 8 | 16)) = p.size_of(elem) else {
            return self.unsupported("unknown Rust slice element size", e);
        };
        let &[(base, _), (len, _), ref rest @ ..] = values else {
            return self.unsupported("invalid Rust slice arguments", e);
        };
        // Rust slice references point to aligned storage even when empty.
        let align = p.align_of(elem);
        typed_alignment(ctx, base, align);
        let size = stride as u8;
        match (method, rest) {
            (
                "copy_from_slice"
                | "clone_from_slice"
                | "swap_with_slice"
                | "move"
                | "copy_nonoverlapping"
                | "swap_nonoverlapping",
                &[(other, _), (n, _)],
            ) => {
                typed_alignment(ctx, other, align);
                let equal = ctx.tm.eq(len, n);
                if !self.rust_guard(ctx, equal)? {
                    return self.unsupported("Rust slice lengths may differ", e);
                }
                let swap = matches!(method, "swap_with_slice" | "swap_nonoverlapping");
                let bytes = if swap {
                    byte_count(ctx, len, stride)?
                } else if let Some(bytes) = inline_bytes(ctx, len, stride)? {
                    bytes
                } else {
                    self.rust_copy_event(ctx, base, other, len, stride, method == "move")?;
                    return Ok(ctx.tm.konst(32, 0));
                };
                let count = ctx.tm.konst(32, u64::from(bytes));
                self.range_in_object(ctx, base, count)?;
                self.range_in_object(ctx, other, count)?;
                // The explicit nonoverlapping pointer intrinsics require
                // disjoint storage. In particular, do not apply this to
                // ptr::copy or copy_within, where overlap is permitted.
                if matches!(method, "copy_nonoverlapping" | "swap_nonoverlapping") {
                    no_partial_overlap(ctx, base, other, bytes);
                }
                if swap {
                    for i in (0..bytes).step_by(stride as usize) {
                        let a = ctx.tm.add_const(base, u64::from(i));
                        let b = ctx.tm.add_const(other, u64::from(i));
                        self.swap_elements(ctx, a, b, size);
                    }
                } else {
                    let routine = if method == "move" { "memmove" } else { "memcpy" };
                    self.inline_mem.push((self.events.len(), routine, u64::from(bytes)));
                    self.copy(ctx, base, other, bytes);
                }
            }
            ("copy_within", &[(start, _), (end, _), (to, _)]) => {
                // The source endpoint is already checked by the front end.
                // Require ordered bounds and enough room without risking
                // overflow in the test for the destination.
                let ordered = ctx.tm.ule(start, end);
                let n = ctx.tm.sub(end, start);
                let last = ctx.tm.sub(len, n);
                let fits = ctx.tm.ule(to, last);
                let ok = ctx.tm.and(ordered, fits);
                if !ctx.implied(ok) {
                    return self.unsupported("Rust copy_within may be out of bounds", e);
                }
                let dst = offset(ctx, base, to, stride);
                let src = offset(ctx, base, start, stride);
                if dst == src {
                    return Ok(ctx.tm.konst(32, 0));
                }
                let Some(bytes) = inline_bytes(ctx, n, stride)? else {
                    self.rust_copy_event(ctx, dst, src, n, stride, true)?;
                    return Ok(ctx.tm.konst(32, 0));
                };
                let count = ctx.tm.konst(32, u64::from(bytes));
                self.range_in_object(ctx, dst, count)?;
                self.range_in_object(ctx, src, count)?;
                // copy snapshots all source bytes before writing any of them.
                self.inline_mem.push((self.events.len(), "memmove", u64::from(bytes)));
                self.copy(ctx, dst, src, bytes);
            }
            ("swap", &[(i, _), (j, _)]) => {
                // Both indices were checked before forming either address.
                let a = offset(ctx, base, i, stride);
                let b = offset(ctx, base, j, stride);
                self.swap_elements(ctx, a, b, size);
            }
            ("reverse", []) => {
                let bytes = byte_count(ctx, len, stride)?;
                for i in (0..bytes / stride / 2).map(|i| i * stride) {
                    let a = ctx.tm.add_const(base, u64::from(i));
                    let b = ctx.tm.add_const(base, u64::from(bytes - stride - i));
                    self.swap_elements(ctx, a, b, size);
                }
            }
            ("rotate_left" | "rotate_right", &[(count, _)]) => {
                // Slice rotations panic past the end. Both endpoints
                // leave even an unbounded slice unchanged.
                let fits = ctx.tm.ule(count, len);
                if !self.rust_guard(ctx, fits)? {
                    return self.unsupported("Rust slice rotation may exceed its length", e);
                }
                let zero = ctx.tm.konst(32, 0);
                let first = ctx.tm.eq(count, zero);
                let last = ctx.tm.eq(count, len);
                let unchanged = ctx.tm.or(first, last);
                if ctx.implied(unchanged) {
                    return Ok(zero);
                }
                let bytes = byte_count(ctx, len, stride)?;
                let shift = byte_count(ctx, count, stride)?;
                if shift > bytes {
                    // A speculative split can still be infeasible.
                    return self.unsupported("inconsistent Rust slice rotation bounds", e);
                }
                if shift == 0 || shift == bytes {
                    return Ok(zero);
                }
                // Snapshot the whole slice before writing either part.
                // A 128-bit element moves as two adjacent doublewords.
                let width = size.min(8);
                let mut parts = Vec::new();
                for off in (0..bytes).step_by(width as usize) {
                    let addr = ctx.tm.add_const(base, u64::from(off));
                    parts.push(self.read(ctx, addr, width));
                }
                let cut = if method == "rotate_left" { shift } else { bytes - shift };
                parts.rotate_left(cut as usize / width as usize);
                for (i, value) in parts.into_iter().enumerate() {
                    let addr = ctx.tm.add_const(base, i as u64 * u64::from(width));
                    ctx.mem_write(&mut self.mem, addr, width, value);
                }
            }
            ("fill", &[(lo, _), (mid, _), (top, _)]) if stride == 16 => {
                // event_arg snapshots an aligned 16-byte record as one
                // doubleword and two words before any destination write.
                let Some(bytes) = inline_bytes(ctx, len, stride)? else {
                    self.rust_fill_event(ctx, base, len, stride, &[lo, mid, top])?;
                    return Ok(ctx.tm.konst(32, 0));
                };
                let hi = ctx.tm.concat(top, mid);
                for i in (0..bytes).step_by(16) {
                    let a = ctx.tm.add_const(base, u64::from(i));
                    let b = ctx.tm.add_const(a, 8);
                    ctx.mem_write(&mut self.mem, a, 8, lo);
                    ctx.mem_write(&mut self.mem, b, 8, hi);
                }
            }
            ("fill" | "write_bytes", &[(value, _)]) if stride <= 8 || method == "write_bytes" => {
                let Some(bytes) = inline_bytes(ctx, len, stride)? else {
                    self.rust_fill_event(ctx, base, len, stride, &[value])?;
                    return Ok(ctx.tm.konst(32, 0));
                };
                if method == "write_bytes" || stride == 1 || ctx.tm.as_const(value) == Some(0) {
                    let byte = ctx.tm.trunc(value, 8);
                    self.inline_mem.push((self.events.len(), "memset", u64::from(bytes)));
                    mem_fill(ctx, &mut self.mem, base, byte, bytes);
                } else {
                    for i in (0..bytes).step_by(stride as usize) {
                        let addr = ctx.tm.add_const(base, u64::from(i));
                        ctx.mem_write(&mut self.mem, addr, size, value);
                    }
                }
            }
            _ => return self.unsupported("unknown Rust slice operation", e),
        }
        Ok(ctx.tm.konst(32, 0))
    }
}

impl CExec<'_> {
    /// On a valid UTF-8 string, only an interior continuation byte
    /// (10xxxxxx) is not a boundary. In particular, do not dereference
    /// an empty string or a one-past-the-end index.
    fn rust_char_boundary(&mut self, ctx: &mut Ctx, base: T, len: T, index: T) -> R<T> {
        let zero = ctx.tm.konst(32, 0);
        let first = ctx.tm.eq(index, zero);
        let last = ctx.tm.eq(index, len);
        let endpoint = ctx.tm.or(first, last);
        if ctx.branch(endpoint)? {
            return Ok(ctx.tm.tru());
        }
        let inside = ctx.tm.ult(index, len);
        if !ctx.branch(inside)? {
            return Ok(ctx.tm.fals());
        }
        let address = ctx.tm.add(base, index);
        let boundary = self.utf8_boundary_byte(ctx, address);
        self.utf8_scan(ctx, address, index, len, boundary)?;
        Ok(boundary)
    }

    /// A UTF-8 scalar occupies at most four bytes, including its leading
    /// byte. If a boundary scan has already passed three continuation
    /// bytes in this view, the next byte must be a boundary. Only reuse
    /// facts about the current memory and keep the whole window in bounds.
    fn utf8_scan(&self, ctx: &mut Ctx, address: T, index: T, len: T, boundary: T) -> R<()> {
        if ctx.tm.is_true(boundary) || ctx.region(address).is_some() || !self.mem.exposed.is_empty() {
            return Ok(());
        }
        let epoch = self.mem.epoch;
        'window: for step in [1i32, -1] {
            let adjacent = [1, 2, 3].map(|i| ctx.tm.add_const(address, (step * i) as u32 as u64));
            let mut known = ctx.tm.tru();
            for addr in adjacent {
                let byte = ctx.tm.load(epoch, addr, 1);
                let cont = Self::utf8_continuation(ctx, byte);
                if !ctx.pc.contains(&cont) {
                    continue 'window;
                }
                known = ctx.tm.and(known, cont);
            }
            let three = ctx.tm.konst(32, 3);
            let room = if step > 0 {
                let remaining = ctx.tm.sub(len, index);
                ctx.tm.ult(three, remaining)
            } else {
                ctx.tm.ule(three, index)
            };
            if !ctx.implied_briefly(room) {
                continue;
            }
            // A store or an image constant may make a byte differ from
            // the symbolic load in the path facts. Check the snapshot
            // without recording any extra accesses by the source.
            let mut init = |ctx: &mut Ctx, a: T, s: u8| self.env.initial(ctx, a, s, epoch);
            for addr in adjacent {
                if ctx.mem_read(&self.mem, addr, 1, &mut init) != ctx.tm.load(epoch, addr, 1) {
                    continue 'window;
                }
            }
            let guard = ctx.tm.and(known, room);
            let skip = ctx.tm.not(guard);
            let valid = ctx.tm.or(skip, boundary);
            if !ctx.implied_briefly(valid) {
                ctx.rust.str_continuations = true;
                ctx.assume(valid)?;
            }
            break;
        }
        Ok(())
    }

    fn utf8_boundary_byte(&mut self, ctx: &mut Ctx, address: T) -> T {
        let byte = self.read(ctx, address, 1);
        let cont = Self::utf8_continuation(ctx, byte);
        ctx.tm.not(cont)
    }

    fn utf8_continuation(ctx: &mut Ctx, byte: T) -> T {
        let top = ctx.tm.extract(byte, 6, 2);
        let continuation = ctx.tm.konst(2, 2);
        ctx.tm.eq(top, continuation)
    }

    // A leading byte can further restrict the first continuation. These
    // four cases exclude overlong forms, surrogates and values past U+10FFFF.
    fn utf8_second(ctx: &mut Ctx, lead: T, byte: T) -> T {
        let mut valid = Self::utf8_continuation(ctx, byte);
        for (prefix, split, below) in [
            (0xe0, 0xa0, true),
            (0xed, 0xa0, false),
            (0xf0, 0x90, true),
            (0xf4, 0x90, false),
        ] {
            let prefix = ctx.tm.konst(8, prefix);
            let split = ctx.tm.konst(8, split);
            let hit = ctx.tm.eq(lead, prefix);
            let low = ctx.tm.ult(byte, split);
            let excluded = if below { low } else { ctx.tm.not(low) };
            let invalid = ctx.tm.and(hit, excluded);
            let allowed = ctx.tm.not(invalid);
            valid = ctx.tm.and(valid, allowed);
        }
        valid
    }

    /// When validating bytes, return the next offset or the first error.
    /// For chars() the input is already a str. Decode exactly one scalar
    /// and return it below the next byte offset. The caller starts at zero
    /// and advances only to those offsets, while the offset is below len.
    fn utf8_step(&mut self, ctx: &mut Ctx, base: T, len: T, index: T, decode: bool) -> R<T> {
        if !decode
            && ctx.tm.as_const(index) == Some(0)
            && let Some(count) = inline_bytes(ctx, len, 1)?
        {
            return self.utf8_suffixes(ctx, base, len, count);
        }
        self.range_in_object(ctx, base, len)?;
        let error = |ctx: &mut Ctx, n: u64| {
            let tag = ctx.tm.konst(32, 4 | n);
            ctx.tm.concat(tag, index)
        };
        let addr = ctx.tm.add(base, index);
        let lead = self.read(ctx, addr, 1);
        let below = |ctx: &mut Ctx, threshold| {
            let limit = ctx.tm.konst(8, threshold);
            let yes = ctx.tm.ult(lead, limit);
            ctx.branch(yes)
        };
        if decode {
            ctx.rust.str_scalars = true;
        }
        // The checks are language preconditions only for a str. For a
        // byte slice, every malformed prefix must produce a real Err.
        let valid = |ctx: &mut Ctx, test: T| {
            if decode {
                ctx.assume(test)?;
                Ok(true)
            } else {
                ctx.branch(test)
            }
        };
        let width = if below(ctx, 0x80)? {
            1
        } else {
            let smallest = ctx.tm.konst(8, 0xc2);
            let last = ctx.tm.konst(8, 0xf4);
            let lo = ctx.tm.ule(smallest, lead);
            let hi = ctx.tm.ule(lead, last);
            let legal = ctx.tm.and(lo, hi);
            if !valid(ctx, legal)? {
                return Ok(error(ctx, 1));
            }
            if below(ctx, 0xe0)? {
                2
            } else if below(ctx, 0xf0)? {
                3
            } else {
                4
            }
        };
        let mut scalar = decode.then(|| {
            let bits = if width == 1 { 7 } else { 7 - width as u8 };
            ctx.tm.extract(lead, 0, bits)
        });
        for n in 1..width {
            let next = ctx.tm.add_const(index, n);
            let in_bounds = ctx.tm.ult(next, len);
            if !valid(ctx, in_bounds)? {
                return Ok(error(ctx, 0));
            }
            let addr = ctx.tm.add(base, next);
            let byte = self.read(ctx, addr, 1);
            let ok = if n == 1 {
                Self::utf8_second(ctx, lead, byte)
            } else {
                Self::utf8_continuation(ctx, byte)
            };
            if !valid(ctx, ok)? {
                return Ok(error(ctx, n));
            }
            if let Some(value) = &mut scalar {
                let bits = ctx.tm.extract(byte, 0, 6);
                *value = ctx.tm.concat(*value, bits);
            }
        }
        let next = ctx.tm.add_const(index, width);
        if let Some(value) = scalar {
            let ch = ctx.tm.zext(value, 32);
            Ok(ctx.tm.concat(next, ch))
        } else {
            Ok(ctx.tm.zext(next, 64))
        }
    }

    /// Compute the first error of each suffix from right to left. An
    /// accepted scalar forwards the next suffix's result. No paths split
    /// on byte values, and an invalid earlier byte overrides truncation.
    fn utf8_suffixes(&mut self, ctx: &mut Ctx, base: T, len: T, count: u32) -> R<T> {
        self.range_in_object(ctx, base, len)?;
        let mut suffix = [ctx.tm.konst(64, count.into()); 4];
        let mut window = [None; 3];
        for i in (0..u64::from(count)).rev() {
            let addr = ctx.tm.add_const(base, i);
            let lead = self.read(ctx, addr, 1);
            let error = |ctx: &mut Ctx, n| ctx.tm.konst(64, ((4 | n) << 32) | i);
            let mut status = suffix[3];
            for n in (1..=3).rev() {
                status = if let Some(byte) = window[n - 1] {
                    let valid = if n == 1 {
                        Self::utf8_second(ctx, lead, byte)
                    } else {
                        Self::utf8_continuation(ctx, byte)
                    };
                    let bad = error(ctx, n as u64);
                    ctx.tm.ite(valid, status, bad)
                } else {
                    error(ctx, 0)
                };
                if n > 1 {
                    let threshold = ctx.tm.konst(8, if n == 3 { 0xf0 } else { 0xe0 });
                    let shorter = ctx.tm.ult(lead, threshold);
                    status = ctx.tm.ite(shorter, suffix[n - 1], status);
                }
            }
            let start = ctx.tm.konst(8, 0xc2);
            let end = ctx.tm.konst(8, 0xf4);
            let above = ctx.tm.ule(start, lead);
            let below = ctx.tm.ule(lead, end);
            let multibyte = ctx.tm.and(above, below);
            let bad = error(ctx, 1);
            let status = ctx.tm.ite(multibyte, status, bad);
            let ascii = ctx.tm.konst(8, 0x80);
            let single = ctx.tm.ult(lead, ascii);
            let status = ctx.tm.ite(single, suffix[0], status);
            suffix.rotate_right(1);
            suffix[0] = status;
            window.rotate_right(1);
            window[0] = Some(lead);
        }
        Ok(suffix[0])
    }

    /// Rust strings and byte slices compare their contents. Branch on the
    /// lengths first: neither a short prefix match nor an unequal-length
    /// equality test may read past the end of the shorter view.
    pub(super) fn rust_bytes_test(&mut self, ctx: &mut Ctx, e: &Expr, method: &str, values: &[(T, bool)]) -> R<T> {
        let &[(mut base, _), (len, _), ref rest @ ..] = values else {
            return self.unsupported("invalid Rust byte sequence", e);
        };
        let (other, count) = match (method, rest) {
            ("is_char_boundary", &[(index, _)]) => {
                let ok = self.rust_char_boundary(ctx, base, len, index)?;
                return Ok(ctx.tm.zext(ok, 8));
            }
            ("str_slice", &[(lo, _), (hi, _)]) => {
                // The ordinary range operators checked lo <= hi <= len.
                // Rust additionally requires boundaries at both ends,
                // even for an empty slice or a discarded result.
                for index in [lo, hi] {
                    let ok = self.rust_char_boundary(ctx, base, len, index)?;
                    if !ctx.implied(ok) {
                        return self.unsupported("Rust string slice may split a UTF-8 character", e);
                    }
                }
                // A slice ending at zero can still have its end
                // checked by reading the first byte. It is necessarily
                // a leading byte on every nonempty Rust string.
                let zero = ctx.tm.konst(32, 0);
                let at_start = ctx.tm.eq(hi, zero);
                let nonempty = ctx.tm.nonzero(len);
                let has_first = ctx.tm.and(at_start, nonempty);
                if ctx.branch(has_first)? {
                    let valid = self.utf8_boundary_byte(ctx, base);
                    if !ctx.implied(valid) {
                        ctx.rust.str_boundary = true;
                        ctx.assume(valid)?;
                    }
                }
                return Ok(ctx.tm.add(base, lo));
            }
            ("from_utf8", []) => {
                let count = byte_count(ctx, len, 1)?;
                return self.utf8_suffixes(ctx, base, len, count);
            }
            ("utf8_advance", &[(index, _)]) => return self.utf8_step(ctx, base, len, index, false),
            ("utf8_next", &[(index, _)]) => return self.utf8_step(ctx, base, len, index, true),
            ("is_ascii", []) => (None, len),
            ("eq" | "ne" | "eq_ignore_ascii_case" | "starts_with" | "ends_with", &[(other, _), (n, _)]) => {
                let fits = if matches!(method, "starts_with" | "ends_with") {
                    ctx.tm.ule(n, len)
                } else {
                    ctx.tm.eq(n, len)
                };
                if !ctx.branch(fits)? {
                    return Ok(ctx.tm.konst(8, u64::from(method == "ne")));
                }
                if method == "ends_with" {
                    let offset = ctx.tm.sub(len, n);
                    base = ctx.tm.add(base, offset);
                }
                if base == other {
                    return Ok(ctx.tm.konst(8, u64::from(method != "ne")));
                }
                (Some(other), n)
            }
            _ => return self.unsupported("invalid Rust byte comparison", e),
        };
        let bytes = byte_count(ctx, count, 1)?;
        if matches!(method, "eq" | "ne" | "starts_with" | "ends_with") {
            self.inline_mem.push((self.events.len(), "memcmp", u64::from(bytes)));
        }
        self.range_in_object(ctx, base, count)?;
        if let Some(other) = other {
            self.range_in_object(ctx, other, count)?;
        }
        let mut all = ctx.tm.tru();
        for i in 0..u64::from(bytes) {
            let addr = ctx.tm.add_const(base, i);
            let a = self.read(ctx, addr, 1);
            let ok = if let Some(other) = other {
                let addr = ctx.tm.add_const(other, i);
                let b = self.read(ctx, addr, 1);
                if method == "eq_ignore_ascii_case" {
                    let a = crate::rust::character::ascii_case(&mut ctx.tm, a, false);
                    let b = crate::rust::character::ascii_case(&mut ctx.tm, b, false);
                    ctx.tm.eq(a, b)
                } else {
                    ctx.tm.eq(a, b)
                }
            } else {
                let top = ctx.tm.extract(a, 7, 1);
                ctx.tm.not(top)
            };
            all = ctx.tm.and(all, ok);
        }
        let result = if method == "ne" { ctx.tm.not(all) } else { all };
        Ok(ctx.tm.zext(result, 8))
    }
}
