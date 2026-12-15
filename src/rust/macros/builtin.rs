//! Keep the original macro path until imports and local modules have
//! been collected. Only then can we distinguish a prelude macro or a
//! core path from an unrelated import with the same last segment.

use super::super::{
    BOOL, Cursor, EK, Expr, Parser, VOID,
    block_expr::sequence,
    expr::{NEVER, expr},
    infer, modules,
};
use super::{Expander, Result, Token, Tokens, cursor, opening};

pub(super) fn standard(name: &str) -> bool {
    matches!(
        name,
        "panic"
            | "unreachable"
            | "todo"
            | "unimplemented"
            | "matches"
            | "assert"
            | "assert_eq"
            | "assert_ne"
            | "debug_assert"
            | "debug_assert_eq"
            | "debug_assert_ne"
    )
}

impl<'s> Expander<'_, 's> {
    pub(super) fn standard_args(
        &mut self,
        name: &str,
        args: Tokens<'_, 's>,
        line: u32,
        out: &mut Vec<Token<'s>>,
        depth: usize,
    ) -> Result<()> {
        // The lexer never constructs a single token containing these
        // delimiters. An unexpanded invocation cannot acquire this marker.
        let token = |text| Token {
            text,
            line,
            fragment: None,
            local: None,
        };
        let marker = if name.starts_with("debug_") {
            match self.opts.check("debug_assertions") {
                Some(true) => "<standard>",
                Some(false) => "<debug-off>",
                None => "<debug-unknown>",
            }
        } else {
            "<standard>"
        };
        out.push(token(marker));
        if name != "matches" {
            return self.expressions(args, out, depth);
        }
        // Lower to the same match as core. Its scrutinee is saved once
        // and a guard is evaluated only after the pattern has succeeded.
        let mut rest = args;
        while !rest.t.is_empty() && rest.peek() != "," {
            if opening(rest.peek()) {
                rest.group(rest.peek())?;
            } else {
                rest.next()?;
            }
        }
        let test = &args.t[..args.t.len() - rest.t.len()];
        if !rest.eat(",") {
            return Ok(());
        }
        let mut pat = rest.t;
        if pat.last().is_some_and(|t| t.text == ",") {
            pat = &pat[..pat.len() - 1];
        }
        out.push(token("match"));
        self.expressions(cursor(test), out, depth)?;
        out.push(token("{"));
        self.expressions(cursor(pat), out, depth)?;
        out.extend(["=>", "true"].map(token));
        if !matches!(pat, [t] if t.text == "_") {
            out.extend([",", "_", "=>", "false"].map(token));
        }
        out.push(token("}"));
        Ok(())
    }
}

// A plain literal requires no evaluation of formatting operands. Keep
// other messages as proof obligations even under the abort contract.
fn plain_message(args: Cursor<'_>) -> bool {
    let Some((literal, rest)) = args.t.split_first() else {
        return true;
    };
    literal.text.starts_with('"')
        && !literal.text.contains(['{', '}', '\\'])
        && (rest.is_empty() || matches!(rest,[comma] if comma.text==","))
}

impl<'a> Parser<'_, 'a> {
    pub(in crate::rust) fn standard_macro(
        &mut self,
        spelling: &str,
        path: &str,
        c: &mut Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let loc = c.loc();
        c.expect("!")?;
        let mut args = c.group(c.peek())?;
        let name = spelling.rsplit("::").next().unwrap();
        if self.names.imported_macro(self.module, spelling)? {
            return Err(format!("unexpanded Rust macro '{spelling}!'"));
        }
        if spelling.contains("::") || self.names.is_imported(&modules::join(self.module, name)) {
            if self.names.core_path(path) != Some(name) {
                return Err(format!("unknown Rust macro '{spelling}!'"));
            }
            self.core_paths = true;
        }
        let enabled = match args.next()? {
            "<debug-off>" => false,
            "<debug-unknown>" => return Err("unknown Rust debug_assertions cfg".into()),
            "<standard>" => true,
            _ => return Err(format!("unexpanded Rust macro '{spelling}!'")),
        };
        if matches!(name, "panic" | "unreachable" | "todo" | "unimplemented") {
            // Even unreachable arguments may constrain a numeric local.
            // A message with operands still needs a proof that the
            // invocation cannot be reached.
            if !args.t.is_empty() && self.untyped_locals() {
                return Err("Rust panic message may constrain an inferred local".into());
            }
            let method = if plain_message(args) { "panic" } else { "panic_fmt" };
            let guard = self.builtin(
                format!("__builtin_rust.{method}"),
                VOID,
                vec![expr(loc, BOOL, EK::Const(0))],
            );
            return Ok(sequence(guard, expr(loc, NEVER, EK::Const(0))));
        }
        // Disabled debug assertions still participate in type inference.
        // They can be omitted entirely if all visible locals are typed.
        if !enabled && !self.untyped_locals() {
            return Ok(expr(loc, VOID, EK::Const(0)));
        }
        if name == "matches" {
            let value = self.match_expr(&mut args, depth + 1)?;
            args.done()?;
            return Ok(value);
        }
        let left = self.parse_expr(&mut args, 1, depth + 1)?;
        let condition = match name.strip_prefix("debug_").unwrap_or(name) {
            "assert" => self.resolve(left, BOOL)?,
            op @ ("assert_eq" | "assert_ne") => {
                args.expect(",")?;
                let right = self.parse_expr(&mut args, 1, depth + 1)?;
                self.binary(if op == "assert_eq" { "==" } else { "!=" }, left, right)?
            }
            _ => return Err(format!("unknown Rust assertion '{spelling}!'")),
        };
        // Formatting arguments are evaluated only on a failing path.
        if !args.eat(",") {
            args.done()?;
        } else if !args.t.is_empty() && self.untyped_locals() {
            return Err("Rust assertion message may constrain an inferred local".into());
        }
        let condition = if enabled {
            condition
        } else {
            // Preserve constraints on unresolved comparisons while
            // short-circuiting all runtime effects of the operands.
            self.binary("||", expr(loc, BOOL, EK::Const(1)), condition)?
        };
        let method = if plain_message(args) { "assert" } else { "assert_fmt" };
        Ok(self.builtin(format!("__builtin_rust.{method}"), VOID, vec![condition]))
    }

    fn untyped_locals(&self) -> bool {
        self.scope.iter().any(|&id| {
            let ty = self.locals[id as usize].ty;
            infer::untyped(ty) || self.prog.types.get(ty as usize).is_none()
        })
    }
}
