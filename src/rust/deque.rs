//! VecDeque fields of a borrowed record. The pointer and capacity need
//! their own build facts before any element can be accessed.
use super::{block_expr::sequence, expr::expr, *};
use std::collections::BTreeMap;

const DEQUE: &str = "<Rust VecDeque>";

pub(super) fn is(prog: &Program, ty: TypeId) -> bool {
    matches!(prog.types.get(ty as usize), Some(Type::Record(id)) if prog.records[*id as usize].name.as_deref() == Some(DEQUE))
}

pub(super) fn holder(prog: &Program, ty: TypeId) -> bool {
    matches!(prog.types.get(ty as usize), Some(Type::Record(id)) if prog.records[*id as usize].fields.iter().any(|f| is(prog, f.ty)))
}

/// Support the four-word implementation with a two-word RawVec. Only
/// the defining build supplies the relative order of buf, head and len.
pub(super) fn valid(offsets: &BTreeMap<String, u32>) -> bool {
    let (Some(&buf), Some(&head), Some(&len)) = (offsets.get("buf"), offsets.get("head"), offsets.get("len")) else {
        return false;
    };
    let mut words = [buf, buf + 4, head, len];
    words.sort_unstable();
    words == [0, 4, 8, 12]
        && matches!(
            (offsets.get("buf.cap"), offsets.get("buf.ptr")),
            (None, None) | (Some(0), Some(4)) | (Some(4), Some(0))
        )
}

pub(super) fn read_type(
    prog: &mut Program,
    names: &Names,
    module: &str,
    src: &mut Cursor<'_>,
    offsets: &BTreeMap<String, u32>,
) -> Result<TypeId> {
    let path = methods::qualified(src, names, module)?;
    if names.library_item(&path) != Some("collections::VecDeque") {
        return Err("expected a standard VecDeque field".into());
    }
    src.expect("<")?;
    let elem = src.ty(prog, names, module)?;
    src.eat(",");
    src.expect(">")?;
    let numeric = |ty| expr::integer(ty) || matches!(ty, FLOAT | DOUBLE);
    if !(numeric(elem) || memory::fixed(prog, elem).is_some_and(|(e, n)| n != 0 && numeric(e))) {
        return Err("unsupported VecDeque element".into());
    }
    let buf = offsets["buf"];
    let (cap, ptr, data) = if let Some(&cap) = offsets.get("buf.cap") {
        (buf + cap, buf + offsets["buf.ptr"], prog.ptr_to(elem))
    } else {
        // Preserve the buffer as two opaque words for length-only operations.
        (buf, buf + 4, UINT)
    };
    let mut record = types::fields_layout(
        prog,
        vec![
            ("head".into(), UINT),
            ("len".into(), UINT),
            ("capacity".into(), UINT),
            ("data".into(), data),
        ],
        0,
        None,
    )?;
    for (field, offset) in record
        .fields
        .iter_mut()
        .zip([offsets["head"], offsets["len"], cap, ptr])
    {
        field.offset = offset;
    }
    Ok(types::install_record(prog, DEQUE.into(), record))
}

// VecDeque::wrap_add uses usize::wrapping_add followed by one conditional
// subtraction. In a valid deque a logical index wraps at most once.
fn word(op: BinOp, a: Expr, b: Expr) -> Expr {
    expr(a.loc, UINT, EK::Bin(op, Box::new(a), Box::new(b)))
}

fn wrap_add(head: Expr, delta: Expr, capacity: Expr) -> Expr {
    let sum = word(BinOp::Add, head, delta);
    let loc = sum.loc;
    let wraps = Parser::boolean(
        loc,
        EK::Bin(BinOp::Le, Box::new(capacity.clone()), Box::new(sum.clone())),
    );
    let wrapped = word(BinOp::Sub, sum.clone(), capacity);
    expr(loc, UINT, EK::Cond(Box::new(wraps), Box::new(wrapped), Box::new(sum)))
}

fn field(queue: &Expr, offset: u32) -> Expr {
    expr(queue.loc, UINT, EK::Member(Box::new(queue.clone()), offset))
}

fn store(queue: &Expr, offset: u32, value: Expr) -> Expr {
    let field = field(queue, offset);
    expr(queue.loc, UINT, EK::Assign(Box::new(field), Box::new(value)))
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn deque_method(
        &mut self,
        receiver: Expr,
        name: &str,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        self.check_memory_method(name)?;
        let (ty, loc) = (receiver.ty, receiver.loc);
        let Type::Record(id) = *self.prog.ty(ty) else {
            unreachable!()
        };
        let fields = &self.prog.records[id as usize].fields;
        let (head, len) = (fields[0].offset, fields[1].offset);
        let (cap, data, ptr_ty) = (fields[2].offset, fields[3].offset, fields[3].ty);
        let (name, return_slot) = match name {
            "push_front_mut" => ("push_front", true),
            "push_back_mut" => ("push_back", true),
            _ => (name, false),
        };
        let arg = match name {
            "get" | "get_mut" | "truncate" => Some(UINT),
            "push_front" | "push_back" => Some(
                self.prog
                    .pointee(ptr_ty)
                    .ok_or("VecDeque push requires buf.cap and buf.ptr offsets")?,
            ),
            _ => None,
        };
        let arg = if name == "extend" {
            if self.prog.pointee(ptr_ty) != Some(UCHAR) {
                return Err("VecDeque extension requires a known byte buffer".into());
            }
            let src = self.deque_source(&mut args, depth)?;
            Some(self.save("<VecDeque input slice>", src))
        } else if let Some(ty) = arg {
            let value = self.value_at(&mut args, Some(ty), depth + 1)?;
            args.eat(",");
            Some(self.save("<VecDeque argument>", value))
        } else {
            None
        };
        args.done()?;
        self.core_paths = true;
        let zero = expr(loc, UINT, EK::Const(0));
        // Borrow the place before evaluating the argument, then read the
        // descriptor. No operation consumes or duplicates its allocation.
        let ptr = self.borrow(receiver)?;
        let (save, ptr) = self.save("<VecDeque address>", ptr);
        let queue = expr(loc, ty, EK::Deref(Box::new(ptr)));
        let count = variant::member(&queue, UINT, len);
        let argument = arg.as_ref().map(|(_, value)| value.clone());
        let result = match name {
            "len" => count,
            "is_empty" => self.binary("==", count, zero)?,
            "truncate" => {
                // No elements need dropping. Even truncate(0) leaves the
                // head in place, and a larger bound leaves the length alone.
                let bound = argument.unwrap();
                let shorter = self.binary("<", bound.clone(), count)?;
                let done = expr(loc, VOID, EK::Const(0));
                self.branch(loc, shorter, sequence(store(&queue, len, bound), done.clone()), done)?
            }
            "clear" => {
                // The supported element types have no drop glue.
                let done = expr(loc, VOID, EK::Const(0));
                sequence(
                    store(&queue, len, zero.clone()),
                    sequence(store(&queue, head, zero), done),
                )
            }
            "capacity" | "front" | "front_mut" | "back" | "back_mut" | "get" | "get_mut" | "pop_front" | "pop_back"
            | "push_front" | "push_back" | "extend" => {
                if self.prog.pointee(ptr_ty).is_none() {
                    return Err("VecDeque access requires buf.cap and buf.ptr offsets".into());
                }
                let capacity = variant::member(&queue, UINT, cap);
                let buffer = Buffer {
                    base: variant::member(&queue, ptr_ty, data),
                    capacity: self.builtin("__builtin_rust.deque_capacity".into(), UINT, vec![capacity]),
                    head: variant::member(&queue, UINT, head),
                    len: count,
                };
                match name {
                    "capacity" => buffer.capacity,
                    "extend" => {
                        let (source, n) = self.array_parts(argument.unwrap())?;
                        let owner = expr(loc, self.prog.ptr_to(ty), EK::Addr(Box::new(queue.clone())));
                        let addr = expr(loc, self.prog.ptr_to(UINT), EK::Addr(Box::new(field(&queue, len))));
                        self.builtin(
                            "__builtin_rust.deque_extend".into(),
                            VOID,
                            vec![
                                source,
                                n,
                                owner,
                                addr,
                                buffer.capacity,
                                buffer.head,
                                buffer.base,
                                buffer.len,
                            ],
                        )
                    }
                    "pop_front" | "pop_back" => self.deque_pop(buffer, &queue, head, len, name == "pop_front")?,
                    "push_front" | "push_back" => self.deque_push(
                        buffer,
                        &queue,
                        (head, len),
                        name == "push_front",
                        argument.unwrap(),
                        return_slot,
                    )?,
                    _ => self.deque_get(buffer, name, argument)?,
                }
            }
            _ => return Err(format!("unsupported VecDeque method '{name}'")),
        };
        let result = if let Some((init, _)) = arg {
            sequence(init, result)
        } else {
            result
        };
        Ok(sequence(save, result))
    }

    /// A named byte slice copied in order. No general Iterator or
    /// Extend implementation is inferred from the method spelling.
    fn deque_source(&mut self, args: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        let mut input = *args;
        args.ident()?;
        input.t = &input.t[..1];
        let source = self.value_at(&mut input, None, depth + 1)?;
        input.done()?;
        if !byte_slice(self.prog, source.ty) {
            return Err("expected a byte slice for VecDeque extension".into());
        }
        for step in ["iter", "copied"] {
            self.check_memory_method(step)?;
            args.expect(".")?;
            args.expect(step)?;
            args.group("(")?.done()?;
        }
        args.eat(",");
        Ok(source)
    }

    fn deque_get(&mut self, buf: Buffer, name: &str, index: Option<Expr>) -> Result<Expr> {
        let loc = buf.base.loc;
        let zero = expr(loc, UINT, EK::Const(0));
        let (logical, valid) = if let Some(i) = index {
            (i.clone(), self.binary("<", i, buf.len)?)
        } else {
            let valid = self.binary("!=", buf.len.clone(), zero.clone())?;
            let i = if matches!(name, "back" | "back_mut") {
                word(BinOp::Sub, buf.len, expr(loc, UINT, EK::Const(1)))
            } else {
                zero
            };
            (i, valid)
        };
        let position = wrap_add(buf.head, logical, buf.capacity);
        let (elem, address) = self.deque_address(buf.base, position)?;
        let reference = memory::reference(self.prog, elem);
        self.optional_view(expr::cast(address, reference), valid)
    }

    fn deque_pop(&mut self, buf: Buffer, queue: &Expr, head: u32, len: u32, front: bool) -> Result<Expr> {
        let loc = queue.loc;
        let one = expr(loc, UINT, EK::Const(1));
        let present = self.binary("!=", buf.len.clone(), expr(loc, UINT, EK::Const(0)))?;
        let dec = store(queue, len, word(BinOp::Sub, buf.len.clone(), one.clone()));
        let (update, position) = if front {
            let (snapshot, old) = self.save("<VecDeque old head>", buf.head);
            let advance = store(queue, head, wrap_add(old.clone(), one, buf.capacity));
            (sequence(snapshot, sequence(advance, dec)), old)
        } else {
            // Read the new length after decrementing it.
            (dec, wrap_add(buf.head, buf.len, buf.capacity))
        };
        let (elem, address) = self.deque_address(buf.base, position)?;
        let item = self.load_pointee(loc, elem, address);
        self.optional_view(sequence(update, item), present)
    }

    fn deque_push(
        &mut self,
        buf: Buffer,
        queue: &Expr,
        (head, len): (u32, u32),
        front: bool,
        value: Expr,
        return_slot: bool,
    ) -> Result<Expr> {
        let loc = queue.loc;
        let one = expr(loc, UINT, EK::Const(1));
        let room = self.builtin(
            "__builtin_rust.deque_room".into(),
            VOID,
            vec![buf.len.clone(), buf.capacity.clone()],
        );
        let next_len = store(queue, len, word(BinOp::Add, buf.len.clone(), one.clone()));
        let (update, position) = if front {
            // VecDeque::wrap_sub(head, 1) wraps a machine word before
            // reducing the result modulo the capacity.
            let previous = word(BinOp::Sub, buf.head.clone(), one);
            let next_head = wrap_add(previous, buf.capacity.clone(), buf.capacity);
            (sequence(store(queue, head, next_head), next_len), buf.head)
        } else {
            let (snapshot, old) = self.save("<VecDeque old length>", buf.len);
            (sequence(snapshot, next_len), wrap_add(buf.head, old, buf.capacity))
        };
        let (elem, address) = self.deque_address(buf.base, position)?;
        let (destination, address) = self.save("<VecDeque slot>", address);
        let owner = expr(loc, self.prog.ptr_to(queue.ty), EK::Addr(Box::new(queue.clone())));
        let mut written = vec![owner, address.clone()];
        let ptr = self.prog.ptr_to(UINT);
        let address_of = |offset| expr(loc, ptr, EK::Addr(Box::new(field(queue, offset))));
        written.push(address_of(len));
        if front {
            written.push(address_of(head));
        }
        let slot = self.builtin("__builtin_rust.deque_slot".into(), VOID, written);
        // The mutable result borrows exactly the slot just written, even
        // if the head moved or the new tail wrapped around.
        let result = if return_slot {
            expr::cast(address.clone(), memory::reference(self.prog, elem))
        } else {
            expr(loc, VOID, EK::Const(0))
        };
        let place = expr(loc, elem, EK::Deref(Box::new(address)));
        let write = expr(loc, elem, EK::Assign(Box::new(place), Box::new(value)));
        Ok([room, update, destination, slot, write]
            .into_iter()
            .rev()
            .fold(result, |tail, effect| sequence(effect, tail)))
    }

    fn deque_address(&mut self, base: Expr, position: Expr) -> Result<(TypeId, Expr)> {
        let elem = self.prog.pointee(base.ty).unwrap();
        if memory::fixed(self.prog, elem).is_some() && !memory::numeric_array(self.prog, elem) {
            return Err("unsupported VecDeque array size".into());
        }
        let stride = self.prog.size_of(elem).ok_or("unknown VecDeque element size")?;
        Ok((elem, self.offset(base.loc, base, position, stride)))
    }
}

// Field reads through the saved receiver. They execute at the point of
// use, including after a pop changes the length.
struct Buffer {
    base: Expr,
    capacity: Expr,
    head: Expr,
    len: Expr,
}
