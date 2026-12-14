//! Value-producing blocks keep the same scope and order as statement
//! blocks. Express the prefix as sequenced effects so a short-circuit or
//! conditional evaluates only the selected block.

use super::expr::expr;
use super::*;

#[derive(Default)]
pub(super) struct Control {
    pub value_depth: usize,
    pub target: Option<loops::Target>,
    pub in_closure: bool,
    pub atomic: bool,
    pub pending: Vec<(u32, StmtExpr)>,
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
        Ok(())
    }

    pub(super) fn value_block(&mut self, mut body: Cursor<'a>, depth: usize) -> Result<Expr> {
        if self.control.value_depth >= 24 || depth > 64 {
            return Err("Rust expression block nesting limit".into());
        }
        let start = self.scope.len();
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
        while body.t.len() > tail_len {
            let loc = body.loc();
            let kind = self.statement(&mut body, false, depth + 1)?;
            prefix.push(Stmt { kind, loc });
        }
        let tail = if body.t.is_empty() {
            unit(loc)
        } else {
            let value = self.parse_expr(&mut body, 1, depth + 1)?;
            body.done()?;
            value
        };
        self.control.value_depth -= 1;
        self.scope.truncate(start);
        prepend(SK::Block(prefix), tail, loc, &mut 96)
    }

    pub(super) fn capture_prefix(stmts: Vec<Stmt>, tail: Expr) -> Result<Expr> {
        let loc = tail.loc;
        prepend(SK::Block(stmts), tail, loc, &mut 96)
    }
}
