//! Rust references, array places, and checked indexing.

use super::*;

/// A thin Rust reference is distinct from a raw pointer. Neither type
/// by itself implies that another parameter cannot alias its storage.
pub(super) fn reference(prog: &mut Program, elem: TypeId) -> TypeId {
    if let Some(&ty) = prog.rust_refs.get(&elem) {
        return ty;
    }
    let pointer = prog.ptr_to(elem);
    let ty = prog.distinct_copy(pointer);
    prog.rust_refs.insert(elem, ty);
    ty
}

pub(super) fn is_ref(prog: &Program, ty: TypeId) -> bool {
    matches!(prog.types.get(ty as usize), Some(Type::Ptr(elem)) if prog.rust_refs.get(elem) == Some(&ty))
}

// The layout of a slice reference differs from the layout of a thin
// pointer. A private record keeps the pointer and length together across
// copies, assignments, and parameter passing. Neither word is an input
// inferred from the binary. The layout assumption is named on the verdict.
const SLICE: &str = "<Rust slice>";
const STRING: &str = "<Rust str>";
const ARRAY: &str = "<Rust array>";

fn field(name: &str, ty: TypeId, offset: u32) -> Field {
    Field {
        name: name.into(),
        ty,
        offset,
        bits: None,
        public: false,
        pointee_public: false,
    }
}

fn record(prog: &mut Program, name: &str, fields: Vec<Field>, size: u32, align: u32) -> TypeId {
    let id = prog.records.len() as u32;
    prog.records.push(Record {
        name: Some(name.into()),
        is_union: false,
        vector: false,
        fields,
        size,
        align,
        complete: true,
        zero_width: vec![],
        bit_runs: vec![],
        anon: vec![],
    });
    prog.intern(Type::Record(id))
}

pub(super) fn slice_type(prog: &mut Program, elem: TypeId) -> TypeId {
    let slice = prog.intern(Type::Array(elem, None));
    if let Some(&ty) = prog.rust_refs.get(&slice) {
        return ty;
    }
    let ptr = prog.ptr_to(elem);
    let fields = vec![field("data", ptr, 0), field("len", UINT, 4)];
    let ty = record(prog, SLICE, fields, 8, 4);
    prog.rust_refs.insert(slice, ty);
    ty
}

/// A str reference has the slice ABI. Keep its type distinct from &[u8]
/// so indexing and in-place operations retain UTF-8 boundaries.
pub(super) fn str_type(prog: &mut Program) -> TypeId {
    if let Some(id) = prog.records.iter().position(|r| r.name.as_deref() == Some(STRING)) {
        return prog.intern(Type::Record(id as u32));
    }
    let ptr = prog.ptr_to(UCHAR);
    record(prog, STRING, vec![field("data", ptr, 0), field("len", UINT, 4)], 8, 4)
}

pub(super) fn is_str(prog: &Program, ty: TypeId) -> bool {
    matches!(prog.types.get(ty as usize), Some(Type::Record(id)) if prog.records[*id as usize].name.as_deref() == Some(STRING))
}

pub(super) fn slice_elem(prog: &Program, ty: TypeId) -> Option<TypeId> {
    let Type::Record(id) = *prog.types.get(ty as usize)? else {
        return None;
    };
    let record = &prog.records[id as usize];
    if !matches!(record.name.as_deref(), Some(SLICE | STRING)) {
        return None;
    }
    prog.pointee(record.fields[0].ty)
}

/// The pointer layout erases mutability. Require an explicit borrow
/// in the parameter spelling. For slices also check the primitive element
/// type, excluding aliases, wrappers and interior mutability.
pub(super) fn input_borrow(
    prog: &Program,
    names: &Names,
    module: &str,
    ty: TypeId,
    mut src: Cursor<'_>,
) -> Option<bool> {
    src.expect("&").ok()?;
    if src.peek().starts_with('\'') {
        src.next().ok()?;
    }
    let mutable = src.eat("mut");
    if is_ref(prog, ty) && matches!(prog.ty(prog.pointee(ty)?), Type::Record(_)) {
        return Some(mutable);
    }
    let elem = slice_elem(prog, ty)?;
    if is_str(prog, ty) {
        return (src.eat("str") && src.t.is_empty()).then_some(mutable);
    }
    let mut slice = src.group("[").ok()?;
    let name = slice.ident().ok()?;
    // A generic specialization can supply the primitive element. Only
    // accept its binding in this module, and still check the exact ID.
    let builtin = |n| primitive(n).or_else(|| names.types.wide_type(n));
    let primitive = builtin(name).or_else(|| {
        let path = modules::join(module, name);
        if !names.primitive_params.contains(&path) {
            return None;
        }
        builtin(names.primitive_names.get(&path)?.as_str())
    })?;
    (slice.t.is_empty() && src.t.is_empty() && primitive == elem).then_some(mutable)
}

pub(super) fn length(c: &mut Tokens<'_, '_>, names: &Names, module: &str) -> Result<u32> {
    simple_length(c, names, module).map(|(n, _)| n)
}

pub(super) fn simple_length(c: &mut Tokens<'_, '_>, names: &Names, module: &str) -> Result<(u32, bool)> {
    if !c.peek().starts_with(|ch: char| ch.is_ascii_digit()) {
        let path = if c.peek() == "<" {
            c.qualified_item(names, module, associated::Kind::Value)?
        } else {
            let mut name = c.ident()?.to_owned();
            if c.peek() != "::"
                && let Some(value) = names.block.constants.get(&name)
            {
                let Some(constant::Value {
                    ty: UINT,
                    bits: n,
                    core_paths,
                }) = value.as_ref().and_then(constant::Item::scalar)
                else {
                    return Err("expected usize block constant".into());
                };
                return Ok((u32::try_from(n).map_err(|_| "array length exceeds usize")?, core_paths));
            }
            let path = loop {
                if !c.eat("::") {
                    break names.resolve(module, &name)?;
                }
                if c.peek() == "<" {
                    let owner = impls::concrete_path(c, names, module, &names.resolve(module, &name)?)?;
                    c.expect("::")?;
                    break modules::join(&owner, c.ident()?);
                }
                name = modules::join(&name, c.ident()?);
            };
            names.associated_path(module, &name, path, associated::Kind::Value)?
        };
        let Some(constant::Value {
            ty: UINT,
            bits: n,
            core_paths,
        }) = names.constant(&path)?.and_then(|v| v.scalar())
        else {
            return Err("expected usize constant".into());
        };
        return Ok((u32::try_from(n).map_err(|_| "array length exceeds usize")?, core_paths));
    }
    let loc = c.loc();
    let literal = c.next()?;
    let n = super::expr::literal(loc, literal, &names.types)?;
    if n.ty != expr::INFER && !literal.ends_with("usize") {
        return Err("expected a usize length".into());
    }
    let EK::Const(v) = n.kind else {
        return Err("expected array length".into());
    };
    Ok((u32::try_from(v).map_err(|_| "array length exceeds usize")?, false))
}

/// Rust arrays are ordinary values. A one-member record gives them
/// exactly the element layout, with the existing aggregate copy rules
/// and without C's array-to-pointer decay at assignment and call sites.
pub(super) fn array_type(prog: &mut Program, elem: TypeId, len: u32) -> Result<TypeId> {
    let data = prog.intern(Type::Array(elem, Some(len)));
    let size = prog
        .size_of(data)
        .filter(|&n| n <= i32::MAX as u32)
        .ok_or("Rust array is too large")?;
    if let Some(&t) = prog.rust_arrays.get(&data) {
        return Ok(t);
    }
    let ty = record(prog, ARRAY, vec![field("elements", data, 0)], size, prog.align_of(elem));
    prog.rust_arrays.insert(data, ty);
    Ok(ty)
}

pub(super) fn fixed(prog: &Program, ty: TypeId) -> Option<(TypeId, u32)> {
    let Type::Record(id) = *prog.types.get(ty as usize)? else {
        return None;
    };
    let r = &prog.records[id as usize];
    if r.name.as_deref() != Some(ARRAY) {
        return None;
    }
    match *prog.ty(r.fields[0].ty) {
        Type::Array(elem, Some(n)) => Some((elem, n)),
        _ => None,
    }
}

// A repeated initializer must not expand arbitrarily large source
// constants into IR. Array references do not need such an expansion.
pub(super) const MAX_ELEMENTS: u32 = 16_384;

pub(super) fn infers_destination(name: &str) -> bool {
    slice_transfer(name) || matches!(name, "fill" | "fill_with")
}

fn slice_transfer(name: &str) -> bool {
    matches!(name, "copy_from_slice" | "clone_from_slice" | "swap_with_slice")
}

// An ordinary load of these arrays preserves all bits. Do not extend
// raw casts to arrays whose elements have restricted valid values.
pub(super) fn numeric_array(prog: &Program, ty: TypeId) -> bool {
    fixed(prog, ty).is_some_and(|(elem, n)| {
        (1..=MAX_ELEMENTS).contains(&n)
            && (expr::integer(elem) || matches!(elem, FLOAT | DOUBLE) || wide::is_wide(prog, elem))
    })
}

// Even an identity conversion such as x.to_le() is a value, while (x)
// and *p are places. A lowered load alone cannot distinguish these cases.
pub(super) fn place_operand(mut source: Cursor<'_>) -> Result<bool> {
    while source.peek() == "(" {
        let mut scan = source;
        let inner = scan.group("(")?;
        if !scan.t.is_empty() {
            break;
        }
        source = inner;
    }
    if source.peek() != "*" && source.t.last().is_some_and(|t| matches!(t.text, ")" | "}" | "?")) {
        return Ok(false);
    }
    while !source.t.is_empty() {
        if source.eat("as") {
            return Ok(false);
        }
        if matches!(source.peek(), "(" | "[" | "{") {
            source.group(source.peek())?;
        } else {
            source.next()?;
        }
    }
    Ok(true)
}

fn expr(loc: Loc, ty: TypeId, kind: EK) -> Expr {
    Expr { loc, ty, kind }
}

pub(super) fn checked(index: Expr, len: Expr, allow_end: bool) -> Expr {
    expr(
        index.loc,
        UINT,
        EK::Bin(BinOp::CheckedIndex { allow_end }, Box::new(index), Box::new(len)),
    )
}

// A private array initialized entirely with constants has no observable
// effects. Only use small tables to bound the size of the conditional tree.
fn literal_table<'a>(prog: &Program, base: &'a Expr) -> Option<&'a [(u32, Expr)]> {
    let EK::Cast(address) = &base.kind else { return None };
    let EK::Addr(array) = &address.kind else { return None };
    let EK::Compound { items, .. } = &array.kind else {
        return None;
    };
    let (elem, n) = fixed(prog, array.ty)?;
    let stride = prog.size_of(elem)?;
    (prog.is_arith(elem)
        && (1..=256).contains(&n)
        && items.len() == n as usize
        && items.iter().enumerate().all(|(i, (offset, item))| {
            *offset == i as u32 * stride && item.ty == elem && matches!(item.kind, EK::Const(_))
        }))
    .then_some(items)
}

impl<'a> Parser<'_, 'a> {
    /// Supply the expected element type only when the entire expression
    /// is an array literal or a borrow of one. An index, method or cast
    /// applied to the literal can have an unrelated result type.
    pub(super) fn expected_array(
        &mut self,
        c: &mut Cursor<'a>,
        ty: TypeId,
        mut depth: usize,
        tail: bool,
    ) -> Result<Option<Expr>> {
        let (elem, borrowed) = if let Some((elem, _)) = fixed(self.prog, ty) {
            (elem, false)
        } else if let Some(elem) = slice_elem(self.prog, ty).filter(|_| !is_str(self.prog, ty)) {
            (elem, true)
        } else if is_ref(self.prog, ty)
            && let Some((elem, _)) = fixed(self.prog, self.prog.pointee(ty).unwrap())
        {
            (elem, true)
        } else {
            return Ok(None);
        };
        let mut scan = *c;
        let mut parens = 0;
        let mut borrow = false;
        loop {
            if scan.eat("(") {
                parens += 1;
            } else if !borrow && scan.eat("&") {
                scan.eat("mut");
                borrow = true;
            } else {
                break;
            }
            depth += 1;
            if depth > 64 {
                return Err("expression nesting limit".into());
            }
        }
        if borrow != borrowed || scan.peek() != "[" {
            return Ok(None);
        }
        let mut end = scan;
        end.group("[")?;
        if !(0..parens).all(|_| end.eat(")")) || expr::precedence(end.peek()) != 0 || tail && !end.t.is_empty() {
            return Ok(None);
        }
        let array = self.array_literal(&mut scan, Some(elem), depth)?;
        *c = end;
        Ok(Some(if !borrow {
            array
        } else if let EK::Comma(before, value) = array.kind {
            // A zero-length repetition still evaluates its operand once.
            block_expr::sequence(*before, self.borrow(*value)?)
        } else {
            self.borrow(array)?
        }))
    }

    pub(super) fn array_literal(&mut self, c: &mut Cursor<'a>, expected: Option<TypeId>, depth: usize) -> Result<Expr> {
        let loc = c.loc();
        let mut list = c.group("[")?;
        let mut values = Vec::new();
        let mut repeat = None;
        while !list.t.is_empty() {
            values.push(self.parse_expr(&mut list, 1, depth + 1)?);
            if values.len() == 1 && list.eat(";") {
                repeat = Some(self.array_length(list)?);
                break;
            }
            if !list.eat(",") {
                list.done()?;
            }
        }
        let n = repeat.unwrap_or(values.len() as u32);
        if n > MAX_ELEMENTS {
            return Err("Rust array initializer exceeds expansion limit".into());
        }
        let elem = expected.or_else(|| {
            values
                .iter()
                .find_map(|v| self.prog.types.get(v.ty as usize).map(|_| v.ty))
        });
        let Some(elem) = elem else {
            if values.is_empty() || !values.iter().all(|v| infer::untyped(v.ty)) {
                return Err("Rust array needs an element type".into());
            }
            // Before a later use fixes the element type there is no stride
            // or storage. Keep each expression once with its repetition count.
            let items = values.into_iter().map(|x| (repeat.unwrap_or(1), x)).collect();
            return Ok(expr(
                loc,
                expr::INFER_ARRAY,
                EK::Compound {
                    var: u32::MAX,
                    zero: false,
                    items,
                },
            ));
        };
        self.array_values(loc, elem, values, repeat)
    }

    pub(super) fn array_values(
        &mut self,
        loc: Loc,
        elem: TypeId,
        mut values: Vec<Expr>,
        repeat: Option<u32>,
    ) -> Result<Expr> {
        let n = repeat.unwrap_or(values.len() as u32);
        let owned = drops::needs_drop(self.prog, &self.names, elem);
        if owned {
            self.names.types.require_borrow(self.prog, elem)?;
            if n == 0 || n as usize >= drops::MAX_OWNERS || repeat.is_some_and(|n| n != 1) {
                return Err("unsupported Rust guard array length or repetition".into());
            }
        } else if !self.prog.is_arith(elem) && !wide::is_wide(self.prog, elem) {
            return Err("unsupported Rust array element type".into());
        }
        let stride = self.prog.size_of(elem).unwrap();
        let ty = array_type(self.prog, elem, n)?;
        let mut items = Vec::with_capacity(n as usize);
        let mut before = None;
        if let Some(n) = repeat.filter(|_| !owned) {
            let value = self.resolve(values.pop().unwrap(), elem)?;
            // The operand is evaluated exactly once, even for [f(); 0].
            // Keep one copy of its expression regardless of the repetition count.
            if n == 0 {
                before = Some(value);
            } else if matches!(value.kind, EK::Const(_) | EK::FConst(_)) {
                items.extend((0..n).map(|i| (i * stride, value.clone())));
            } else {
                let id = self.locals.len() as u32;
                self.locals.push(Local {
                    name: "<repeat>".into(),
                    ty: elem,
                });
                let place = || Box::new(expr(loc, elem, EK::Local(id)));
                items.push((0, expr(loc, elem, EK::Assign(place(), Box::new(value)))));
                items.extend((1..n).map(|i| (i * stride, expr(loc, elem, EK::Load(place())))));
            }
        } else {
            for (i, v) in values.into_iter().enumerate() {
                items.push((i as u32 * stride, self.resolve(v, elem)?));
            }
        }
        if owned {
            // Keep earlier aggregate values stable while later elements
            // are evaluated, just as for a struct constructor.
            return Ok(self.aggregate(loc, ty, items));
        }
        let var = self.locals.len() as u32;
        self.locals.push(Local {
            name: "<array>".into(),
            ty,
        });
        let place = expr(
            loc,
            ty,
            EK::Compound {
                var,
                zero: false,
                items,
            },
        );
        let value = expr(loc, ty, EK::Load(Box::new(place)));
        Ok(match before {
            Some(v) => expr(loc, ty, EK::Comma(Box::new(v), Box::new(value))),
            None => value,
        })
    }

    pub(super) fn check_tuple_temporary(&self, value: &Expr) -> Result<()> {
        // Even a ref binding on a tuple literal can refer to a promoted
        // static. A temporary containing a local stays in the current frame.
        if types::is_tuple(self.prog, value.ty) && !infer::reads_local(value) {
            return Err("possibly promoted Rust tuple constant".into());
        }
        Ok(())
    }

    pub(super) fn borrow_operand(&mut self, x: Expr, source: Cursor<'_>) -> Result<Expr> {
        if types::is_tuple(self.prog, x.ty) {
            self.check_tuple_temporary(&x)?;
            if !matches!(x.kind, EK::Load(_)) || !place_operand(source)? {
                let (init, read) = self.save("<borrowed tuple>", x);
                return Ok(block_expr::sequence(init, self.borrow(read)?));
            }
        }
        if self.byte_number(x.ty) && (!matches!(x.kind, EK::Load(_)) || !place_operand(source)?) {
            // A borrow of a computed number refers to its own temporary.
            // Keep the computation in source order and evaluate it once.
            // A constant expression may be promoted to static storage.
            if !infer::reads_local(&x) {
                return Err("possibly promoted Rust numeric constant".into());
            }
            let (init, read) = self.save("<borrowed number>", x);
            return Ok(block_expr::sequence(init, self.borrow(read)?));
        }
        self.borrow(x)
    }

    pub(super) fn borrow(&mut self, x: Expr) -> Result<Expr> {
        let EK::Load(place) = x.kind else {
            return Err("expected a place to borrow".into());
        };
        if self.prog.types.get(x.ty as usize).is_none() {
            return Err("borrowing a local needs a known type".into());
        }
        if self.prog.is_ptr(x.ty)
            || slice_elem(self.prog, x.ty).is_some()
            || option::payload(self.prog, x.ty).is_some()
            || self.prog.rust_polls.contains_key(&x.ty)
        {
            return Err("nested Rust references".into());
        }
        self.local_borrow_layout(x.ty)?;
        let mut base = &*place;
        while let EK::Member(parent, _) = &base.kind {
            if types::is_tuple(self.prog, parent.ty) {
                self.local_borrow_layout(parent.ty)?;
            }
            base = parent;
        }
        let ty = reference(self.prog, x.ty);
        self.prog.strict_aliasing_off = true;
        Ok(expr(x.loc, ty, EK::Addr(place)))
    }

    pub(super) fn is_array(&self, ty: TypeId) -> bool {
        let ty = match self.prog.types.get(ty as usize) {
            Some(Type::Ptr(elem)) if is_ref(self.prog, ty) => *elem,
            _ => ty,
        };
        fixed(self.prog, ty).is_some() || slice_elem(self.prog, ty).is_some() && !is_str(self.prog, ty)
    }

    pub(super) fn as_slice_value(&mut self, array: Expr) -> Result<Expr> {
        let (data, len) = self.array_parts(array)?;
        Ok(self.slice_value(data, len))
    }

    pub(super) fn slice_value(&mut self, data: Expr, len: Expr) -> Expr {
        self.prog.strict_aliasing_off = true;
        let loc = data.loc;
        let elem = self.prog.pointee(data.ty).unwrap();
        let ty = slice_type(self.prog, elem);
        let var = self.locals.len() as u32;
        self.locals.push(Local {
            name: "<slice>".into(),
            ty,
        });
        let place = expr(
            loc,
            ty,
            EK::Compound {
                var,
                zero: false,
                items: vec![(0, data), (4, len)],
            },
        );
        expr(loc, ty, EK::Load(Box::new(place)))
    }

    /// Get the pointer to element 0 and the length. Array expressions
    /// still name places here. Loading them as scalars would lose bytes.
    pub(super) fn array_parts(&mut self, x: Expr) -> Result<(Expr, Expr)> {
        let loc = x.loc;
        if let Some(elem) = slice_elem(self.prog, x.ty) {
            let EK::Load(place) = x.kind else {
                // A call or conditional has no single place. Save the
                // view before selecting its pointer and length.
                let (save, read) = self.save("<slice view>", x);
                let (data, len) = self.array_parts(read)?;
                return Ok((block_expr::sequence(save, data), len));
            };
            // The data pointer is always evaluated first. For a temporary
            // slice, this initializes both fields exactly once.
            fn stored(place: &Expr) -> Result<Box<Expr>> {
                let kind = match &place.kind {
                    EK::Local(var) | EK::Compound { var, .. } => EK::Local(*var),
                    EK::Global(id) => EK::Global(*id),
                    EK::Member(parent, offset) => EK::Member(stored(parent)?, *offset),
                    _ => return Err("expected a slice local, field or parameter".into()),
                };
                Ok(Box::new(expr(place.loc, place.ty, kind)))
            }
            let field = |base, ty, offset| {
                let lv = expr(loc, ty, EK::Member(base, offset));
                expr(loc, ty, EK::Load(Box::new(lv)))
            };
            let stored = stored(&place)?;
            return Ok((field(place, self.prog.ptr_to(elem), 0), field(stored, UINT, 4)));
        }
        let (array, base) = if is_ref(self.prog, x.ty) {
            (self.prog.pointee(x.ty).unwrap(), x)
        } else if let EK::Load(place) = x.kind {
            let ptr = self.prog.ptr_to(x.ty);
            (x.ty, expr(loc, ptr, EK::Addr(place)))
        } else {
            return Err("expected array place".into());
        };
        let (elem, len) = fixed(self.prog, array).ok_or("expected fixed-size array")?;
        if drops::needs_drop(self.prog, &self.names, elem) {
            return Err("unsupported Rust guard array view".into());
        }
        let ptr = self.prog.ptr_to(elem);
        let data = expr(loc, ptr, EK::Cast(Box::new(base)));
        let count = expr(loc, UINT, EK::Const(u64::from(len)));
        Ok((data, count))
    }

    /// Convert an inclusive endpoint to a half-open bound only after
    /// checking it, so ..=usize::MAX cannot wrap to the empty range.
    fn range_end(&mut self, c: &mut Cursor<'a>, len: Expr, depth: usize) -> Result<Expr> {
        let loc = c.loc();
        let inclusive = c.eat("..=");
        if !inclusive {
            c.expect("..")?;
            if matches!(c.peek(), "" | ",") {
                return Ok(len);
            }
        }
        let value = self.parse_expr(c, 1, depth)?;
        let end = self.resolve(value, UINT)?;
        Ok(if inclusive {
            let i = checked(end, len, false);
            let one = expr(loc, UINT, EK::Const(1));
            expr(loc, UINT, EK::Bin(BinOp::Add, Box::new(i), Box::new(one)))
        } else {
            checked(end, len, true)
        })
    }

    /// A range denotes a slice place. Its representation already includes
    /// the reference, so a surrounding & or &mut must not borrow it twice.
    pub(super) fn subscript(
        &mut self,
        x: Expr,
        mut sub: Cursor<'a>,
        depth: usize,
        borrow: Option<bool>,
    ) -> Result<(Expr, bool)> {
        let string = is_str(self.prog, x.ty);
        let loc = sub.loc();
        let range = |s: &str| matches!(s, ".." | "..=");
        let start = if range(sub.peek()) {
            expr(loc, UINT, EK::Const(0))
        } else {
            let value = self.parse_expr(&mut sub, 1, depth)?;
            if !range(sub.peek()) {
                sub.done()?;
                return Ok((self.index(x, value)?, false));
            }
            self.resolve(value, UINT)?
        };
        let element = borrow.and_then(|_| self.borrowed_element(&x));
        let (base, len) = self.array_parts(x)?;
        let end = self.range_end(&mut sub, len.clone(), depth)?;
        sub.done()?;

        // The pointer field evaluates and saves both bounds once, in
        // source order. The length field then uses those very same values.
        let (lo, start) = self.save("<slice operand>", start);
        let (hi, end) = self.save("<slice operand>", end);
        let index = checked(start.clone(), end.clone(), true);
        let index = expr(loc, UINT, EK::Comma(Box::new(hi), Box::new(index)));
        let index = expr(loc, UINT, EK::Comma(Box::new(lo), Box::new(index)));
        if string {
            self.prog.strict_aliasing_off = true;
            let data = self.builtin(
                "__builtin_rust.bytes.str_slice".into(),
                base.ty,
                vec![base, len, index, end.clone()],
            );
            let count = expr(loc, UINT, EK::Bin(BinOp::Sub, Box::new(end), Box::new(start)));
            let ty = str_type(self.prog);
            return Ok((self.aggregate(loc, ty, vec![(0, data), (4, count)]), true));
        }
        let elem = self.prog.pointee(base.ty).unwrap();
        let stride = self.prog.size_of(elem).ok_or("unknown slice stride")?;
        let data = self.offset(loc, base, index, stride);
        let count = expr(loc, UINT, EK::Bin(BinOp::Sub, Box::new(end), Box::new(start)));
        let view = self.slice_value(data, count);
        if let (Some(mutable), Some(element)) = (borrow, element) {
            self.remember_slice(&view, mutable, element);
        }
        Ok((view, true))
    }

    fn const_array(&self, x: &Expr) -> Option<(TypeId, u32)> {
        fixed(self.prog, x.ty).or_else(|| string::literal_data(self.prog, x).map(|data| (UCHAR, data.len() as u32)))
    }

    pub(super) fn index(&mut self, x: Expr, index: Expr) -> Result<Expr> {
        let loc = x.loc;
        if !self.is_array(x.ty) {
            return Err("expected an array or slice".into());
        }
        if self.generics.is_none()
            && let Some((elem, _)) = self.const_array(&x)
        {
            // The isolated evaluator works on array values. Keep the
            // subscript as a place, without forming a machine address.
            let index = self.resolve(index, UINT)?;
            let place = expr(loc, elem, EK::PtrAdd(Box::new(x), Box::new(index), 0));
            return Ok(expr(loc, elem, EK::Load(Box::new(place))));
        }
        if let Some((elem, len)) = fixed(self.prog, x.ty)
            && drops::needs_drop(self.prog, &self.names, elem)
        {
            // Retain the original storage and owner through a constant
            // subscript, exactly as for a field of a live local.
            let EK::Load(place) = x.kind else {
                return Err("expected Rust guard array place".into());
            };
            let EK::Const(i) = self.resolve(index, UINT)?.kind else {
                return Err("expected constant Rust guard array index".into());
            };
            if i >= u64::from(len) {
                return Err("array index out of bounds".into());
            }
            let stride = self.prog.size_of(elem).ok_or("unknown Rust guard size")?;
            let item = expr(loc, elem, EK::Member(place, i as u32 * stride));
            return Ok(expr(loc, elem, EK::Load(Box::new(item))));
        }
        let (base, len) = self.array_parts(x)?;
        let ty = self.prog.pointee(base.ty).unwrap();
        let stride = self.prog.size_of(ty).ok_or("unknown array stride")?;
        let index = self.resolve(index, UINT)?;
        let index = match (&index.kind, &len.kind) {
            (EK::Const(i), EK::Const(n)) if i < n => index,
            (EK::Const(_), EK::Const(_)) => return Err("array index out of bounds".into()),
            _ => checked(index, len, false),
        };
        self.prog.strict_aliasing_off = true;
        let offset = if literal_table(self.prog, &base).is_some() && !self.effects(&index) {
            expr(loc, base.ty, EK::PtrAdd(Box::new(base), Box::new(index), stride))
        } else {
            self.offset(loc, base, index, stride)
        };
        let place = expr(loc, ty, EK::Deref(Box::new(offset)));
        Ok(expr(loc, ty, EK::Load(Box::new(place))))
    }

    /// Select a value from a fully initialized table. A symbolic load
    /// through a local address can otherwise retain an indeterminate
    /// fallback even when the index has been checked. Wait until after
    /// parsing borrows and assignments, which require the actual place.
    pub(super) fn table_read(&mut self, value: &Expr) -> Option<Expr> {
        fn select(items: &[(u32, Expr)], start: usize, index: &Expr) -> Expr {
            if let [(_, item)] = items {
                return item.clone();
            }
            let mid = items.len() / 2;
            let left = select(&items[..mid], start, index);
            let right = select(&items[mid..], start + mid, index);
            let bound = expr(index.loc, UINT, EK::Const((start + mid) as u64));
            let test = expr(
                index.loc,
                BOOL,
                EK::Bin(BinOp::Lt, Box::new(index.clone()), Box::new(bound)),
            );
            expr(
                index.loc,
                left.ty,
                EK::Cond(Box::new(test), Box::new(left), Box::new(right)),
            )
        }
        let EK::Load(place) = &value.kind else { return None };
        let EK::Deref(offset) = &place.kind else { return None };
        let EK::PtrAdd(base, index, stride) = &offset.kind else {
            return None;
        };
        let items = literal_table(self.prog, base)?;
        if items[0].1.ty != value.ty || *stride != self.prog.size_of(value.ty)? {
            return None;
        }
        if let EK::Const(i) = index.kind {
            return items.get(i as usize).map(|(_, item)| item.clone());
        }
        let EK::Bin(BinOp::CheckedIndex { allow_end: false }, _, len) = &index.kind else {
            return None;
        };
        if !matches!(len.kind, EK::Const(n) if n == items.len() as u64) {
            return None;
        }
        let (save, read) = self.save("<table index>", (**index).clone());
        Some(block_expr::sequence(save, select(items, 0, &read)))
    }

    /// Evaluate the receiver before the midpoint. The checked methods
    /// have an absent branch where neither view is constructed.
    fn split_at(&mut self, x: Expr, mid: Expr, optional: bool) -> Result<Expr> {
        let loc = x.loc;
        let ty = x.ty;
        let (base, len) = self.array_parts(x)?;
        let (data_init, base) = self.save("<slice data>", base);
        let (len_init, len) = self.save("<slice length>", len);
        let mid = if optional { mid } else { checked(mid, len.clone(), true) };
        let (mid_init, mid) = self.save("<slice midpoint>", mid);
        let string = is_str(self.prog, ty);
        let valid = if optional {
            let fits = self.binary("<=", mid.clone(), len.clone())?;
            Some(if string {
                let boundary = self.builtin(
                    "__builtin_rust.bytes.is_char_boundary".into(),
                    BOOL,
                    vec![base.clone(), len.clone(), mid.clone()],
                );
                self.binary("&&", fits, boundary)?
            } else {
                fits
            })
        } else {
            None
        };
        self.prog.strict_aliasing_off = true;
        let count = expr(
            loc,
            UINT,
            EK::Bin(BinOp::Sub, Box::new(len.clone()), Box::new(mid.clone())),
        );
        let (left, right) = if string {
            let left = self.aggregate(loc, ty, vec![(0, base.clone()), (4, mid.clone())]);
            let address = self.builtin(
                "__builtin_rust.bytes.str_slice".into(),
                base.ty,
                vec![base, len.clone(), mid, len],
            );
            (left, self.aggregate(loc, ty, vec![(0, address), (4, count)]))
        } else {
            let elem = self.prog.pointee(base.ty).unwrap();
            let stride = self.prog.size_of(elem).ok_or("unknown array stride")?;
            let left = self.slice_value(base.clone(), mid.clone());
            let addr = self.offset(loc, base, mid, stride);
            (left, self.slice_value(addr, count))
        };
        let pair = self.tuple(loc, vec![left, right])?;
        let result = match valid {
            Some(valid) => self.optional_view(pair, valid)?,
            None => pair,
        };
        Ok(block_expr::sequence(
            data_init,
            block_expr::sequence(len_init, block_expr::sequence(mid_init, result)),
        ))
    }

    pub(super) fn optional_view(&mut self, view: Expr, valid: Expr) -> Result<Expr> {
        let (loc, ty) = (view.loc, view.ty);
        let some = self.make_option(loc, ty, Some(view))?;
        let none = self.make_option(loc, ty, None)?;
        self.branch(loc, valid, some, none)
    }

    /// Both views borrow the same storage. Only the complete chunks
    /// change element type. For as_rchunks the short remainder comes
    /// first, and the chunks after it stay in their original order.
    pub(super) fn chunk_views(&mut self, x: Expr, n: u32, reverse: bool) -> Result<Expr> {
        let loc = x.loc;
        let (base, len) = self.array_parts(x)?;
        let elem = self.prog.pointee(base.ty).unwrap();
        let chunk = array_type(self.prog, elem, n)?;
        if !numeric_array(self.prog, chunk) {
            return Err("expected a nonempty numeric Rust chunk".into());
        }
        let stride = self.prog.size_of(elem).unwrap();
        let (init_data, data) = self.save("<slice data>", base);
        let (init_len, len) = self.save("<slice length>", len);
        let width = expr(loc, UINT, EK::Const(u64::from(n)));
        let count = self.binary("/", len.clone(), width.clone())?;
        // Keep the low bits visible in addresses. For a power-of-two
        // width, expanding len % n into len - (len / n) * n can make
        // disjoint stores through the two views hard to distinguish.
        let remainder = if n.is_power_of_two() {
            self.binary("&", len.clone(), expr(loc, UINT, EK::Const(u64::from(n - 1))))?
        } else {
            self.binary("%", len.clone(), width)?
        };
        let (groups, rest) = if reverse {
            (self.offset(loc, data.clone(), remainder.clone(), stride), data)
        } else {
            let used = expr(
                loc,
                UINT,
                EK::Bin(BinOp::Sub, Box::new(len), Box::new(remainder.clone())),
            );
            (data.clone(), self.offset(loc, data, used, stride))
        };
        let groups = expr::cast(groups, self.prog.ptr_to(chunk));
        let groups = self.slice_value(groups, count);
        let rest = self.slice_value(rest, remainder);
        let views = if reverse {
            vec![rest, groups]
        } else {
            vec![groups, rest]
        };
        let pair = self.tuple(loc, views)?;
        Ok(block_expr::sequence(init_data, block_expr::sequence(init_len, pair)))
    }

    /// Return a reference to an element or fixed-size chunk, optionally
    /// paired with the rest of the slice. The size check guards both
    /// subtraction and pointer arithmetic, including on an empty slice.
    pub(super) fn end_view(&mut self, x: Expr, name: &str, chunk: Option<u32>) -> Result<Expr> {
        let loc = x.loc;
        let (base, len) = self.array_parts(x)?;
        let (init_data, data) = self.save("<slice data>", base);
        let (init_len, len) = self.save("<slice length>", len);
        let elem = self.prog.pointee(data.ty).unwrap();
        let stride = self.prog.size_of(elem).ok_or("unknown slice stride")?;
        let target = match chunk {
            Some(n) => array_type(self.prog, elem, n)?,
            None => elem,
        };
        let count = expr(loc, UINT, EK::Const(u64::from(chunk.unwrap_or(1))));
        let fits = self.binary("<=", count.clone(), len.clone())?;
        let remaining = expr(loc, UINT, EK::Bin(BinOp::Sub, Box::new(len), Box::new(count.clone())));
        let last = name.contains("last");
        let at = if last {
            self.offset(loc, data.clone(), remaining.clone(), stride)
        } else {
            data.clone()
        };
        self.prog.strict_aliasing_off = true;
        let item = expr::cast(at, reference(self.prog, target));
        let view = if name.starts_with("split_") {
            let start = if last {
                data
            } else {
                self.offset(loc, data, count, stride)
            };
            let rest = self.slice_value(start, remaining);
            // split_last returns (last, rest), split_last_chunk returns (rest, last).
            let parts = if last && chunk.is_some() {
                vec![rest, item]
            } else {
                vec![item, rest]
            };
            self.tuple(loc, parts)?
        } else {
            item
        };
        let result = self.optional_view(view, fits)?;
        Ok(block_expr::sequence(init_data, block_expr::sequence(init_len, result)))
    }

    /// The receiver is saved before both bounds, which must be evaluated
    /// even when the start is invalid. Only construct an in-bounds view.
    fn range_lookup(
        &mut self,
        data: Expr,
        len: Expr,
        string: bool,
        start: Expr,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let loc = start.loc;
        let inclusive = args.eat("..=");
        if !inclusive {
            args.expect("..")?;
        }
        let end = if !inclusive && matches!(args.peek(), "" | ",") {
            len.clone()
        } else {
            self.value_at(&mut args, Some(UINT), depth + 1)?
        };
        args.eat(",");
        args.done()?;
        let (lo_init, lo) = self.save("<slice start>", start);
        let (hi_init, hi) = self.save("<slice end>", end);
        let fits = self.binary(if inclusive { "<" } else { "<=" }, hi.clone(), len.clone())?;
        // Increment an inclusive end only after checking it, so
        // usize::MAX always gives None, even for an empty range.
        let hi = if inclusive {
            let one = expr(loc, UINT, EK::Const(1));
            expr(loc, UINT, EK::Bin(BinOp::Add, Box::new(hi), Box::new(one)))
        } else {
            hi
        };
        let ordered = self.binary("<=", lo.clone(), hi.clone())?;
        let mut valid = self.binary("&&", fits, ordered)?;
        self.prog.strict_aliasing_off = true;
        let (address, ty) = if string {
            for endpoint in [lo.clone(), hi.clone()] {
                let boundary = self.builtin(
                    "__builtin_rust.bytes.is_char_boundary".into(),
                    BOOL,
                    vec![data.clone(), len.clone(), endpoint],
                );
                valid = self.binary("&&", valid, boundary)?;
            }
            // Ordinary string slicing also enforces the first-byte
            // invariant when a boundary is at the beginning.
            let address = self.builtin(
                "__builtin_rust.bytes.str_slice".into(),
                data.ty,
                vec![data, len, lo.clone(), hi.clone()],
            );
            (address, str_type(self.prog))
        } else {
            let elem = self.prog.pointee(data.ty).unwrap();
            let stride = self.prog.size_of(elem).ok_or("unknown slice stride")?;
            let address = self.offset(loc, data, lo.clone(), stride);
            (address, slice_type(self.prog, elem))
        };
        let count = expr(loc, UINT, EK::Bin(BinOp::Sub, Box::new(hi), Box::new(lo)));
        let view = self.aggregate(loc, ty, vec![(0, address), (4, count)]);
        let value = self.optional_view(view, valid)?;
        Ok(block_expr::sequence(lo_init, block_expr::sequence(hi_init, value)))
    }

    /// Unlike indexing, an absent item is None. Build the pointer only
    /// on the in-range path, and never read an element just to form Some.
    fn lookup(&mut self, x: Expr, name: &str, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let loc = x.loc;
        let string = is_str(self.prog, x.ty);
        let (base, len) = self.array_parts(x)?;
        let elem = self.prog.pointee(base.ty).unwrap();
        let stride = self.prog.size_of(elem).ok_or("unknown slice stride")?;
        let (init_base, base) = self.save("<slice data>", base);
        let (init_len, len) = self.save("<slice length>", len);
        let mut init = vec![init_base, init_len];
        let (index, present) = match name {
            "get" | "get_mut" => {
                let index = if matches!(args.peek(), ".." | "..=") {
                    expr(loc, UINT, EK::Const(0))
                } else {
                    self.value_at(&mut args, Some(UINT), depth + 1)?
                };
                if matches!(args.peek(), ".." | "..=") {
                    let value = self.range_lookup(base, len, string, index, args, depth)?;
                    return Ok(init
                        .into_iter()
                        .rev()
                        .fold(value, |last, first| block_expr::sequence(first, last)));
                }
                if string {
                    return Err("expected Rust string range".into());
                }
                args.eat(",");
                let (save, index) = self.save("<slice index>", index);
                init.push(save);
                let ok = self.binary("<", index.clone(), len)?;
                (index, ok)
            }
            "first" | "first_mut" => {
                let zero = expr(loc, UINT, EK::Const(0));
                let ok = self.binary("!=", len, zero.clone())?;
                (zero, ok)
            }
            "last" | "last_mut" => {
                let ok = self.binary("!=", len.clone(), expr(loc, UINT, EK::Const(0)))?;
                let one = expr(loc, UINT, EK::Const(1));
                let last = expr(loc, UINT, EK::Bin(BinOp::Sub, Box::new(len), Box::new(one)));
                (last, ok)
            }
            _ => return Err("unsupported slice lookup".into()),
        };
        args.done()?;
        self.prog.strict_aliasing_off = true;
        let ty = reference(self.prog, elem);
        let ptr = expr(loc, ty, EK::PtrAdd(Box::new(base), Box::new(index), stride));
        let absent = expr(loc, ty, EK::Const(0));
        let mut value = expr(
            loc,
            ty,
            EK::Cond(Box::new(present.clone()), Box::new(ptr), Box::new(absent)),
        );
        for assignment in init.into_iter().rev() {
            value = expr(loc, ty, EK::Comma(Box::new(assignment), Box::new(value)));
        }
        self.wrap_option(value, present)
    }

    /// A fieldless enum can have a user-written Clone implementation even
    /// when its representation is an integer and it also implements Copy.
    pub(super) fn check_clone(&self, ty: TypeId) -> Result<()> {
        if self.prog.rust_enums.contains_key(&ty) && !self.names.enum_clone(ty)
            || !(self.prog.is_arith(ty) || wide::is_wide(self.prog, ty))
        {
            return Err("unsupported user-defined Clone".into());
        }
        Ok(())
    }

    /// For an array like [0; N], the argument or the closure result can
    /// determine the element type needed to build the destination range.
    /// Parse the argument once. The emitted call evaluates the receiver
    /// first, including any side effects in the range bounds.
    pub(super) fn inferred_write(
        &mut self,
        array: Expr,
        range: Option<Cursor<'a>>,
        name: &str,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        self.check_memory_method(name)?;
        if matches!(name, "fill" | "fill_with") {
            return self.slice_fill(array, range, name, args, depth);
        }
        let source = self.parse_expr(&mut args, 1, depth)?;
        let elem = if is_ref(self.prog, source.ty) {
            fixed(self.prog, self.prog.pointee(source.ty).unwrap()).map(|(elem, _)| elem)
        } else {
            slice_elem(self.prog, source.ty)
        }
        .ok_or("expected a borrowed Rust array or slice")?;
        let receiver = self.inferred_destination(array, range, elem, depth)?;
        self.slice_write(receiver, name, args, depth, Some(source))
    }

    fn inferred_destination(
        &mut self,
        array: Expr,
        range: Option<Cursor<'a>>,
        elem: TypeId,
        depth: usize,
    ) -> Result<Expr> {
        let shape = self.inferred_array(&array).ok_or("unknown Rust array length")?;
        let ty = array_type(self.prog, elem, shape.len)?;
        let array = self.resolve(array, ty)?;
        let Some(bounds) = range else { return Ok(array) };
        let (view, sliced) = self.subscript(array, bounds, depth, None)?;
        if !sliced {
            return Err("expected a Rust array range".into());
        }
        Ok(view)
    }

    /// Evaluate the view and the callback's captures once, even for
    /// an empty slice. Only the update runs once per element, in order.
    fn update_slice(
        &mut self,
        data: Expr,
        len: Expr,
        captures: Vec<Stmt>,
        update: impl FnOnce(&mut Self, Expr) -> Expr,
    ) -> Result<Expr> {
        let loc = data.loc;
        let elem = self.prog.pointee(data.ty).unwrap();
        let stride = self.prog.size_of(elem).ok_or("unknown Rust slice stride")?;
        self.prog.strict_aliasing_off = true;
        let (save_data, data) = self.save("<slice data>", data);
        let (save_len, len) = self.save("<slice length>", len);
        let id = self.locals.len() as u32;
        let (init, index) = self.save("<slice index>", expr(loc, UINT, EK::Const(0)));
        let test = self.binary("<", index.clone(), len)?;
        let addr = self.offset(loc, data, index, stride);
        let place = expr(loc, elem, EK::Deref(Box::new(addr)));
        let stmt = |kind| Stmt { loc, kind };
        let body = stmt(SK::Expr(update(self, place)));
        let step = stmt::range_step(id, UINT, loc, false);
        let mut setup = vec![stmt(SK::Expr(save_data)), stmt(SK::Expr(save_len))];
        setup.extend(captures);
        setup.push(stmt(SK::Expr(init)));
        setup.push(stmt(SK::For(None, Some(test), Some(step), Box::new(body))));
        Ok(self.control_value(setup, expr(loc, VOID, EK::Const(0))))
    }

    fn slice_fill(
        &mut self,
        array: Expr,
        range: Option<Cursor<'a>>,
        name: &str,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let mut captures = vec![];
        let value = if name == "fill_with" {
            let call = self.callback(args, &mut captures)?;
            self.invoke(call, vec![], depth)?
        } else {
            let value = self.parse_expr(&mut args, 1, depth)?;
            args.eat(",");
            args.done()?;
            value
        };
        let receiver = if array.ty == expr::INFER_ARRAY {
            if !self.byte_number(value.ty) {
                return Err("expected a typed Rust number for an inferred array fill".into());
            }
            self.inferred_destination(array, range, value.ty, depth)?
        } else {
            array
        };
        let (base, len) = self.array_parts(receiver)?;
        let elem = self.prog.pointee(base.ty).unwrap();
        let value = self.resolve(value, elem)?;
        if name == "fill" {
            self.check_clone(elem)?;
        } else {
            if !(self.byte_number(elem) || matches!(elem, BOOL | RUST_CHAR)) {
                return Err("unsupported Rust fill_with element type".into());
            }
            // Only a literal is safe to evaluate once, even on an empty
            // slice. Other callbacks run on every iteration.
            if !captures.is_empty() || !matches!(value.kind, EK::Const(_)) {
                return self.update_slice(base, len, captures, |_, place| {
                    expr(place.loc, elem, EK::Assign(Box::new(place), Box::new(value)))
                });
            }
        }
        self.prog.strict_aliasing_off = true;
        Ok(self.builtin("__builtin_rust.slice.fill".into(), VOID, vec![base, len, value]))
    }

    fn slice_write(
        &mut self,
        x: Expr,
        name: &str,
        mut args: Cursor<'a>,
        depth: usize,
        source: Option<Expr>,
    ) -> Result<Expr> {
        if matches!(name, "fill" | "fill_with") {
            return self.slice_fill(x, None, name, args, depth);
        }
        let (base, len) = self.array_parts(x)?;
        let elem = self.prog.pointee(base.ty).unwrap();
        if name == "clone_from_slice" {
            self.check_clone(elem)?;
        }
        let mut values = vec![base, len.clone()];
        match name {
            name if slice_transfer(name) => {
                let ty = slice_type(self.prog, elem);
                let src = match source {
                    Some(src) => self.resolve(src, ty)?,
                    None => self.value_at(&mut args, Some(ty), depth)?,
                };
                // An array coerced to a slice just for this call has a
                // constant length. Pass its pointer expression directly:
                // it runs once, after the receiver, and there is no
                // need to carry a pointer to a temporary array around
                // the next iteration of a loop.
                let (src, n) = if let EK::Load(place) = &src.kind
                    && let EK::Compound { zero: false, items, .. } = &place.kind
                    && let [(0, data), (4, len)] = items.as_slice()
                    && matches!(len.kind, EK::Const(_))
                {
                    (data.clone(), len.clone())
                } else {
                    self.array_parts(src)?
                };
                values.extend([src, n]);
            }
            "copy_within" => {
                let start = if matches!(args.peek(), ".." | "..=") {
                    expr(args.loc(), UINT, EK::Const(0))
                } else {
                    let start = self.parse_expr(&mut args, 1, depth)?;
                    self.resolve(start, UINT)?
                };
                let end = self.range_end(&mut args, len, depth)?;
                args.expect(",")?;
                let to = self.parse_expr(&mut args, 1, depth)?;
                values.extend([start, end, self.resolve(to, UINT)?]);
            }
            "swap" => {
                let a = self.parse_expr(&mut args, 1, depth)?;
                args.expect(",")?;
                let b = self.parse_expr(&mut args, 1, depth)?;
                values.push(checked(self.resolve(a, UINT)?, len.clone(), false));
                values.push(checked(self.resolve(b, UINT)?, len, false));
            }
            "rotate_left" | "rotate_right" => {
                let count = self.value_at(&mut args, Some(UINT), depth)?;
                values.push(count);
            }
            "reverse" => {}
            _ => return Err(format!("unsupported array method '{name}'")),
        }
        args.eat(",");
        args.done()?;
        self.prog.strict_aliasing_off = true;
        Ok(self.builtin(format!("__builtin_rust.slice.{name}"), VOID, values))
    }

    pub(super) fn check_builtin_method(&self, name: &str) -> Result<()> {
        if self.names.builtin_shadows.contains(name) {
            return Err(format!("possible trait method '{name}'"));
        }
        Ok(())
    }

    pub(super) fn check_memory_method(&mut self, name: &str) -> Result<()> {
        self.check_builtin_method(name)?;
        let const_method = self.generics.is_none()
            && matches!(name, "len" | "is_empty" | "as_bytes")
            // Complete declarations have already contributed all their
            // methods to builtin_shadows, including inherited local ones.
            && self.names.associated.complete_traits.len() == self.names.trait_count
            && !self.names.may_import_trait(self.module);
        // An import that may be a trait takes the call only where that
        // trait may have a method of the name.
        if self.array_traits && !const_method && !(self.imports_alone && self.imports_lack(name)) {
            return Err(format!("possible trait method '{name}'"));
        }
        self.core_paths |= self.names.has_imports();
        Ok(())
    }

    pub(super) fn array_method(&mut self, x: Expr, name: &str, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        self.check_memory_method(name)?;
        if name == "as_ref"
            && let Some(param) = self.generic_receiver(&x)
            && self.names.associated.bounds[param]
                .iter()
                .any(|path| path == methods::AS_REF)
        {
            args.done()?;
            let element = self
                .names
                .primitive_names
                .get(&modules::join(self.module, param))
                .and_then(|ty| bounds::slice_element(ty))
                .ok_or("unknown Rust AsRef slice element")?
                .to_owned();
            self.core_paths = true;
            let view = self.as_slice_value(x)?;
            self.remember_slice(&view, false, element);
            return Ok(view);
        }
        if self.generics.is_none()
            && matches!(name, "len" | "is_empty")
            && let Some((_, n)) = self.const_array(&x)
        {
            args.done()?;
            let loc = x.loc;
            let (ty, bits) = if name == "len" {
                (UINT, n.into())
            } else {
                (BOOL, u64::from(n == 0))
            };
            return Ok(block_expr::sequence(x, expr(loc, ty, EK::Const(bits))));
        }
        if string::ascii_method(name)
            && (string::byte_view(self.prog, x.ty) || matches!(fixed(self.prog, x.ty), Some((UCHAR, _))))
        {
            args.done()?;
            return match string::ascii_conversion(name) {
                Some(conversion) => {
                    // ASCII case changes preserve UTF-8.
                    let (data, len) = self.array_parts(x)?;
                    self.update_slice(data, len, vec![], |p, place| p.ascii_update(place, conversion))
                }
                None => self.trim_ascii(x, name),
            };
        }
        if matches!(
            name,
            "is_ascii" | "starts_with" | "ends_with" | "strip_prefix" | "strip_suffix" | "eq_ignore_ascii_case"
        ) && string::byte_view(self.prog, x.ty)
        {
            return self.bytes_method(x, name, args, depth);
        }
        if matches!(name, "get" | "get_mut" | "first" | "first_mut" | "last" | "last_mut") {
            return self.lookup(x, name, args, depth);
        }
        if matches!(
            name,
            "split_first" | "split_last" | "split_first_mut" | "split_last_mut"
        ) {
            args.done()?;
            return self.end_view(x, name, None);
        }
        if matches!(
            name,
            "split_at" | "split_at_mut" | "split_at_checked" | "split_at_mut_checked"
        ) {
            let mid = self.parse_expr(&mut args, 1, depth + 1)?;
            let mid = self.resolve(mid, UINT)?;
            args.eat(",");
            args.done()?;
            return self.split_at(x, mid, name.ends_with("_checked"));
        }
        if !matches!(
            name,
            "len"
                | "is_empty"
                | "as_slice"
                | "as_mut_slice"
                | "as_ptr"
                | "as_mut_ptr"
                | "as_flattened"
                | "as_flattened_mut"
        ) {
            return self.slice_write(x, name, args, depth + 1, None);
        }
        args.done()?;
        let loc = x.loc;
        if matches!(name, "as_slice" | "as_mut_slice") && slice_elem(self.prog, x.ty).is_none() {
            return self.as_slice_value(x);
        }
        let (base, len) = self.array_parts(x)?;
        match name {
            "as_flattened" | "as_flattened_mut" => {
                let chunk = self.prog.pointee(base.ty).unwrap();
                let (elem, n) = fixed(self.prog, chunk)
                    .filter(|_| numeric_array(self.prog, chunk))
                    .ok_or("expected a slice of nonempty numeric Rust arrays")?;
                // Each element occupies at least one byte. The flat length
                // fits because the original slice fits in isize::MAX bytes.
                let width = expr(loc, UINT, EK::Const(u64::from(n)));
                let count = expr(loc, UINT, EK::Bin(BinOp::Mul, Box::new(len), Box::new(width)));
                let data = expr::cast(base, self.prog.ptr_to(elem));
                Ok(self.slice_value(data, count))
            }
            "as_ptr" | "as_mut_ptr" => {
                self.prog.strict_aliasing_off = true;
                Ok(base)
            }
            "len" | "is_empty" => {
                // Evaluate the place even when the length is statically
                // known. The receiver could be the result of a call.
                let len = expr(loc, UINT, EK::Comma(Box::new(base), Box::new(len)));
                if name == "len" {
                    Ok(len)
                } else {
                    self.binary("==", len, expr(loc, UINT, EK::Const(0)))
                }
            }
            _ => Err(format!("unsupported array method '{name}'")),
        }
    }
}
