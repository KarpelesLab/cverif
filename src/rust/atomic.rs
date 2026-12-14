//! Integer and boolean atomics share the single-threaded access and barrier model
//! used by the C atomic built-ins. Accesses are observable at the atomic
//! object's width. This does not prove linearizability or race freedom.

use super::{block_expr::sequence, expr::expr, *};

fn path(c: &mut Tokens<'_, '_>, names: &Names, module: &str) -> Result<String> {
    let mut spelling = c.ident()?.to_owned();
    while c.eat("::") {
        spelling = modules::join(&spelling, c.ident()?);
    }
    names.resolve(module, &spelling)
}

pub(super) fn atomic_type(c: &mut Tokens<'_, '_>, prog: &mut Program, names: &Names, module: &str) -> Option<TypeId> {
    let mut scan = *c;
    let resolved = path(&mut scan, names, module).ok()?;
    let elem = element(names.core_path(&resolved)?)?;
    *c = scan;
    Some(prog.atomic_of(elem))
}

fn element(path: &str) -> Option<TypeId> {
    Some(match path.strip_prefix("sync::atomic::")? {
        "AtomicBool" => BOOL,
        "AtomicI8" => SCHAR,
        "AtomicU8" => UCHAR,
        "AtomicI16" => SHORT,
        "AtomicU16" => USHORT,
        "AtomicI32" | "AtomicIsize" => INT,
        "AtomicU32" | "AtomicUsize" => UINT,
        _ => return None,
    })
}

pub(super) fn initializer<'a>(
    prog: &mut Program,
    names: &Names,
    module: &'a str,
    ty: TypeId,
    src: &mut Cursor<'a>,
) -> Result<u64> {
    let constructor = path(src, names, module)?;
    let inner = names
        .core_path(&constructor)
        .and_then(|s| s.strip_suffix("::new"))
        .and_then(element);
    let elem = prog.unqual(ty);
    if inner != Some(elem) {
        return Err("expected a matching Rust atomic constructor".into());
    }
    let mut args = src.group("(")?;
    let value = constant::evaluate(prog, names, module, elem, &mut args)?;
    args.eat(",");
    args.done()?;
    Ok(value.bits)
}

impl<'a> Parser<'_, 'a> {
    fn memory_order(&mut self, args: &mut Cursor<'a>) -> Result<u64> {
        let name = args.local_name();
        let order = path(args, &self.names, self.module)?;
        if self.scope.iter().any(|&id| &*self.locals[id as usize].name == name) {
            return Err("shadowed Rust atomic ordering".into());
        }
        // The values are the order codes used by __cverif_fence,
        // independent of Rust's representation of Ordering.
        let mo = match self
            .names
            .core_path(&order)
            .and_then(|s| s.strip_prefix("sync::atomic::Ordering::"))
        {
            Some("Relaxed") => 0,
            Some("Acquire") => 2,
            Some("Release") => 3,
            Some("AcqRel") => 4,
            Some("SeqCst") => 5,
            _ => return Err("expected a known Rust atomic ordering".into()),
        };
        self.core_paths = true;
        self.control.atomic = true;
        Ok(mo)
    }

    pub(super) fn atomic_fence(&mut self, name: &str, mut args: Cursor<'a>) -> Result<Expr> {
        let loc = args.loc();
        let mo = self.memory_order(&mut args)?;
        args.eat(",");
        args.done()?;
        if mo == 0 {
            return Err("Rust fence cannot use Relaxed ordering".into());
        }
        let builtin = if name == "sync::atomic::fence" {
            "__atomic_thread_fence"
        } else {
            "__atomic_signal_fence"
        };
        Ok(self.builtin(builtin.into(), VOID, vec![expr(loc, INT, EK::Const(mo))]))
    }

    pub(super) fn atomic_method(
        &mut self,
        receiver: Expr,
        elem: TypeId,
        name: &str,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let loc = receiver.loc;
        let ty = self.prog.unqual(elem);
        let (save, ptr) = self.save("<atomic>", receiver);
        let mut steps = vec![save];
        if ty == BOOL && matches!(name, "fetch_add" | "fetch_sub" | "fetch_min" | "fetch_max") {
            return Err("unsupported Rust AtomicBool method".into());
        }
        let arg = if name == "fetch_not" {
            if ty != BOOL {
                return Err("expected AtomicBool".into());
            }
            Some(expr(loc, BOOL, EK::Const(1)))
        } else if name != "load" {
            let x = self.value_at(&mut args, Some(ty), depth + 1)?;
            args.expect(",")?;
            let (save, read) = self.save("<atomic operand>", x);
            steps.push(save);
            Some(read)
        } else {
            None
        };
        let desired = if name == "compare_exchange" {
            let value = self.value_at(&mut args, Some(ty), depth + 1)?;
            args.expect(",")?;
            let (save, read) = self.save("<desired>", value);
            steps.push(save);
            Some(read)
        } else {
            None
        };
        let mo = self.memory_order(&mut args)?;
        let failure = if desired.is_some() {
            args.expect(",")?;
            let order = self.memory_order(&mut args)?;
            if matches!(order, 3 | 4) {
                return Err("invalid Rust compare-exchange failure ordering".into());
            }
            order
        } else {
            mo
        };
        args.eat(",");
        args.done()?;
        if (name == "load" && matches!(mo, 3 | 4)) || (name == "store" && matches!(mo, 2 | 4)) {
            return Err("invalid Rust atomic load or store ordering".into());
        }
        let ordered_fence = |parser: &mut Self, kind, mo| {
            parser.builtin(
                "__cverif_fence".into(),
                VOID,
                vec![expr(loc, INT, EK::Const(kind)), expr(loc, INT, EK::Const(mo))],
            )
        };
        let fence = |parser: &mut Self, kind| ordered_fence(parser, kind, mo);
        self.prog.strict_aliasing_off = true;
        let access = self.prog.volatile_of(ty);
        let place = Box::new(expr(loc, access, EK::Deref(Box::new(ptr))));
        let load = expr(loc, ty, EK::Load(place.clone()));
        let store = |v| expr(loc, ty, EK::Assign(place, Box::new(v)));
        let result = match (name, arg) {
            ("load", None) => {
                let (save, value) = self.save("<loaded>", load);
                steps.extend([save, fence(self, 1), fence(self, 4)]);
                value
            }
            ("store", Some(x)) => {
                steps.extend([fence(self, 0), fence(self, 5), store(x), fence(self, 2)]);
                expr(loc, VOID, EK::Const(0))
            }
            ("compare_exchange", Some(expected)) => {
                // As in the C built-in, the release barrier can precede
                // either the read or the successful store. Failure uses
                // its own ordering and never writes the object.
                let (save, old) = self.save("<previous>", load);
                let acquire = if matches!(mo, 0 | 3) { failure } else { mo };
                steps.extend([save, ordered_fence(self, 4, acquire)]);
                let equal = self.binary("==", old.clone(), expected)?;
                let write = sequence(fence(self, 3), sequence(fence(self, 5), store(desired.unwrap())));
                let success = sequence(write, fence(self, 1));
                let fail = ordered_fence(self, 1, failure);
                steps.push(expr(
                    loc,
                    VOID,
                    EK::Cond(Box::new(equal.clone()), Box::new(success), Box::new(fail)),
                ));
                let failed = Self::boolean(loc, EK::LogNot(Box::new(equal)));
                let result = tagged::result_type(self.prog, ty, ty)?;
                let width = self.prog.size_of(ty).unwrap();
                self.aggregate(loc, result, vec![(0, old), (width, failed)])
            }
            (op, Some(x)) => {
                let (save, old) = self.save("<previous>", load);
                steps.extend([fence(self, 0), save, fence(self, 4)]);
                // Fetch operations always wrap, including signed overflow.
                let next = if op == "swap" {
                    x
                } else if matches!(op, "fetch_min" | "fetch_max") {
                    let cmp = if op == "fetch_min" { "<" } else { ">" };
                    let replace = self.binary(cmp, x.clone(), old.clone())?;
                    expr(loc, ty, EK::Cond(Box::new(replace), Box::new(x), Box::new(old.clone())))
                } else {
                    let bin = match op {
                        "fetch_add" => BinOp::Add,
                        "fetch_sub" => BinOp::Sub,
                        "fetch_and" | "fetch_nand" => BinOp::And,
                        "fetch_or" => BinOp::Or,
                        "fetch_xor" | "fetch_not" => BinOp::Xor,
                        _ => return Err(format!("unsupported Rust atomic method '{name}'")),
                    };
                    let next = expr(loc, ty, EK::Bin(bin, Box::new(old.clone()), Box::new(x)));
                    if op == "fetch_nand" && ty == BOOL {
                        Self::boolean(loc, EK::LogNot(Box::new(next)))
                    } else if op == "fetch_nand" {
                        expr(loc, ty, EK::BitNot(Box::new(next)))
                    } else {
                        next
                    }
                };
                steps.extend([fence(self, 5), store(next), fence(self, 1)]);
                old
            }
            _ => return Err("unsupported Rust atomic operation".into()),
        };
        Ok(steps.into_iter().rev().fold(result, |rest, s| sequence(s, rest)))
    }
}
