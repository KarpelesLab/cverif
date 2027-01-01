//! A second reading of calls to hosted allocators (#217). A comparison
//! that needs these promises is inconclusive until they can be verified
//! against the callees. Ordinary calls which already match need none of them.
//!
//! The alignment of what they return (#261) is read the same way, a second time and only
//! where the first reading found a difference, and a comparison that needs it is open for
//! the same reason: see `CExec::allocation_alignment`.

use super::*;

#[derive(Clone, Copy)]
pub(super) struct Allocation {
    pub(super) base: T,
    /// Zero on allocation failure.
    bytes: T,
    epoch: u32,
}

fn size_arg(p: &Program, t: TypeId) -> bool {
    matches!(p.unqual(t), UINT | ULONG)
}

fn allocator(p: &Program, f: &Func) -> Option<&'static str> {
    if f.body.is_some() {
        return None;
    }
    declared_allocator(p, f)
}

/// `f` is declared as one of the C library's allocation functions: its name (reserved for
/// the library's function in a hosted program, C11 7.1.3), external linkage and the
/// library's type.  Whether the program defines it too is the caller's to ask.
fn declared_allocator(p: &Program, f: &Func) -> Option<&'static str> {
    if f.is_static || f.ty.variadic || !f.ty.proto || !matches!(p.ty(f.ty.ret), Type::Ptr(VOID)) {
        return None;
    }
    match (&*f.name, f.ty.params.as_slice()) {
        ("malloc", &[n]) if size_arg(p, n) => Some("malloc"),
        ("calloc", &[n, m]) if size_arg(p, n) && size_arg(p, m) => Some("calloc"),
        ("aligned_alloc", &[a, n]) if size_arg(p, a) && size_arg(p, n) => Some("aligned_alloc"),
        ("realloc", &[a, n]) if matches!(p.ty(a), Type::Ptr(VOID)) && size_arg(p, n) => Some("realloc"),
        _ => None,
    }
}

impl CExec<'_> {
    /// A direct call of `free` declared as in C11 7.22.3.3 in a unit where
    /// it is a built-in, with whether the build options are known only by
    /// trying both readings (as for `allocation_alignment`).
    pub(super) fn hosted_free(&self, ctx: &Ctx, f: &Func, args: &[T]) -> Option<bool> {
        if !self.env.hosted
            || self.rust_body()
            || f.body.is_some()
            || f.opaque
            || f.is_static
            || !f.ty.proto
            || f.ty.variadic
            || f.ty.ret != VOID
            || !matches!(f.ty.params.as_slice(), &[a] if matches!(self.prog().ty(a), Type::Ptr(VOID)))
            || !matches!(args, &[a] if ctx.tm.width(a) == 32)
            || self.env.canon.contains_key("free")
            || (self.env.sealed.is_empty() && self.private_malloc.is_none())
        {
            return None;
        }
        let (off, unknown) = self.builtins_off();
        (off & crate::c::ast::alloc_builtin("free") == 0).then_some(unknown || !self.env.hosted_known)
    }

    /// Only defer stores while initializing one fixed-size block (#296).
    /// The address cannot have escaped: since the allocation the only
    /// calls were direct mallocs and every world store was inside the
    /// block itself. Reject even a possible store to an exposed local.
    pub(super) fn private_block(&self, ctx: &mut Ctx, malloc: bool, args: &[T]) -> Option<(T, u32)> {
        let (base, size) = self.private_malloc?;
        if !malloc && (self.pending_free.is_none() || args != [base]) {
            return None;
        }
        if !self.mem.exposed.is_empty()
            || !self.volatile.is_empty()
            || self.mem.world.len() > MAX_OUTSIDE
            || self.mem.world.is_empty()
        {
            return None;
        }
        for w in &self.mem.world {
            let off = ctx.tm.const_diff(w.addr, base)?;
            if off.checked_add(u64::from(w.size))? > u64::from(size) || w.guard.is_some() || w.havoc.is_some() {
                return None;
            }
        }
        let nonnull = ctx.tm.nonzero(base);
        ctx.implied_briefly(nonnull).then_some((base, size))
    }

    /// The allocator cannot observe the block. For malloc carry the
    /// actual stores forward on the source side and snapshot the same
    /// cells independently on the binary side. A difference still
    /// matters when the caller returns or passes the block on.
    pub(super) fn defer_heap_stores(&mut self, ctx: &mut Ctx, malloc: bool, block: (T, u32)) {
        let ev = self.events.last_mut().expect("allocator event");
        ev.private_heap = true;
        ctx.hosted_guessed |= ev.builtins_off.1 || !self.env.hosted_known;
        if malloc {
            self.private_malloc = Some(block);
            self.mem.world.extend_from_slice(&ev.writes);
            ev.kept.extend(ev.writes.iter().map(|w| (w.addr, w.size)));
        } else {
            ctx.allocators.insert("free");
        }
    }

    /// GCC keeps an unaddressed static in a register across a call of
    /// `free` (#293). A replacement may call back into the program, so
    /// use this contract only in the allocator trial. Keep the call,
    /// its argument and the effects on all other memory.
    pub(super) fn free_statics(&mut self, ctx: &mut Ctx, unknown: bool) -> Vec<(u32, u32)> {
        let statics = self.sealed_statics(true);
        if statics.is_empty() {
            return Vec::new();
        }
        ctx.allocators.insert("free");
        if !self.env.trial_allocations {
            return Vec::new();
        }
        self.pending_library = true;
        ctx.hosted_guessed |= unknown;
        statics
    }

    pub(super) fn allocation_call(&self, ctx: &mut Ctx, f: &Func, args: &[T]) -> Option<&'static str> {
        if !self.env.hosted
            || self.rust_body()
            || args.len() != f.ty.params.len()
            || args.iter().any(|&a| ctx.tm.width(a) != 32)
        {
            return None;
        }
        let name = allocator(self.prog(), f)?;
        ctx.allocators.insert(name);
        self.env.trial_allocations.then_some(name)
    }

    /// The alignment of what a call of `malloc`, `calloc`, `realloc` or `aligned_alloc`
    /// returned (`base`), where the call is one of the C library's function to the
    /// compiler of the code that makes it (#261).
    ///
    /// The library's function returns a null pointer or one "suitably aligned so that it
    /// may be assigned to a pointer to any type of object with a fundamental alignment
    /// requirement" (C11 7.22.3p1; C23 7.24.3p1 adds "and size less than or equal to the
    /// size requested"), and `aligned_alloc` one of the alignment asked for (C11
    /// 7.22.3.1).  A compiler whose built-in the function is relies on it: GCC for ARM
    /// stores a doubleword (`strd`, which faults at an address that is not a multiple of
    /// 4) where the source clears a new block of 8 bytes with `memset`, and computes
    /// `(uintptr_t)malloc(n) & 7` as 0; not under `-ffreestanding`, `-fno-builtin` or
    /// `-fno-builtin-malloc`.  The source's access promises nothing there (a `memset`
    /// through a pointer to `void`), so without this the store was a trap the source does
    /// not make.
    ///
    /// When it holds, by the build and not by the name alone, as for the other functions
    /// of the library a hosted compiler knows (`library_arguments`, `string_builtin_on`):
    /// the function is declared as the library's (`declared_allocator`); the program is a
    /// hosted one, where the name is the library's whoever defines the function (C11
    /// 7.1.3); and the options of the unit of every frame's function leave the built-in on
    /// (`Program::unit_output_off`: not `-ffreestanding`, `-fno-builtin`, nor
    /// `-fno-builtin-NAME` for one of the four).  Where nothing says whether the program
    /// is hosted or how a unit was built, this is the hosted reading of it and the path
    /// says so (`Ctx::hosted_guessed`): the function is verified as a freestanding
    /// program's too, and the result names both readings (`verify::hosted_reading`).
    ///
    /// What is taken is the least the two standards promise, as a condition on the
    /// result: it is null, or a multiple of 8 where at least 8 bytes were asked for, of 4
    /// where at least 4, of 2 where at least 2 (the fundamental alignments of the types
    /// that fit, the greatest being that of `long long` and `double`, 8 under the AAPCS);
    /// for `aligned_alloc`, a multiple of the alignment asked for, where that is a
    /// constant power of two.  GCC itself takes 8 for every size, which C11's words allow
    /// and C23's do not: a binary that relies on more than this is a difference.
    ///
    /// It is a promise of the library's, which the allocator's code is not verified to
    /// keep (it cannot be, function by function: the next address is a state of the
    /// program), and the allocator is code of the image like any other.  So it proves
    /// nothing: it is not taken on the first reading of a function, which only notes the
    /// calls it would hold for (`Ctx::aligned_allocators`); a difference is verified again
    /// with it (`CEnv::allocation_alignment`), and a comparison that it settles is reported
    /// open (`Ctx::alignment_assumed`, `verify::verify_attempt`), a difference that it does
    /// not settle is a difference.  A function that needs none of it has the result it
    /// had.
    pub(super) fn allocation_alignment(&mut self, ctx: &mut Ctx, f: &Func, args: &[T], base: T) -> R<()> {
        if self.rust_body()
            || args.len() != f.ty.params.len()
            || args.iter().any(|&a| ctx.tm.width(a) != 32)
            || ctx.tm.width(base) != 32
        {
            return Ok(());
        }
        let Some(name) = declared_allocator(self.prog(), f) else {
            return Ok(());
        };
        let (off, unknown) = self.builtins_off();
        if off & crate::c::ast::alloc_builtin(name) != 0 || !self.env.hosted {
            return Ok(());
        }
        ctx.aligned_allocators.insert((name, f.body.is_some()));
        if !self.env.allocation_alignment {
            return Ok(());
        }
        ctx.hosted_guessed |= unknown || !self.env.hosted_known;
        ctx.alignment_assumed = true;
        let zero = ctx.tm.konst(32, 0);
        let failed = ctx.tm.eq(base, zero);
        let aligned = |ctx: &mut Ctx, bits: u8, asked: Option<T>| {
            let low = ctx.tm.extract(base, 0, bits);
            let none = ctx.tm.konst(bits, 0);
            let ok = ctx.tm.eq(low, none);
            let ok = match asked {
                Some(asked) => ctx.tm.or(asked, ok),
                None => ok,
            };
            let ok = ctx.tm.or(failed, ok);
            ctx.assume(ok)
        };
        if name == "aligned_alloc" {
            return match ctx.tm.as_const(args[0]) {
                Some(a) if a > 1 && a.is_power_of_two() => aligned(ctx, a.trailing_zeros() as u8, None),
                _ => Ok(()),
            };
        }
        // (The size asked for, in 64 bits: the product of `calloc`'s two does not wrap.)
        let size = match name {
            "calloc" => {
                let a = ctx.tm.zext(args[0], 64);
                let b = ctx.tm.zext(args[1], 64);
                ctx.tm.mul(a, b)
            }
            "realloc" => ctx.tm.zext(args[1], 64),
            _ => ctx.tm.zext(args[0], 64),
        };
        // (The greatest fundamental alignment, `_Alignof(max_align_t)`: that of the widest
        // integer and floating types of the program's own table of types.)
        let most = self.prog().align_of(LLONG).max(self.prog().align_of(DOUBLE));
        for (bytes, bits) in [(8, 3), (4, 2), (2, 1)] {
            if u64::from(most) < bytes {
                continue;
            }
            let least = ctx.tm.konst(64, bytes);
            let smaller = ctx.tm.ult(size, least);
            if ctx.tm.is_true(smaller) {
                continue;
            }
            aligned(ctx, bits, Some(smaller))?;
            // (A block of a known size: the alignments below follow from this one.)
            if ctx.tm.is_false(smaller) {
                break;
            }
        }
        Ok(())
    }

    /// A call of one of those functions that is followed into the definition the program
    /// has of it, under the same conditions: noted like a call compared as a call
    /// (`allocation_alignment`), and given nothing.  The definition is what the call does;
    /// what the caller's compiler took of the name it does not show.  A difference found so
    /// is read again with the promise, in which the call is compared as a call first.
    pub(super) fn allocation_followed(&mut self, ctx: &mut Ctx, f: &Func) {
        if self.rust_body() {
            return;
        }
        let Some(name) = declared_allocator(self.prog(), f) else {
            return;
        };
        let (off, _) = self.builtins_off();
        if off & crate::c::ast::alloc_builtin(name) == 0 && self.env.hosted {
            ctx.aligned_allocators.insert((name, true));
        }
    }

    /// A non-null result names an object of the requested size. No object
    /// wraps around the address space. For calloc the product must fit
    /// before it is narrowed. realloc may reuse its argument's storage.
    pub(super) fn allocation_result(&mut self, ctx: &mut Ctx, name: &str, args: &[T], base: T) -> R<()> {
        let zero = ctx.tm.konst(32, 0);
        let failed = ctx.tm.eq(base, zero);
        let n = match name {
            "calloc" => {
                let a = ctx.tm.zext(args[0], 64);
                let b = ctx.tm.zext(args[1], 64);
                let product = ctx.tm.mul(a, b);
                let hi = ctx.tm.extract(product, 32, 32);
                let fits = ctx.tm.eq(hi, zero);
                let ok = ctx.tm.or(failed, fits);
                ctx.assume(ok)?;
                ctx.tm.trunc(product, 32)
            }
            "realloc" | "aligned_alloc" => args[1],
            _ => args[0],
        };
        let bytes = ctx.tm.ite(failed, zero, n);
        let end = ctx.tm.add(base, bytes);
        let fits = ctx.tm.ule(base, end);
        ctx.assume(fits)?;
        let object = Allocation {
            base,
            bytes,
            epoch: self.mem.epoch,
        };
        if name == "realloc" && ctx.tm.as_const(args[0]) != Some(0) {
            // The old allocation's lifetime may have ended, even if its
            // address is returned. Do not use earlier accesses against it.
            self.allocations.clear();
        } else {
            for old in &self.allocations {
                object.apart(ctx, old.base, old.bytes)?;
            }
            for x in &self.accesses {
                if x.event + 1 == self.events.len() && x.guard.is_none() {
                    let size = ctx.tm.konst(32, x.size.into());
                    object.apart(ctx, x.addr, size)?;
                }
            }
        }
        self.allocations.push(object);
        Ok(())
    }

    /// An access through an incoming pointer or a named object accesses
    /// storage already live when the allocation was made. Also recognize
    /// one indirection through the original pointer, before any intervening
    /// unknown call. Reading the allocator result back from a store does
    /// not qualify: that is a stored value, not a load from this snapshot.
    pub(super) fn allocation_access(&self, ctx: &mut Ctx, via: Via, addr: T, size: u32) -> R<()> {
        for object in &self.allocations {
            let n = ctx.tm.konst(32, size.into());
            if via.at == Some(object.base) {
                object.contains(ctx, addr, n)?;
            } else if via.named.is_some()
                || via.at.is_some_and(|p| {
                    if self.pointer_inputs.contains(&p) {
                        return true;
                    }
                    let crate::term::Node::Load(epoch, at) = *ctx.tm.node(p) else {
                        return false;
                    };
                    epoch == object.epoch
                        && self
                            .pointer_inputs
                            .iter()
                            .any(|&root| ctx.tm.const_diff(at, root).is_some())
                })
            {
                object.apart(ctx, addr, n)?;
            }
        }
        Ok(())
    }

    /// A string.h access made through an allocator result must fit,
    /// including where the size is variable (#217).
    pub(super) fn allocation_range(&self, ctx: &mut Ctx, addr: T, len: T) -> R<()> {
        for object in &self.allocations {
            if addr == object.base {
                object.contains(ctx, addr, len)?;
            }
        }
        Ok(())
    }
}

impl Allocation {
    fn apart(&self, ctx: &mut Ctx, addr: T, n: T) -> R<()> {
        let d = ctx.tm.sub(addr, self.base);
        let after = ctx.tm.ule(self.bytes, d);
        let d = ctx.tm.sub(self.base, addr);
        let before = ctx.tm.ule(n, d);
        let apart = ctx.tm.and(after, before);
        let a = ctx.tm.nonzero(self.bytes);
        let b = ctx.tm.nonzero(n);
        let both = ctx.tm.and(a, b);
        let empty = ctx.tm.not(both);
        let ok = ctx.tm.or(empty, apart);
        ctx.assume(ok)
    }

    fn contains(&self, ctx: &mut Ctx, addr: T, n: T) -> R<()> {
        let offset = ctx.tm.sub(addr, self.base);
        let fits = ctx.tm.ule(n, self.bytes);
        let room = ctx.tm.sub(self.bytes, n);
        let low = ctx.tm.ule(offset, room);
        let ok = ctx.tm.and(fits, low);
        ctx.assume(ok)
    }
}

impl CExec<'_> {
    /// GCC combines malloc(n) and memset(p, 0, n) into calloc(n, 1).
    /// On the trial only, at the allocation where the binary actually
    /// called calloc, attach the zero fill to the allocation event. This
    /// preserves the return symbol and makes later accesses read zero on
    /// both sides. No world access, volatile, or other event may intervene.
    pub(super) fn fold_zero_fill(&mut self, ctx: &mut Ctx, f: &Func, vals: &[(T, bool)]) -> R<bool> {
        let Some(mark) = self.pending_malloc.take() else {
            return Ok(false);
        };
        let p = self.prog();
        if mark != (self.observed(), self.world_loads)
            || f.body.is_some()
            || f.is_static
            || !f.ty.proto
            || f.ty.variadic
            || !matches!(p.ty(f.ty.ret), Type::Ptr(VOID))
            || !matches!(f.ty.params.as_slice(), &[d, INT, n] if matches!(p.ty(d), Type::Ptr(VOID)) && size_arg(p, n))
        {
            return Ok(false);
        }
        let (dst, value, n) = (vals[0].0, vals[1].0, vals[2].0);
        let byte = ctx.tm.trunc(value, 8);
        let Some(ev) = self.events.last() else {
            return Ok(false);
        };
        if ev.name != "malloc"
            || ev.ret.map(|r| r.0) != Some(dst)
            || !matches!(ev.args.as_slice(), [(size, _)] if *size == n)
            || ctx.tm.as_const(byte) != Some(0)
        {
            return Ok(false);
        }
        self.allocation_range(ctx, dst, n)?;
        let ev = self.events.last_mut().unwrap();
        ev.fill = Some((dst, n, byte));
        self.mem.fill = Some((self.mem.epoch, dst, n, byte));
        Ok(true)
    }

    /// The trial still compares the actual call, including both size
    /// arguments. Where a null check bypasses the memset on failure, the
    /// failed allocation has no block to zero, so the calls also agree.
    pub(crate) fn calloc_call(&mut self, ctx: &mut Ctx, k: usize, first: T) {
        let Some(ev) = self.events.get_mut(k) else { return };
        if ev.name != "malloc" || ev.args.len() != 1 || !ctx.allocators.contains("malloc") {
            return;
        }
        if !self.env.trial_allocations {
            ctx.calloc_fold = Some(k);
            ctx.allocators.insert("calloc");
            return;
        }
        if self.env.trial_calloc != Some(k) || !ev.library {
            return;
        }
        let Some((dst, _)) = ev.ret else { return };
        let zero = ctx.tm.konst(32, 0);
        let failed = ctx.tm.eq(dst, zero);
        if ev.fill.is_none() && !ctx.implied(failed) {
            return;
        }
        let one = ctx.tm.konst(32, 1);
        ev.name = "calloc".into();
        ev.args.insert(usize::from(first != one), (one, false));
        ev.fp.groups.push((1, None));
    }
}
