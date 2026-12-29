//! `include!` in item position reads another file as items of the module
//! that invokes it. The file is the one the compiler read only where its
//! path is known: a literal relative to the including file, or a file
//! under the OUT_DIR that Cargo's build messages record for the package.

use super::*;
use crate::rust::lex;
use std::path::{Path, PathBuf};

/// The texts a file can include, read once with the file itself. Each
/// reading of the crate sees the same text, as for module files.
pub(in crate::rust) type Included = HashMap<PathBuf, Arc<str>>;

const LIMIT: usize = 256;

/// The standard macros an `include!` is written with.
pub(super) fn names(name: &str) -> bool {
    matches!(name, "include" | "concat" | "env")
}

/// A string literal that says what it holds: no escape, no raw form.
fn literal<'s>(c: &mut Tokens<'_, 's>) -> Result<&'s str> {
    let text = c.next()?;
    text.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .filter(|inner| !inner.contains(['\\', '"']))
        .ok_or_else(|| "unsupported Rust include! argument".into())
}

/// The path `include!` was given: one literal, or `concat!` of literals
/// and `env!("OUT_DIR")`. A relative path starts at the directory of the
/// file that holds the invocation, whatever module that is in.
pub(in crate::rust) fn target(mut args: Tokens<'_, '_>, dir: &Path, opts: &Options) -> Result<PathBuf> {
    let mut path = String::new();
    if args.peek() == "concat" {
        args.next()?;
        args.expect("!")?;
        let mut parts = args.group(args.peek())?;
        while !parts.t.is_empty() {
            if parts.peek() == "env" {
                parts.next()?;
                parts.expect("!")?;
                let mut name = parts.group(parts.peek())?;
                if literal(&mut name)? != "OUT_DIR" {
                    return Err("unsupported Rust include! argument".into());
                }
                name.eat(",");
                name.done()?;
                path.push_str(opts.out_dir.as_deref().ok_or(if opts.cargo {
                    "include! of a file under OUT_DIR: the Cargo messages name no single out_dir for this package"
                } else {
                    "include! of a file under OUT_DIR needs the Cargo build messages (--cargo-messages)"
                })?);
            } else {
                path.push_str(literal(&mut parts)?);
            }
            if !parts.eat(",") {
                parts.done()?;
            }
        }
    } else {
        path.push_str(literal(&mut args)?);
    }
    args.eat(",");
    args.done()?;
    if path.is_empty() {
        return Err("unsupported Rust include! argument".into());
    }
    Ok(dir.join(path))
}

/// Read every file the text may include, and those they include in turn.
/// The scan takes each invocation it can name, also one that a cfg or a
/// macro of the same name leaves unused: the expansion decides later, and
/// only asks for a text that was kept here. A file that cannot be read is
/// reported there, if it is needed.
pub(in crate::rust) fn freeze(text: &str, dir: &Path, opts: &Options, out: &mut Included) {
    let Ok(tokens) = lex::lex_as(text, opts.edition) else {
        return;
    };
    for (i, token) in tokens.iter().enumerate() {
        if token.text != "include" || !tokens.get(i + 1).is_some_and(|t| t.text == "!") {
            continue;
        }
        let mut rest = cursor(&tokens[i + 2..]);
        if !opening(rest.peek()) {
            continue;
        }
        let Ok(path) = rest.group(rest.peek()).and_then(|args| target(args, dir, opts)) else {
            continue;
        };
        if out.len() >= LIMIT || out.contains_key(&path) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let text: Arc<str> = text.into();
        out.insert(path.clone(), text.clone());
        freeze(&text, path.parent().unwrap_or(Path::new("")), opts, out);
    }
}

impl<'s> Expander<'_, 's> {
    /// The items of the file an invocation names, and the directory its own
    /// relative paths start from. The caller found no macro of the crate
    /// under the name `include`.
    pub(super) fn include(&mut self, args: Tokens<'_, 's>, line: u32) -> Result<(Vec<Token<'s>>, PathBuf)> {
        // Where rustc looks for the file of an invocation that a macro
        // wrote depends on where that macro was invoked from.
        if self.generated > 0 {
            return Err("unsupported Rust item macro 'include!' in a macro expansion".into());
        }
        // `concat!` and `env!` in the argument are the standard macros
        // unless the textual scope has others. Imports are checked at the
        // end, once all of them are known.
        if self.defs.iter().any(|d| matches!(d.name, "concat" | "env")) {
            return Err("a macro definition may shadow concat! or env! in include!".into());
        }
        let path = target(args, &self.dir, self.opts)?;
        let text = self
            .sources
            .includes
            .get(path.as_path())
            .ok_or_else(|| format!("include! names a file that was not read: {}", path.display()))?;
        self.remaining = self
            .remaining
            .checked_sub(8 + text.len() / 256)
            .ok_or("Rust macro expansion limit")?;
        let mut tokens = lex::lex_as(text, self.opts.edition).map_err(|e| format!("{}: {e}", path.display()))?;
        // rustc rejects an inner attribute at the head of an included file.
        if tokens.len() > 1 && tokens[0].text == "#" && tokens[1].text == "!" {
            return Err(format!("{}: inner attribute in an included file", path.display()));
        }
        // Locations are those of the including file, as for a macro.
        for token in &mut tokens {
            token.line = line;
        }
        self.calls.included = true;
        let dir = path.parent().unwrap_or(Path::new("")).to_owned();
        Ok((tokens, dir))
    }
}
