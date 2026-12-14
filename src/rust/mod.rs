//! Rust source front end for bare-metal Thumb. Read the source directly, producing
//! the same typed expressions, control-flow graphs and coverage points as the C
//! front end. In particular no compiler output stands in for the source.

mod expr;
mod lex;
mod stmt;

use crate::c::{ast::*, lex::Loc, lower, parse::Externs};
use lex::Token;
use std::{collections::HashMap, sync::Arc};

/// Build choices needed by a proof of a Rust function, including callers
/// whose proof follows its body. Kept separate from the C build options.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Assumptions {
    pub unchecked: bool,
    pub native_abi: bool,
}

type Result<T> = std::result::Result<T, String>;

/// Read a Rust source file from memory. See docs/rust.md for the supported subset.
pub fn parse_text(name: &str, src: &str) -> Result<Program> {
    crate::c::rust_text(name, src)
}

// A cursor is bounded by its item, block or argument list. Recovering from an
// unsupported body never resumes inside the body or consumes the next item.
#[derive(Clone, Copy)]
struct Cursor<'a> {
    t: &'a [Token<'a>],
    file: u16,
    end: u32,
}

impl<'a> Cursor<'a> {
    fn loc(&self) -> Loc {
        Loc {
            file: self.file,
            line: self.t.first().map_or(self.end, |t| t.line),
        }
    }

    fn peek(&self) -> &'a str {
        self.t.first().map_or("", |t| t.text)
    }

    fn next(&mut self) -> Result<&'a str> {
        let Some((t, rest)) = self.t.split_first() else {
            return Err("unexpected end of input".into());
        };
        self.t = rest;
        Ok(t.text)
    }

    fn eat(&mut self, s: &str) -> bool {
        if self.peek() != s {
            return false;
        }
        self.t = &self.t[1..];
        true
    }

    fn expect(&mut self, s: &str) -> Result<()> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(format!("expected '{s}', found '{}'", self.peek()))
        }
    }

    fn done(&self) -> Result<()> {
        if self.t.is_empty() {
            Ok(())
        } else {
            Err(format!("unexpected '{}'", self.peek()))
        }
    }

    fn ident(&mut self) -> Result<&'a str> {
        let name = self.next()?;
        if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') || name.contains(['"', '#', '\'']) {
            return Err(format!("expected a name, found '{name}'"));
        }
        Ok(name)
    }

    fn group(&mut self, open: &str) -> Result<Self> {
        self.expect(open)?;
        let mut stack = vec![open];
        for (i, tok) in self.t.iter().enumerate() {
            match tok.text {
                "(" | "[" | "{" => stack.push(tok.text),
                ")" | "]" | "}" => {
                    if !matches!(
                        (stack.pop(), tok.text),
                        (Some("("), ")") | (Some("["), "]") | (Some("{"), "}")
                    ) {
                        return Err(format!("mismatched '{}' on line {}", tok.text, tok.line));
                    }
                    if stack.is_empty() {
                        let part = Self {
                            t: &self.t[..i],
                            file: self.file,
                            end: tok.line,
                        };
                        self.t = &self.t[i + 1..];
                        return Ok(part);
                    }
                }
                _ => {}
            }
        }
        Err(format!("unclosed '{open}'"))
    }

    fn ty(&mut self, prog: &mut Program) -> Result<TypeId> {
        let ptr = self.eat("*");
        if ptr && !self.eat("const") {
            self.expect("mut")?;
        }
        let name = self.next()?;
        let ty = primitive(name).ok_or_else(|| format!("unsupported Rust type '{name}'"))?;
        if ptr {
            if ty == BOOL {
                return Err("pointers to bool".into());
            }
            Ok(prog.ptr_to(ty))
        } else {
            Ok(ty)
        }
    }
}

fn primitive(name: &str) -> Option<TypeId> {
    Some(match name {
        "bool" => BOOL,
        "u8" => UCHAR,
        "i8" => SCHAR,
        "u16" => USHORT,
        "i16" => SHORT,
        "u32" | "usize" => UINT,
        "i32" | "isize" => INT,
        "u64" => ULLONG,
        "i64" => LLONG,
        _ => return None,
    })
}

struct Item<'a> {
    name: &'a str,
    id: u32,
    body: Cursor<'a>,
}

fn signature(prog: &mut Program, f: &mut Func, mut head: Cursor<'_>, c_abi: bool) -> Result<()> {
    let mut args = head.group("(")?;
    let mut params = Vec::new();
    while !args.t.is_empty() {
        args.eat("mut");
        let name = args.ident()?;
        args.expect(":")?;
        let ty = args.ty(prog)?;
        params.push(ty);
        f.locals.push(Local { name: name.into(), ty });
        if !args.eat(",") {
            args.done()?;
        }
    }
    let ret = if head.eat("->") {
        if head.peek() == "(" {
            head.group("(")?.done()?;
            VOID
        } else {
            head.ty(prog)?
        }
    } else {
        VOID
    };
    head.done()?;
    // rustc's native ABI need not extend narrow arguments or results to a
    // register, unlike AAPCS. Limit it to single register scalars.
    if !c_abi && params.iter().chain([&ret]).any(|&t| t != VOID && prog.bits(t) != 32) {
        return Err("Rust ABI with non-word scalars (use extern \"C\")".into());
    }
    f.nparams = params.len();
    f.ty = Arc::new(FuncType {
        ret,
        params,
        proto: true,
        variadic: false,
        nonsecure: false,
    });
    Ok(())
}

/// Match the exact export spelling. Attributes that may select or rewrite the
/// item (including cfg and procedural macros) preclude a verdict on that body.
#[derive(Default)]
struct Export<'a> {
    symbol: Option<&'a str>,
    unsupported: Option<String>,
}

impl<'a> Export<'a> {
    fn attribute(&mut self, mut attr: Cursor<'a>, inner: bool) -> Result<()> {
        if attr.eat("unsafe") {
            let wrapped = attr.group("(")?;
            attr.done()?;
            attr = wrapped;
        }
        let key = attr.next()?;
        if attr.peek() == "::" {
            return Err(format!("unsupported attribute path '{key}::...'"));
        }
        match key {
            "no_mangle" | "export_name" if !inner => {
                if self.symbol.is_some() {
                    return Err("multiple export attributes".into());
                }
                self.symbol = Some(if key == "no_mangle" {
                    ""
                } else {
                    attr.expect("=")?;
                    attr.next()?
                        .strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        .filter(|s| {
                            !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.$".contains(&b))
                        })
                        .ok_or("unsupported Rust export name")?
                });
                attr.done()?;
            }
            "no_std" | "no_main" if inner => {}
            "inline" | "cold" | "must_use" | "allow" | "deny" | "warn" | "forbid" | "doc" | "link_section" => {}
            _ if inner => return Err(format!("unsupported Rust file attribute '{key}'")),
            "cfg" | "target_feature" | "track_caller" | "test" | "repr" | "panic_handler" | "rustfmt" => {
                self.unsupported = Some(format!("unsupported attribute '{key}'"));
            }
            _ => return Err(format!("unexpanded Rust attribute '{key}'")),
        }
        Ok(())
    }
}

fn items<'a>(prog: &mut Program, externs: &mut Externs, mut src: Cursor<'a>) -> Result<Vec<Item<'a>>> {
    let mut out = Vec::new();
    while !src.t.is_empty() {
        let mut export = Export::default();
        while src.eat("#") {
            let inner = src.eat("!");
            export.attribute(src.group("[")?, inner)?;
        }
        if src.t.is_empty() {
            break;
        }
        let loc = src.loc();
        if src.eat("pub") && src.peek() == "(" {
            src.group("(")?;
        }
        let before = src;
        // Skip an entire balanced item, including unsupported impls, macro
        // definitions and modules. Never look for exports inside their tokens.
        let body = loop {
            match src.peek() {
                ";" => {
                    src.next()?;
                    break None;
                }
                "{" => break Some(src.group("{")?),
                g @ ("(" | "[") => {
                    src.group(g)?;
                }
                "}" | ")" | "]" | "" => return Err(format!("incomplete Rust item on line {}", loc.line)),
                _ => {
                    src.next()?;
                }
            }
        };
        let mut head = before;
        let len = before.t.len() - src.t.len() - body.map_or(1, |b| b.t.len() + 2);
        head.t = &before.t[..len];
        // A raw identifier designates the same item. Item macros can
        // introduce a shadowing type even when it does not occur in the
        // invocation. An attribute macro can likewise introduce more items.
        let shadows_type = |name: &str| primitive(name.strip_prefix("r#").unwrap_or(name)).is_some();
        let shadows = match head.peek() {
            "type" | "struct" | "enum" | "union" | "mod" | "trait" => {
                head.t.get(1).is_some_and(|t| shadows_type(t.text))
            }
            "use" => head
                .t
                .iter()
                .chain(body.into_iter().flat_map(|b| b.t))
                .any(|t| shadows_type(t.text) || t.text == "*"),
            "extern" if head.t.get(1).is_some_and(|t| t.text == "crate") => head.t.iter().any(|t| shadows_type(t.text)),
            "macro_rules" => false,
            _ => {
                head.t
                    .windows(2)
                    .any(|w| w[0].text == "!" && matches!(w[1].text, "(" | "["))
                    || head.t.last().is_some_and(|t| t.text == "!") && body.is_some()
            }
        };
        if shadows {
            return Err(format!(
                "a declaration on line {} may shadow a primitive type",
                loc.line
            ));
        }
        let Some(symbol) = export.symbol else { continue };
        head.eat("const");
        head.eat("unsafe");
        let c_abi = head.eat("extern");
        if c_abi {
            head.eat("\"C\"");
        }
        if !head.eat("fn") {
            if head.peek() == "static" {
                continue;
            }
            return Err(format!("unsupported Rust export on line {}", loc.line));
        }
        let name = head.ident()?;
        let body = body.ok_or("missing Rust function body")?;
        let sym = if symbol.is_empty() { name } else { symbol };
        let empty = FuncType {
            ret: VOID,
            params: vec![],
            proto: true,
            variadic: false,
            nonsecure: false,
        };
        let mut f = Func::declaration(sym.into(), Arc::new(empty), false, false, loc);
        if let Err(e) = signature(prog, &mut f, head, c_abi) {
            f.locals.clear();
            f.unsupported = Some(e);
        } else {
            f.unsupported = export.unsupported;
        }
        f.body = Some(Body::default());
        let id = externs.define(prog, f)?;
        prog.rust.insert(
            id,
            Assumptions {
                unchecked: false,
                native_abi: !c_abi,
            },
        );
        prog.func_def_unit.resize(prog.funcs.len(), None);
        prog.func_def_unit[id as usize] = Some(prog.units.len() as u16);
        out.push(Item { name, id, body });
    }
    Ok(out)
}

struct Parser<'p, 'a> {
    prog: &'p mut Program,
    functions: &'p HashMap<&'a str, u32>,
    locals: Vec<Local>,
    scope: Vec<u32>,
    ret: TypeId,
    unchecked: bool,
}

pub(crate) fn parse_unit(prog: &mut Program, externs: &mut Externs, file: u16, src: &str) -> Result<()> {
    let tokens = lex::lex(src)?;
    let cursor = Cursor {
        t: &tokens,
        file,
        end: tokens.last().map_or(1, |t| t.line),
    };
    let items = items(prog, externs, cursor)?;
    let mut functions = HashMap::new();
    for i in &items {
        if functions.insert(i.name, i.id).is_some() {
            return Err(format!("ambiguous Rust definition of {}", i.name));
        }
    }
    for Item { id, body, .. } in items {
        let f = &prog.funcs[id as usize];
        let parsed = if let Some(why) = &f.unsupported {
            Err(why.clone())
        } else {
            let mut parser = Parser {
                functions: &functions,
                locals: f.locals.clone(),
                scope: (0..f.nparams as u32).collect(),
                ret: f.ty.ret,
                unchecked: false,
                prog,
            };
            parser.block(body, true, 0).and_then(|tree| {
                parser.prog.funcs[id as usize].locals = parser.locals;
                if parser.unchecked {
                    parser.prog.rust.get_mut(&id).unwrap().unchecked = true;
                }
                lower::lower(parser.prog, id, &tree).map_err(|e| e.msg)
            })
        };
        let f = &mut prog.funcs[id as usize];
        match parsed {
            Ok(cfg) => f.body = Some(cfg),
            Err(why) => {
                f.unsupported = Some(format!("Rust: {why} ({}:{})", prog.files[file as usize], f.loc.line));
                prog.unread_names.extend(
                    body.t
                        .iter()
                        .filter(|t| t.text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'))
                        .map(|t| Arc::from(t.text)),
                );
            }
        }
    }
    Ok(())
}
