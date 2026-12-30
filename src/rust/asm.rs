//! Rust inline Thumb assembly. Instantiate register operands independently
//! of the binary, then use the shared assembler and executor. Accept only
//! straight-line text whose register and flag effects are accounted for.
//! Naked functions use a separate check by identity with the assembled text.

use super::expr::expr;
use super::*;
use crate::thumb::{
    assembler::{self, Target},
    decode::{self, Addr, Cond, DpOp, Op, Operand, Shift, SysOp},
};

#[derive(Default)]
struct Argument<'a> {
    name: Option<&'a str>,
    fixed: Option<u8>,
    input: Option<Expr>,
    output: Option<Expr>,
    late: bool,
    immediate: Option<i64>,
    symbol: Option<String>,
}

#[derive(Default)]
struct Options {
    nomem: bool,
    readonly: bool,
    pure: bool,
    preserves_flags: bool,
    nostack: bool,
    raw: bool,
}

impl Options {
    fn parse(&mut self, mut list: Cursor<'_>, naked: bool) -> Result<()> {
        while !list.t.is_empty() {
            let flag = match list.ident()? {
                "raw" if naked => &mut self.raw,
                other if naked => return Err(format!("unsupported naked_asm option '{other}'")),
                "nomem" => &mut self.nomem,
                "readonly" => &mut self.readonly,
                "pure" => &mut self.pure,
                "preserves_flags" => &mut self.preserves_flags,
                "nostack" => &mut self.nostack,
                other => return Err(format!("unsupported Rust asm option '{other}'")),
            };
            if std::mem::replace(flag, true) {
                return Err("duplicate Rust asm option".into());
            }
            if !list.eat(",") {
                list.done()?;
            }
        }
        Ok(())
    }
}

fn literal(c: &mut Cursor<'_>) -> Result<String> {
    let (text, bytes) = string::literal(c.next()?)?;
    if bytes || !text.is_ascii() {
        return Err("expected ASCII string for inline asm".into());
    }
    Ok(String::from_utf8(text).unwrap())
}

impl<'a> Parser<'_, 'a> {
    fn asm_input(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        let mut value = self.parse_expr(c, 1, depth + 1)?;
        if value.ty == expr::INFER && !infer::reads_local(&value) {
            value = self.resolve(value, INT)?;
        }
        let raw_pointer = matches!(self.prog.types.get(value.ty as usize),
            Some(Type::Ptr(to)) if !matches!(self.prog.ty(*to), Type::Func(_)))
            && !memory::is_ref(self.prog, value.ty);
        if !(matches!(value.ty, UINT | INT) || raw_pointer) || self.effects(&value) {
            return Err("expected a side-effect-free Rust asm word operand".into());
        }
        Ok(value)
    }

    fn asm_output(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        if c.eat("_") {
            let var = self.locals.len() as u32;
            self.locals.push(Local {
                name: "<discarded asm output>".into(),
                ty: UINT,
            });
            return Ok(expr(c.loc(), UINT, EK::Local(var)));
        }
        place(self.asm_input(c, depth)?)
    }

    fn asm_path(&self, c: &mut Cursor<'a>) -> Result<String> {
        let mut name = c.ident()?.to_owned();
        while c.eat("::") {
            name = modules::join(&name, c.ident()?);
        }
        self.names.resolve(self.module, &name)
    }

    fn asm_argument(&mut self, c: &mut Cursor<'a>, depth: usize, naked: bool) -> Result<Argument<'a>> {
        let mut arg = Argument::default();
        if c.t.get(1).is_some_and(|t| t.text == "=") {
            arg.name = Some(c.ident()?);
            c.expect("=")?;
        }
        let kind = c.ident()?;
        if kind == "const" {
            let x = self.asm_input(c, depth)?;
            if !matches!(x.ty, UINT | INT) {
                return Err("expected an integer Rust asm immediate".into());
            }
            let value = constant::fold(self.prog, &x).ok_or("non-constant Rust asm immediate")?;
            arg.immediate = Some(value as i64);
            return Ok(arg);
        }
        if naked {
            if kind != "sym" {
                return Err("expected a const or sym operand in naked_asm".into());
            }
            let path = self.asm_path(c)?;
            let (id, _) = self.functions.get(&path).ok_or("unknown Rust asm function symbol")?;
            let name = &self.prog.funcs[*id as usize].name;
            // Require the exact linker name and a single assembler
            // identifier. A mangled path or a register would change
            // the meaning of its substitution in a branch.
            if self.prog.rust.get(id).is_some_and(|a| a.mangled)
                || !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                || assembler::reg_of(&name.to_ascii_lowercase()).is_some()
            {
                return Err("unsupported Rust asm function symbol".into());
            }
            arg.symbol = Some(name.to_string());
            return Ok(arg);
        }
        let mut class = c.group("(")?;
        if !class.eat("reg") {
            let reg = literal(&mut class)?;
            let r = assembler::reg_of(&reg)
                .filter(|r| matches!(r, 0..=6 | 8..=10 | 12))
                .ok_or("unsupported explicit Rust asm register")?;
            if arg.name.is_some() {
                return Err("named explicit Rust asm register".into());
            }
            arg.fixed = Some(r);
        }
        class.done()?;
        arg.late = matches!(kind, "lateout" | "inlateout");
        match kind {
            "in" => arg.input = Some(self.asm_input(c, depth)?),
            "out" | "lateout" => arg.output = Some(self.asm_output(c, depth)?),
            "inout" | "inlateout" => {
                let value = self.asm_input(c, depth)?;
                arg.output = Some(if c.eat("=>") {
                    self.asm_output(c, depth)?
                } else {
                    place(value.clone())?
                });
                arg.input = Some(value);
            }
            _ => return Err(format!("unsupported Rust asm operand '{kind}'")),
        }
        Ok(arg)
    }

    // On Cortex-M, both spin_loop and the old spin_loop_hint emit
    // YIELD. Require that event just as for explicit inline assembly.
    pub(super) fn spin_loop(&mut self, loc: Loc, args: Cursor<'a>) -> Result<Expr> {
        args.done()?;
        self.core_paths = true;
        let options = Options {
            nomem: true,
            preserves_flags: true,
            nostack: true,
            ..Options::default()
        };
        let (asm, _) = instantiate("yield", vec![], options, false)?;
        Ok(expr(loc, VOID, EK::Asm(Arc::new(asm))))
    }

    pub(super) fn inline_asm(&mut self, loc: Loc, c: Cursor<'a>, depth: usize) -> Result<Expr> {
        self.assembly(loc, c, depth, false)
    }

    // A naked function consists of exactly one invocation. The return
    // instruction is part of the text even for a function returning a value.
    pub(super) fn naked_asm(&mut self, mut body: Cursor<'a>) -> Result<Stmt> {
        let loc = body.loc();
        let path = self.asm_path(&mut body)?;
        if self.names.standard_item(&path) != Some("arch::naked_asm") {
            return Err("expected core::arch::naked_asm! in a naked function".into());
        }
        body.expect("!")?;
        let open = body.peek();
        if !matches!(open, "(" | "{" | "[") {
            return Err("expected naked_asm arguments".into());
        }
        let args = body.group(open)?;
        body.eat(";");
        body.done()?;
        Ok(Stmt {
            loc,
            kind: SK::Expr(self.assembly(loc, args, 0, true)?),
        })
    }

    fn assembly(&mut self, loc: Loc, mut c: Cursor<'a>, depth: usize, naked: bool) -> Result<Expr> {
        self.core_paths = true;
        let mut text = literal(&mut c)?;
        let mut options = Options::default();
        let mut args = Vec::new();
        let mut flags = false;
        while c.eat(",") && !c.t.is_empty() {
            if c.eat("options") {
                flags = true;
                options.parse(c.group("(")?, naked)?;
            } else if flags {
                return Err("Rust asm operands after options".into());
            } else if args.is_empty() && string::is_literal(c.peek()) {
                text.push('\n');
                text.push_str(&literal(&mut c)?);
            } else {
                if args.len() == 32 {
                    return Err("too many Rust asm operands".into());
                }
                args.push(self.asm_argument(&mut c, depth, naked)?);
            }
        }
        c.done()?;
        let (asm, memory_access) = instantiate(&text, args, options, naked)?;
        // A memory operand can access bytes of any type, including part
        // of the object behind a pointer used elsewhere in Rust.
        self.prog.strict_aliasing_off |= memory_access;
        if naked {
            // Like top-level assembly, a naked function can name callees
            // that the direct-call graph cannot see. Include the resolved
            // linker names in the caller analysis (including CT facts).
            self.prog.file_asm.push((loc, asm.template.clone()));
        }
        Ok(expr(loc, VOID, EK::Asm(Arc::new(asm))))
    }
}

fn place(value: Expr) -> Result<Expr> {
    if let EK::Load(p) = value.kind
        && matches!(p.kind, EK::Local(_))
    {
        return Ok(*p);
    }
    Err("expected a named word local for Rust asm output".into())
}

fn instantiate(text: &str, args: Vec<Argument<'_>>, opts: Options, naked: bool) -> Result<(Asm, bool)> {
    let mut fixed = 0u16;
    for r in args.iter().filter_map(|arg| arg.fixed) {
        if fixed & (1 << r) != 0 {
            return Err("overlapping explicit Rust asm registers".into());
        }
        fixed |= 1 << r;
    }
    let mut free = [0, 1, 2, 3, 4, 5, 6, 8, 9, 10, 12]
        .into_iter()
        .filter(|r| fixed & (1 << r) == 0);
    let mut asm = Asm {
        template: String::new(),
        basic: true,
        volatile: !opts.pure,
        inputs: vec![],
        outputs: vec![],
        clobbers: vec![],
    };
    let mut slots = Vec::new();
    let mut named = HashMap::new();
    let (mut inputs, mut outputs, mut late) = (0u16, 0u16, 0u16);
    let mut targets = Vec::new();
    for arg in args {
        let value = if let Some(n) = arg.immediate {
            n.to_string()
        } else if let Some(name) = arg.symbol {
            targets.push(name.clone());
            name
        } else {
            let r = arg.fixed.or_else(|| free.next()).ok_or("too many Rust asm registers")?;
            let operand = |expr, constraint: &str| AsmOperand {
                name: None,
                constraint: constraint.into(),
                expr,
                reg: Some(r),
            };
            if let Some(src) = arg.input {
                inputs |= 1 << r;
                asm.inputs.push(operand(src, "r"));
            }
            if let Some(dst) = arg.output {
                outputs |= 1 << r;
                if arg.late {
                    late |= 1 << r;
                }
                asm.outputs.push(operand(dst, "=r"));
            }
            format!("r{r}")
        };
        if let Some(name) = arg.name {
            if named.insert(name, value).is_some() {
                return Err("duplicate Rust asm operand".into());
            }
        } else if arg.fixed.is_none() {
            slots.push(value);
        }
    }
    if naked {
        // The template controls every register. No compiler-chosen
        // operands or clobbers participate in an identity check.
        let body = if opts.raw {
            if !slots.is_empty() || !named.is_empty() {
                return Err("raw naked_asm with operands".into());
            }
            text.to_owned()
        } else {
            format_template(text, &slots, &named, None)?
        };
        let stmts = assembler::parse(&body)?;
        if !stmts.iter().any(|s| matches!(s, assembler::Stmt::Insn(_))) {
            return Err("expected instructions in naked_asm".into());
        }
        for target in targets {
            if stmts
                .iter()
                .any(|s| matches!(s, assembler::Stmt::Label(l) if *l == target))
                || !stmts.iter().any(|s| {
                    matches!(s, assembler::Stmt::Insn(i)
                    if matches!(i.mnem.as_str(), "b" | "bl")
                    && matches!(&i.ops[..], [assembler::Opnd::Name(n, 0)] if *n == target))
                })
            {
                return Err("expected a direct branch to a Rust asm symbol".into());
            }
        }
        asm.template = format!(".syntax unified\n{body}");
        return Ok((asm, false));
    }
    if opts.readonly && opts.nomem {
        return Err("conflicting Rust asm memory options".into());
    }
    if opts.pure && (!(opts.nomem || opts.readonly) || outputs == 0) {
        return Err("expected pure Rust asm with nomem or readonly and an output".into());
    }
    if !opts.nomem {
        asm.clobbers.push("memory".into());
    }
    if !opts.preserves_flags {
        asm.clobbers.push("cc".into());
    }
    let body = format_template(text, &slots, &named, Some(fixed))?;
    let memory_access = validate(&body, inputs, outputs, late, fixed, &opts)?;
    // rustc's integrated assembler uses unified syntax even on Thumb-1.
    asm.template = format!(".syntax unified\n{body}");
    Ok((asm, memory_access))
}

fn format_template(
    mut text: &str,
    slots: &[String],
    named: &HashMap<&str, String>,
    fixed: Option<u16>,
) -> Result<String> {
    let mut next = 0usize;
    let mut out = String::new();
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    loop {
        let (literal, rest) = text.split_at(text.find(['{', '}']).unwrap_or(text.len()));
        if let Some(fixed) = fixed
            && literal
                .split(|c| !word(c))
                .any(|token| assembler::reg_of(&token.to_ascii_lowercase()).is_some_and(|r| fixed & (1 << r) == 0))
        {
            return Err("undeclared explicit Rust asm register".into());
        }
        out.push_str(literal);
        if rest.is_empty() {
            break;
        }
        if rest.starts_with("{{") || rest.starts_with("}}") {
            out.push(rest.as_bytes()[0] as char);
            text = &rest[2..];
            continue;
        }
        let rest = rest.strip_prefix('{').ok_or("unmatched Rust asm brace")?;
        let (key, tail) = rest.split_once('}').ok_or("unclosed Rust asm placeholder")?;
        if literal.ends_with(word) || tail.starts_with(word) || tail.starts_with('{') {
            return Err("concatenated Rust asm operands".into());
        }
        let value = if key.is_empty() {
            next += 1;
            slots.get(next - 1)
        } else if let Ok(index) = key.parse::<usize>() {
            slots.get(index)
        } else {
            named.get(key)
        };
        let value = value.ok_or("unknown Rust asm placeholder")?;
        // In naked templates the only non-integer operands are function
        // symbols. Use these only as the entire operand of a direct branch.
        if fixed.is_none() && value.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            let head = out.rsplit(['\n', ';']).next().unwrap().trim().to_ascii_lowercase();
            if !matches!(head.as_str(), "b" | "b.w" | "b.n" | "bl")
                || !tail.split(['\n', ';']).next().unwrap().trim().is_empty()
            {
                return Err("expected a direct branch to a Rust asm symbol".into());
            }
        }
        out.push_str(value);
        text = tail;
    }
    Ok(out)
}

// Return whether the template accesses ordinary memory.
fn validate(text: &str, inputs: u16, outputs: u16, late: u16, fixed: u16, opts: &Options) -> Result<bool> {
    use crate::c::exec::asm::{SVC_REGS, check_insn};
    if !text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c.is_ascii_whitespace() || ",#_+-.[]".contains(c))
        || text.lines().any(|s| s.trim_start().starts_with('.'))
    {
        return Err("unsupported Rust asm template syntax".into());
    }
    let stmts = assembler::parse(text)?;
    if !stmts
        .iter()
        .all(|s| matches!(s, assembler::Stmt::Insn(i) if i.cond == Cond::Al))
    {
        return Err("expected straight-line Rust inline asm".into());
    }
    let code = assembler::assemble(&stmts, 0, Target::V7M, &|_| None)?;
    // The shared executor treats an empty template as a compiler barrier.
    // A split inout on such a template would still have to copy its input.
    if code.insns.is_empty() && outputs != 0 {
        return Err("Rust asm output on an empty template".into());
    }
    let mut available = inputs;
    let mut live = available;
    let mut memory_access = false;
    for &(addr, _, _) in &code.insns {
        let op = decode::decode(&code.bytes[addr as usize..], addr, false)
            .ok_or("truncated Rust asm")?
            .op;
        check_insn(&op, 0, code.end)?;
        let (reads, writes) = match op {
            Op::Dp {
                op: DpOp::Adc | DpOp::Sbc,
                ..
            }
            | Op::Dp {
                src: Operand::Reg { shift: Shift::Rrx, .. },
                ..
            } => return Err("Rust asm reads carry".into()),
            Op::Dp { s: true, .. } | Op::ShiftReg { s: true, .. } | Op::Mul { s: true, .. } if opts.preserves_flags => {
                return Err("Rust asm changes preserved flags".into());
            }
            Op::Dp { .. }
            | Op::ShiftReg { .. }
            | Op::Movt { .. }
            | Op::Mul { .. }
            | Op::Mla { .. }
            | Op::Mls { .. }
            | Op::MulLong { .. }
            | Op::Umaal { .. }
            | Op::Bfc { .. }
            | Op::Bfi { .. }
            | Op::Bfx { .. }
            | Op::Extend { .. }
            | Op::Clz { .. }
            | Op::Rbit { .. }
            | Op::Rev { .. }
            | Op::Rev16 { .. }
            | Op::Revsh { .. }
            | Op::Nop => assembler::regs_of(&op).ok_or("unknown Rust asm register effects")?,
            // The shared executor runs these transfers on the same memory
            // as surrounding Rust reads and writes. Refuse writeback where
            // register overlap can change the meaning of the instruction.
            Op::Load {
                addr: Addr::Base { wback: false, .. },
                ..
            }
            | Op::Store {
                addr: Addr::Base { wback: false, .. },
                ..
            }
            | Op::LoadDual {
                addr: Addr::Base { wback: false, .. },
                ..
            }
            | Op::StoreDual {
                addr: Addr::Base { wback: false, .. },
                ..
            } => {
                if opts.nomem || (opts.readonly && matches!(op, Op::Store { .. } | Op::StoreDual { .. })) {
                    return Err("Rust asm access conflicts with memory options".into());
                }
                memory_access = true;
                assembler::regs_of(&op).ok_or("unknown Rust asm register effects")?
            }
            Op::Svc(_) => {
                // The shared executor hands the handler every assigned SVC
                // register and takes all declared outputs back. A temporary
                // chosen here for `reg` need not be the one rustc used.
                let regs = SVC_REGS.iter().fold(0u16, |mask, r| mask | (1 << r));
                if inputs | outputs != fixed || fixed & !regs != 0 {
                    return Err("expected explicit r0-r3 or r12 operands for Rust svc".into());
                }
                if opts.nomem || opts.readonly {
                    return Err("Rust svc requires a memory clobber".into());
                }
                memory_access = true;
                (available, outputs)
            }
            Op::Sys(sys) if !opts.pure && sys.event_name().is_some() => match sys {
                SysOp::Mrs { rd, .. } => (0, 1 << rd),
                SysOp::Msr { rn, .. } => (1 << rn, 0),
                _ => (0, 0),
            },
            _ => return Err("unsupported Rust inline asm instruction".into()),
        };
        if reads & !available != 0 || writes & !outputs != 0 {
            return Err("undeclared Rust asm register read or clobber".into());
        }
        // A late output can share an input register. Require all input
        // values to have been consumed before the first such write.
        if writes & late != 0 {
            available &= !live;
            live = 0;
        }
        available |= writes;
        live &= !writes;
    }
    if outputs & !available != 0 {
        return Err("unwritten Rust asm output".into());
    }
    Ok(memory_access)
}
