//! Each lexical Rust label owns distinct destinations for leaving the
//! construct and advancing a loop. Place the latter at the end of the
//! body so a for-loop's ordinary step still runs exactly once.

use super::{expr::expr, loops::Target, *};

pub(super) struct Label {
    name: String,
    end: Arc<str>,
    advance: Option<Arc<str>>,
    target: Target,
}

pub(super) fn starts(c: Cursor<'_>) -> bool {
    c.peek().starts_with('\'') && c.t.get(1).is_some_and(|t| t.text == ":")
}

fn label_token(c: Cursor<'_>) -> bool {
    c.peek().starts_with('\'') && !c.peek().ends_with('\'')
}

fn step(body: &mut Stmt, label: &Label) {
    let loc = body.loc;
    let end = Stmt {
        loc,
        kind: SK::Label(label.advance.clone().unwrap()),
    };
    let old = std::mem::replace(body, Stmt { loc, kind: SK::Empty });
    body.kind = SK::Block(vec![old, end]);
}

impl<'a> Parser<'_, 'a> {
    fn open_label(&mut self, c: &mut Cursor<'a>) -> Result<usize> {
        let name = c.local_name().to_string();
        c.next()?;
        c.expect(":")?;
        let slot = self.control.named.len();
        if slot >= 32 {
            return Err("Rust label nesting limit".into());
        }
        self.control.labels += 1;
        let id = self.control.labels;
        self.control.named.push(Label {
            name,
            end: format!("<break {id}>").into(),
            advance: (c.peek() != "{").then(|| format!("<continue {id}>").into()),
            target: if matches!(c.peek(), "while" | "for") {
                Target::Unit
            } else {
                Target::Pending
            },
        });
        Ok(slot)
    }

    fn label_slot(&self, name: &str) -> Result<usize> {
        self.control
            .named
            .iter()
            .rposition(|l| l.name == name)
            .ok_or_else(|| format!("unknown Rust label {name}"))
    }

    pub(super) fn loop_continue(&self, c: &mut Cursor<'a>) -> Result<SK> {
        if !label_token(*c) {
            return Ok(SK::Continue);
        }
        let slot = self.label_slot(c.local_name())?;
        c.next()?;
        let label = self.control.named[slot]
            .advance
            .clone()
            .ok_or("continue to a non-loop block")?;
        Ok(SK::Goto(label))
    }

    pub(super) fn named_break(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<Option<SK>> {
        let loc = c.loc();
        let slot = if label_token(*c) {
            let slot = self.label_slot(c.local_name())?;
            c.next()?;
            slot
        } else if let Some(Target::Named(slot)) = self.control.target {
            slot
        } else {
            return Ok(None);
        };
        let value = if matches!(c.peek(), "" | ";" | ",") {
            expr(loc, VOID, EK::Const(0))
        } else {
            self.parse_expr(c, 1, depth)?
        };
        let label = &mut self.control.named[slot];
        let jump = SK::Goto(label.end.clone());
        let mut target = std::mem::replace(&mut label.target, Target::Pending);
        let store = target.write(self, value)?;
        self.control.named[slot].target = target;
        Ok(Some(SK::Block(vec![
            Stmt { loc, kind: store },
            Stmt { loc, kind: jump },
        ])))
    }

    pub(super) fn named_statement(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<SK> {
        let loc = c.loc();
        self.open_label(c)?;
        let mut kind = self.statement(c, false, depth + 1)?;
        let label = self.control.named.pop().unwrap();
        match &mut kind {
            SK::While(_, body) => step(body, &label),
            SK::Block(stmts) => {
                let Some(Stmt {
                    kind: SK::For(_, _, _, body),
                    ..
                }) = stmts.last_mut()
                else {
                    return Err("expected a labelled for loop".into());
                };
                step(body, &label);
            }
            _ => return Err("expected a labelled while or for loop".into()),
        }
        Ok(SK::Block(vec![
            Stmt { loc, kind },
            Stmt {
                loc,
                kind: SK::Label(label.end),
            },
        ]))
    }

    pub(super) fn named_value(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        let loc = c.loc();
        let slot = self.open_label(c)?;
        let is_loop = c.eat("loop");
        let body = c.group("{")?;
        let (label, kind) = if is_loop {
            let outer = self.control.target.replace(Target::Named(slot));
            let mut body = self.temporary_scope(|p| p.block(body, false, depth + 1))?;
            self.control.target = outer;
            let label = self.control.named.pop().unwrap();
            step(&mut body, &label);
            let condition = expr(loc, BOOL, EK::Const(1));
            (label, SK::While(condition, Box::new(body)))
        } else {
            let value = self.value_block(body, depth + 1)?;
            let mut label = self.control.named.pop().unwrap();
            let kind = if value.ty == expr::NEVER {
                SK::Expr(self.resolve(value, VOID)?)
            } else {
                label.target.write(self, value)?
            };
            (label, kind)
        };
        let out = label
            .target
            .read(self, loc)
            .unwrap_or_else(|| expr(loc, VOID, EK::Const(0)));
        let end = Stmt {
            loc,
            kind: SK::Label(label.end),
        };
        Ok(self.control_value(vec![Stmt { loc, kind }, end], out))
    }
}
