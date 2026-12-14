//! Resolve the local traits named by a generic parameter before looking
//! up any method on the concrete owner. A bound can be inline or in a
//! where clause, and the trait path is relative to the generic function.

use super::*;

pub(super) fn interfaces(
    signature: Cursor<'_>,
    names: &Names,
    module: &str,
    parameter: &str,
    owner: TypeId,
) -> Result<Vec<String>> {
    // In a parameter list, `Trait<Word = u32>>` closes both the
    // associated equality and the function's generic parameters.
    let mut tokens = Vec::new();
    for token in signature.t {
        if token.text == ">>" {
            let gt = Token {
                text: ">",
                ..token.clone()
            };
            tokens.extend([gt.clone(), gt]);
        } else {
            tokens.push(token.clone());
        }
    }
    let mut head = Cursor::new(&tokens, signature.file);
    let mut traits = Vec::new();
    let mut bound = |c: &mut Cursor<'_>| -> Result<()> {
        if !c.eat(":") {
            return Ok(());
        }
        loop {
            if c.peek().starts_with('\'') {
                c.next()?;
            } else {
                let path = methods::qualified(c, names, module)?;
                if !names.interfaces.get(&owner).is_some_and(|v| v.contains(&path)) {
                    return Err(format!("unresolved Rust bound '{parameter}: {path}'"));
                }
                if c.eat("<") {
                    while !c.eat(">") {
                        let item = names.item_path(Some(owner), Some(&path), module, c.ident()?);
                        c.expect("=")?;
                        let start = *c;
                        let ty = c.scalar_type(names, module)?;
                        let target = Cursor::new(&start.t[..start.t.len() - c.t.len()], c.file);
                        if names.types.named.get(&item) != Some(&ty)
                            || names.primitive_names.get(&item)
                                != associated::primitive_target(names, module, target).as_ref()
                        {
                            return Err(format!("unsatisfied Rust associated type '{item}'"));
                        }
                        if !c.eat(",") {
                            c.expect(">")?;
                            break;
                        }
                    }
                }
                if !traits.contains(&path) {
                    traits.push(path);
                }
            }
            if !c.eat("+") {
                return Ok(());
            }
        }
    };
    head.expect("<")?;
    while !head.eat(">") {
        if head.eat(parameter) {
            bound(&mut head)?;
            if !matches!(head.peek(), "," | ">") {
                return Err("unsupported Rust trait bound".into());
            }
        } else {
            while !matches!(head.peek(), "," | ">") {
                if head.next()? == "<" {
                    return Err("nested Rust trait bound".into());
                }
            }
        }
        head.eat(",");
    }
    if let Some(i) = head.t.iter().position(|t| t.text == "where") {
        head.t = &head.t[i + 1..];
        while !head.t.is_empty() {
            if head.eat(parameter) {
                bound(&mut head)?;
                if !head.eat(",") {
                    head.done()?;
                }
            } else {
                while !head.t.is_empty() && !head.eat(",") {
                    if matches!(head.next()?, "<" | ">") {
                        return Err("nested Rust trait bound".into());
                    }
                }
            }
        }
    }
    Ok(traits)
}
