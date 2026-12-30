//! The extent of one `item` fragment. In a matcher a comma can immediately
//! follow a function body, so looking at the token after a brace cannot
//! distinguish the body from a braced const argument in the signature.
//! Only the boundary is decided here. Attributes and inner macros are
//! processed on the items that the transcriber actually emits.

use super::{Result, Tokens, extent, invocation, opening, rules};
use crate::rust::lex::FragmentKind;

pub(super) fn capture(input: &mut Tokens<'_, '_>) -> Result<()> {
    while input.peek() == "#" && input.t[0].fragment.is_none() {
        input.next()?;
        input.group("[")?;
    }
    if input
        .t
        .first()
        .is_some_and(|t| t.fragment.is_some_and(|f| f.kind == FragmentKind::Item))
    {
        return rules::tree(input);
    }
    if input.t.first().is_some_and(rules::is_visibility) {
        rules::tree(input)?;
    } else if input.eat("pub") && input.peek() == "(" {
        input.group("(")?;
    }
    if input.t.first().is_some_and(|t| t.fragment.is_some()) {
        return Err("opaque Rust macro fragment in item".into());
    }

    if input.peek() == "macro_rules" && input.t.get(1).is_some_and(|t| t.text == "!") {
        input.next()?;
        input.next()?;
        input.ident()?;
        return macro_body(input);
    }
    if invocation(input).is_some() {
        input.expect("!")?;
        return macro_body(input);
    }

    // These declarations include their own semicolon. Braces can hold
    // an initializer, an import list or the arguments of another macro.
    if matches!(input.peek(), "static" | "type" | "use")
        || input.peek() == "const" && input.t.get(2).is_some_and(|t| t.text == ":")
        || input.peek() == "extern" && input.t.get(1).is_some_and(|t| t.text == "crate")
    {
        while !input.eat(";") {
            rules::tree(input)?;
        }
        return Ok(());
    }

    input.eat("const");
    input.eat("async");
    input.eat("unsafe");
    if input.eat("extern") {
        if input.peek().starts_with('"') {
            input.next()?;
        }
        if input.peek() == "{" {
            return rules::tree(input);
        }
    }
    if !matches!(
        input.peek(),
        "fn" | "struct" | "enum" | "union" | "trait" | "impl" | "mod"
    ) {
        // rustc commits to parsing an item. An unknown start must not
        // turn into a later catch-all arm.
        return Err("unsupported Rust macro item boundary".into());
    }
    loop {
        match input.peek() {
            "" => return Err("incomplete Rust macro item".into()),
            ";" | "{" => return rules::tree(input),
            _ if input.t[0].fragment.is_some() => rules::tree(input)?,
            "<" | "<<" => extent::angles(input)?.whole()?,
            // A braced macro in a type position could be mistaken for
            // the body. A never return type, on the other hand, is `-> !`.
            "->" => {
                input.next()?;
                input.eat("!");
            }
            "!" if input.t.get(1).is_some_and(|t| t.text == "{") => {
                return Err("ambiguous Rust macro item boundary".into());
            }
            _ => rules::tree(input)?,
        }
    }
}

fn macro_body(input: &mut Tokens<'_, '_>) -> Result<()> {
    let open = input.peek();
    if !opening(open) {
        return Err("expected a Rust macro item body".into());
    }
    input.group(open)?;
    if open != "{" {
        input.expect(";")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::capture;
    use crate::rust::{cfg::cursor, lex::lex};

    #[test]
    fn one_item_leaves_the_matchers_separator() {
        // Each of these matches `($i:item, next)` in rustc.
        for item in [
            "#[allow(unused)] pub(in super) unsafe extern \"C\" fn f() -> ! { loop {} }",
            "async fn f<T: Bound<{ 2 }>>() where T: More<{ 3 }> { () }",
            "const fn f() -> u8 { 1 }",
            "fn declaration();",
            "pub struct Unit;",
            "struct Pair(u8, u8);",
            "struct Record<const N: usize> { data: [u8; N] }",
            "enum E { A, B(u8) }",
            "union U { a: u8, b: u16 }",
            "unsafe trait Tr { fn f(); }",
            "unsafe impl Tr for Unit { fn f() {} }",
            "mod inner { fn f() {} }",
            "mod other;",
            "pub(crate) use crate::{a, b::{c, d}};",
            "extern crate core as lib;",
            "unsafe extern \"C\" { fn other(); }",
            "pub type Words = Array<{ 3 }>;",
            "const _: () = { let x = [1; 3]; };",
            "static mut COUNT: u32 = { 2 };",
            "macro_rules! define { () => {} }",
            "macro_rules! define (() => {});",
            "crate::nested::call! { anything }",
            "call![a, b];",
            "call!(());",
        ] {
            let text = format!("{item}, next");
            let tokens = lex(&text).unwrap();
            let mut input = cursor(&tokens);
            capture(&mut input).unwrap_or_else(|why| panic!("{item}: {why}"));
            assert!(input.t.iter().map(|t| t.text).eq([",", "next"]), "{item}");
        }
    }
}
