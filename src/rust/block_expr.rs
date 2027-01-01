//! Value-producing blocks keep the same scope and order as statement
//! blocks. Express the prefix as sequenced effects so a short-circuit or
//! conditional evaluates only the selected block.

use super::expr::expr;
use super::*;

#[derive(Default)]
pub(super) struct Control {
    pub nonreturning: bool,
    pub value_depth: usize,
    pub target: Option<loops::Target>,
    pub closure: Option<closure::Exit>,
    pub labels: usize,
    pub named: Vec<labels::Label>,
    pub atomic: bool,
    pub elided_allocation: bool,
    pub const_calls: HashMap<u32, constant::Call>,
    pub const_arrays: HashMap<u32, constant::Data>,
    pub pending: Vec<(u32, StmtExpr)>,
    // Preserve lexical scopes until drop elaboration knows which
    // outer bindings are live on the path to the block.
    pub guard_blocks: std::collections::BTreeMap<u32, Vec<Stmt>>,
    // The first local of the scope that a temporary of the last expression
    // of the block being read has before Rust 2024 (see `tail_temporary`).
    pub tail_scope: usize,
}

fn unit(loc: Loc) -> Expr {
    expr(loc, VOID, EK::Const(0))
}

pub(super) fn sequence(first: Expr, last: Expr) -> Expr {
    expr(first.loc, last.ty, EK::Comma(Box::new(first), Box::new(last)))
}

fn prepend(kind: SK, tail: Expr, loc: Loc, remaining: &mut usize) -> Result<Expr> {
    *remaining = remaining
        .checked_sub(1)
        .ok_or("too many statements in a Rust expression")?;
    let effect = match kind {
        SK::Empty => return Ok(tail),
        SK::Expr(value) => value,
        SK::Init {
            var,
            zero: false,
            mut items,
        } if items.len() == 1 && items[0].0 == 0 => {
            let value = items.pop().unwrap().1;
            let local = expr(loc, value.ty, EK::Local(var));
            expr(loc, value.ty, EK::Assign(Box::new(local), Box::new(value)))
        }
        SK::Block(stmts) => {
            return stmts
                .into_iter()
                .rev()
                .try_fold(tail, |rest, s| prepend(s.kind, rest, s.loc, remaining));
        }
        SK::If(test, yes, no) => {
            let a = prepend(yes.kind, unit(loc), yes.loc, remaining)?;
            let b = if let Some(no) = no {
                prepend(no.kind, unit(loc), no.loc, remaining)?
            } else {
                unit(loc)
            };
            expr(loc, VOID, EK::Cond(Box::new(test), Box::new(a), Box::new(b)))
        }
        _ => return Err("unsupported control transfer in a Rust expression block".into()),
    };
    Ok(sequence(effect, tail))
}

/// A loop, return or jump needs the function's control-flow graph.
/// Keep straight-line blocks as expressions for local type inference.
fn needs_control(stmt: &Stmt) -> bool {
    match &stmt.kind {
        SK::Expr(value) => value.ty == expr::NEVER,
        SK::Empty | SK::Init { .. } => false,
        SK::Block(stmts) => stmts.iter().any(needs_control),
        SK::If(_, yes, no) => needs_control(yes) || no.as_deref().is_some_and(needs_control),
        _ => true,
    }
}

pub(super) fn jumps(stmt: &Stmt) -> bool {
    match &stmt.kind {
        SK::Return(_) | SK::Break | SK::Continue | SK::Goto(_) => true,
        SK::Expr(value) => value.ty == expr::NEVER,
        SK::Block(stmts) => stmts.last().is_some_and(jumps),
        SK::If(_, yes, Some(no)) => jumps(yes) && jumps(no),
        _ => false,
    }
}

/// A block-like statement may omit its semicolon. In the final stretch
/// after the last semicolon, leave the last value-producing block (and
/// its postfix operators) to the expression parser.
fn before_tail(mut scan: Cursor<'_>) -> Result<bool> {
    scan.skip_lints()?;
    if types::block_type(scan)? || constant::block_function(scan) {
        return Ok(true);
    }
    if labels::starts(scan) {
        scan.next()?;
        scan.expect(":")?;
    }
    match scan.peek() {
        "while" | "for" | "return" | "break" | "continue" => return Ok(true),
        "if" | "loop" | "unsafe" | "const" | "{" => {}
        _ => return Ok(false),
    }
    loop {
        let conditional = scan.peek() == "if";
        while scan.peek() != "{" {
            if matches!(scan.peek(), "(" | "[") {
                scan.group(scan.peek())?;
            } else {
                scan.next()?;
            }
        }
        scan.group("{")?;
        if conditional {
            if !scan.eat("else") {
                return Ok(true);
            }
            if scan.peek() == "if" {
                continue;
            }
            scan.group("{")?;
        }
        return Ok(!scan.t.is_empty() && expr::precedence(scan.peek()) == 0);
    }
}

impl<'a> Parser<'_, 'a> {
    /// Reuse statement-expression lowering for a jump inside an operand.
    /// Until the function has parsed successfully the marker belongs to
    /// this parser only. A later body must never inherit pending statements.
    pub(super) fn control_value(&mut self, stmts: Vec<Stmt>, value: Expr) -> Expr {
        let loc = value.loc;
        let id = self.locals.len() as u32;
        self.locals.push(Local {
            name: "<control>".into(),
            ty: INT,
        });
        self.control.pending.push((id, StmtExpr { stmts, void: true }));
        let local = expr(loc, INT, EK::Local(id));
        let marker = expr(loc, INT, EK::Load(Box::new(local)));
        sequence(expr::cast(marker, VOID), value)
    }

    pub(super) fn finish_control(&mut self) -> Result<()> {
        let mut pending = std::mem::take(&mut self.control.pending);
        for (_, block) in pending.iter_mut().rev() {
            for stmt in block.stmts.iter_mut().rev() {
                self.finish_numbers(stmt)?;
            }
        }
        self.control.pending = pending;
        let mut blocks = std::mem::take(&mut self.control.guard_blocks);
        for body in blocks.values_mut().rev() {
            for stmt in body.iter_mut().rev() {
                self.finish_numbers(stmt)?;
            }
        }
        self.control.guard_blocks = blocks;
        Ok(())
    }

    /// A block or a closure call yields a value even if inlining leaves
    /// just a load. Give it a temporary so a projection or ref binding
    /// cannot write through to the original place. An aggregate literal
    /// already has its own storage. Owners use the drop elaboration path.
    pub(super) fn by_value_result(&mut self, value: Expr) -> Expr {
        if let EK::Load(place) = &value.kind
            && !matches!(place.kind, EK::Compound { .. })
            && self.prog.types.get(value.ty as usize).is_some()
            && !drops::needs_drop(self.prog, &self.names, value.ty)
        {
            return self.aggregate(value.loc, value.ty, vec![(0, value)]);
        }
        value
    }

    pub(super) fn value_block(&mut self, mut body: Cursor<'a>, depth: usize) -> Result<Expr> {
        if self.control.value_depth >= 24 || depth > 64 {
            return Err("Rust expression block nesting limit".into());
        }
        let start = self.scope.len();
        let items = self.enter_block_items(body)?;
        let loc = body.loc();
        // Find the last top-level semicolon. Parenthesized argument lists,
        // array lengths and nested closure bodies have their own delimiters.
        let mut scan = body;
        let mut tail_len = body.t.len();
        while !scan.t.is_empty() {
            if matches!(scan.peek(), "(" | "[" | "{") {
                scan.group(scan.peek())?;
            } else if scan.next()? == ";" {
                tail_len = scan.t.len();
            }
        }
        let mut prefix = vec![];
        self.control.value_depth += 1;
        while body.t.len() > tail_len || before_tail(body)? {
            let loc = body.loc();
            let kind = self.statement(&mut body, false, depth + 1)?;
            prefix.push(Stmt { kind, loc });
        }
        let tail = if body.t.is_empty() && prefix.last().is_some_and(jumps) {
            expr(loc, expr::NEVER, EK::Const(0))
        } else if body.t.is_empty() {
            unit(loc)
        } else {
            let value = self.tail_value(&mut body, depth + 1)?;
            body.done()?;
            value
        };
        self.control.value_depth -= 1;
        self.restore_block_items(items);
        self.scope.truncate(start);
        if prefix.iter().any(needs_control) {
            Ok(self.control_value(prefix, tail))
        } else if drops::needs_drop(self.prog, &self.names, tail.ty) {
            Ok(self.guard_block(prefix, tail))
        } else {
            prepend(SK::Block(prefix), tail, loc, &mut 96)
        }
    }

    pub(super) fn capture_prefix(stmts: Vec<Stmt>, tail: Expr) -> Result<Expr> {
        let loc = tail.loc;
        prepend(SK::Block(stmts), tail, loc, &mut 96)
    }
}
