//! Rust tokens, retaining the spelling and source line. Even in items we cannot
//! verify, braces in comments and literals must never delimit a function body.

/// Opaque fragments survive forwarding through a token tree. Some
/// kinds can also be recaptured when competing macro arms are present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FragmentKind {
    Item,
    Meta,
    Pattern,
    Vis,
    Type,
    Path,
    /// A literal or a literal expression, possibly with one leading minus.
    Literal {
        negative: bool,
    },
    /// Any other expression or a block.
    Other,
}

/// What an empty visibility leaves where it is transcribed. A matcher sees
/// it as the one fragment it is, and no item is ever read with it: the
/// lexer cannot build this spelling.
pub(super) const EMPTY_VIS: &str = "<vis>";

#[derive(Clone, Copy, Debug)]
pub(super) struct Fragment {
    pub len: u32,
    pub kind: FragmentKind,
}

#[derive(Clone, Debug)]
pub(super) struct Token<'a> {
    pub text: &'a str,
    pub line: u32,
    /// Length in tokens of an opaque macro fragment starting here. Other
    /// macro arms may consume the whole fragment, never its first literal.
    pub fragment: Option<Fragment>,
    /// Identifiers introduced by separate macro invocations must never
    /// accidentally capture a local with the same spelling.
    pub local: Option<std::sync::Arc<str>>,
}

impl Token<'_> {
    pub(super) fn local_name(&self) -> &str {
        self.local.as_deref().unwrap_or(self.text)
    }
}

/// Full token metadata matters when a generic body is read after its
/// crate's source buffers have gone away. Pack all spellings into one
/// buffer instead of allocating separately for every punctuation token.
#[derive(Clone)]
pub(super) struct Saved {
    text: String,
    tokens: Vec<SavedToken>,
}

#[derive(Clone)]
struct SavedToken {
    end: usize,
    line: u32,
    fragment: Option<Fragment>,
    local: Option<std::sync::Arc<str>>,
}

impl Saved {
    pub fn new<'s>(source: impl Iterator<Item = &'s Token<'s>>) -> Self {
        let mut text = String::new();
        let tokens = source
            .map(|t| {
                text.push_str(t.text);
                SavedToken {
                    end: text.len(),
                    line: t.line,
                    fragment: t.fragment,
                    local: t.local.clone(),
                }
            })
            .collect();
        Self { text, tokens }
    }

    pub fn tokens(&self) -> Vec<Token<'_>> {
        let mut start = 0;
        self.tokens
            .iter()
            .map(|t| {
                let text = &self.text[start..t.end];
                start = t.end;
                Token {
                    text,
                    line: t.line,
                    fragment: t.fragment,
                    local: t.local.clone(),
                }
            })
            .collect()
    }
}

type Length = Result<usize, &'static str>;

fn block_comment(s: &[u8]) -> Length {
    let mut depth = 1usize;
    let mut i = 2;
    while i < s.len() {
        if s[i..].starts_with(b"/*") {
            depth += 1;
            i += 2;
        } else if s[i..].starts_with(b"*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return Ok(i);
            }
        } else {
            i += 1;
        }
    }
    Err("unterminated block comment")
}

fn ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn ident_end(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && (ident_start(s[i]) || s[i].is_ascii_digit()) {
        i += 1;
    }
    i
}

fn number(s: &[u8]) -> Length {
    if matches!(s, [b'0', b'x' | b'o' | b'b', ..]) {
        // The parser checks the digits, radix and suffix together.
        return Ok(ident_end(s, 0));
    }
    let mut i = 0;
    let digits = |i: &mut usize| {
        while matches!(s.get(*i), Some(b'0'..=b'9' | b'_')) {
            *i += 1;
        }
    };
    digits(&mut i);
    // A range or a method call, e.g. 1..=2 or 1.wrapping_add(x), ends the number.
    if s.get(i) == Some(&b'.') && !s.get(i + 1).is_some_and(|&c| c == b'.' || ident_start(c)) {
        i += 1;
        digits(&mut i);
    }
    if matches!(s.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(s.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let start = i;
        digits(&mut i);
        if !s[start..i].iter().any(u8::is_ascii_digit) {
            return Err("missing exponent digits");
        }
    }
    Ok(ident_end(s, i))
}

fn string(s: &[u8], quote: usize) -> Length {
    let mut i = quote + 1;
    while i < s.len() {
        match s[i] {
            b'"' => return Ok(ident_end(s, i + 1)),
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
    Err("unterminated string")
}

fn raw_string(s: &[u8], prefix: usize) -> Length {
    let mut i = prefix;
    while s.get(i) == Some(&b'#') {
        i += 1;
    }
    let hashes = &s[prefix..i];
    if s.get(i) != Some(&b'"') || hashes.len() > 255 {
        return Err("invalid raw string prefix");
    }
    i += 1;
    while i < s.len() {
        if s[i] == b'"' && s[i + 1..].starts_with(hashes) {
            return Ok(ident_end(s, i + 1 + hashes.len()));
        }
        i += 1;
    }
    Err("unterminated raw string")
}

fn character(src: &str, quote: usize) -> Length {
    let s = src.as_bytes();
    let start = quote + 1;
    let len = match &s[start..] {
        [b'\\', b'x', a, b, ..] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => 4,
        [b'\\', b'u', b'{', rest @ ..] => {
            let i = rest.iter().take_while(|&&c| c.is_ascii_hexdigit() || c == b'_').count();
            if rest.get(i) != Some(&b'}') {
                return Err("invalid character escape");
            }
            i + 4
        }
        [b'\\', b'\\' | b'\'' | b'"' | b'n' | b'r' | b't' | b'0', ..] => 2,
        [b'\\' | b'\'' | b'\n' | b'\r', ..] | [] => return Err("invalid character literal"),
        _ => src[start..].chars().next().unwrap().len_utf8(),
    };
    if s.get(start + len) != Some(&b'\'') {
        return Err("unterminated character literal or unsupported lifetime");
    }
    Ok(ident_end(s, start + len + 1))
}

/// Whether a token of this spelling is one token only from Rust 2021 on: a
/// C string literal (`c"a"`, `cr"a"`, `cr#"a"#`) and a raw lifetime
/// (`'r#name`). Before, `c` and `cr` are names followed by a string, and
/// `'r` is a lifetime followed by `#` and a name (rustc 1.101 counts two
/// and three token trees in a macro of Rust 2018, and one from Rust 2021
/// on). The split shows only where tokens are counted or matched, which is
/// in a macro: anywhere else Rust 2018 has no use for the pieces.
pub(super) fn split_before_2021(text: &str) -> bool {
    text.starts_with("c\"") || text.starts_with("cr\"") || text.starts_with("cr#") || text.starts_with("'r#")
}

/// `joined`: the text is of Rust 2021 or later, or of no known edition. A
/// text of no known edition is lexed as Rust 2021 would, and the tokens
/// above are refused where they are counted (see `split_before_2021`).
fn token(src: &str, joined: bool) -> Length {
    let s = src.as_bytes();
    match s {
        [b'r', b'#', c, ..] if ident_start(*c) => Ok(ident_end(s, 2)),
        [b'r', b'#' | b'"', ..] => raw_string(s, 1),
        [b'b', b'r', b'#' | b'"', ..] => raw_string(s, 2),
        [b'c', b'r', b'#' | b'"', ..] if joined => raw_string(s, 2),
        [b'"', ..] => string(s, 0),
        [b'b', b'"', ..] => string(s, 1),
        [b'c', b'"', ..] if joined => string(s, 1),
        [b'b', b'\'', ..] => character(src, 1),
        [b'\'', b'r', b'#', c, ..] if joined && ident_start(*c) => Ok(ident_end(s, 3)),
        [b'\'', c, ..] if ident_start(*c) && s.get(2) != Some(&b'\'') => Ok(ident_end(s, 1)),
        [b'\'', ..] => character(src, 0),
        [b'0'..=b'9', ..] => number(s),
        [c, ..] if ident_start(*c) => Ok(ident_end(s, 0)),
        [b'<', b'<', b'=', ..] | [b'>', b'>', b'=', ..] | [b'.', b'.', b'.' | b'=', ..] => Ok(3),
        [b'-' | b'=', b'>', ..] => Ok(2),
        [c, b'=', ..] if b"+-*/%^!&|=<>".contains(c) => Ok(2),
        [a, b, ..] if a == b && b"&|<>.:".contains(a) => Ok(2),
        [c, ..] if b"()[]{}+-*/%^!&|=<>@.,;:#$?~".contains(c) => Ok(1),
        _ => Err("unsupported character in Rust source"),
    }
}

/// A doc comment in the arguments of a macro stands for a `doc`
/// attribute. Keep its raw string literal borrowed from the file by
/// its original spelling, a token no other literal can have.
pub(super) fn doc(text: &str) -> Option<&str> {
    match text.as_bytes() {
        [b'/', b'/', b'/', b'/', ..] | [b'/', b'*', b'*', b'*' | b'/', ..] => None,
        [b'/', b'/', b'/' | b'!', ..] => Some(text[3..].strip_suffix('\r').unwrap_or(&text[3..])),
        [b'/', b'*', b'*' | b'!', ..] => text[3..].strip_suffix("*/"),
        _ => None,
    }
}

/// A macro reads doc comments in its arguments as attributes. In a
/// definition rustc discards them from matchers, but keeps them in
/// transcribers, which can make more invocations or definitions.
#[derive(Clone, Copy)]
enum Group {
    Source,
    Invocation,
    Definition,
    Matcher,
    Transcriber,
}

impl Group {
    fn open(self, before: &[Token<'_>]) -> Self {
        let previous = before.last().map(|t| t.text);
        match self {
            Self::Matcher | Self::Invocation => self,
            Self::Definition if previous == Some("=>") => Self::Transcriber,
            Self::Definition => Self::Matcher,
            _ if previous == Some("!") => Self::Invocation,
            _ if matches!(before, [.., kw, bang, _] if kw.text == "macro_rules" && bang.text == "!") => {
                Self::Definition
            }
            _ => self,
        }
    }
}

/// The tokens of a text that is no part of a crate with an edition of its
/// own: an option, a text made here, the library's source.
pub(super) fn lex(src: &str) -> Result<Vec<Token<'_>>, String> {
    lex_as(src, None)
}

/// The tokens of a text of a crate of that edition.
pub(super) fn lex_as(src: &str, edition: Option<u16>) -> Result<Vec<Token<'_>>, String> {
    let joined = edition.is_none_or(|year| year >= 2021);
    let mut src = src.strip_prefix('\u{feff}').unwrap_or(src);
    // An interpreter directive can contain arbitrary text on its first line.
    if let Some(rest) = src.strip_prefix("#!")
        && !rest.trim_start().starts_with('[')
    {
        return Err("line 1: unsupported Rust shebang".into());
    }
    let mut out = Vec::new();
    let mut line = 1usize;
    let mut groups = Vec::new();
    while !src.is_empty() {
        let (len, keep) = match src.as_bytes() {
            [b'/', b'/', ..] => (Ok(src.find('\n').unwrap_or(src.len())), false),
            [b'/', b'*', ..] => (block_comment(src.as_bytes()), false),
            [b' ' | b'\t'..=b'\r', ..] => (Ok(1), false),
            _ => (token(src, joined), true),
        };
        let (text, rest) = src.split_at(len.map_err(|why| format!("line {line}: {why}"))?);
        let number = line.try_into().map_err(|_| "too many lines")?;
        let make = |text| Token {
            fragment: None,
            local: None,
            text,
            line: number,
        };
        let group = groups.last().copied().unwrap_or(Group::Source);
        if keep {
            match text {
                "(" | "[" | "{" => groups.push(group.open(&out)),
                ")" | "]" | "}" => {
                    groups.pop();
                }
                _ => {}
            }
            out.push(make(text));
        } else if matches!(group, Group::Invocation | Group::Transcriber) && doc(text).is_some() {
            out.push(make("#"));
            if text.as_bytes()[2] == b'!' {
                out.push(make("!"));
            }
            out.extend(["[", "doc", "=", text, "]"].map(make));
        }
        line += text.bytes().filter(|&b| b == b'\n').count();
        src = rest;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spellings(src: &str) -> Vec<&str> {
        lex(src).unwrap().into_iter().map(|t| t.text).collect()
    }

    #[test]
    fn source_lines() {
        let src = "\u{feff}//! }\r\n/** { /* /* } */ */\n */ fn\tfoo\n(\n) {\"\\\"\r\n}\" } // {";
        let tokens = lex(src).unwrap();
        assert_eq!(
            tokens.iter().map(|t| (t.text, t.line)).collect::<Vec<_>>(),
            [
                ("fn", 3),
                ("foo", 3),
                ("(", 4),
                (")", 5),
                ("{", 5),
                ("\"\\\"\r\n}\"", 5),
                ("}", 6)
            ]
        );
    }

    #[test]
    fn macro_doc_comments() {
        let tokens = lex("call! { /// text\r\n (/*! a\n/* */ b */) }\n/// hidden\nfn f() {}").unwrap();
        assert_eq!(
            tokens.iter().map(|t| (t.text, t.line)).collect::<Vec<_>>(),
            [
                ("call", 1),
                ("!", 1),
                ("{", 1),
                ("#", 1),
                ("[", 1),
                ("doc", 1),
                ("=", 1),
                ("/// text\r", 1),
                ("]", 1),
                ("(", 2),
                ("#", 2),
                ("!", 2),
                ("[", 2),
                ("doc", 2),
                ("=", 2),
                ("/*! a\n/* */ b */", 2),
                ("]", 2),
                (")", 3),
                ("}", 3),
                ("fn", 5),
                ("f", 5),
                ("(", 5),
                (")", 5),
                ("{", 5),
                ("}", 5)
            ]
        );
        assert_eq!(doc(tokens[7].text), Some(" text"));
        assert_eq!(doc(tokens[15].text), Some(" a\n/* */ b "));
    }

    #[test]
    fn opaque_literals() {
        let literals = [
            r#""} \\ \" {""#,
            r#"b"// }""#,
            r##"cr#"/*"#"##,
            r###"br##" } "# { "##"###,
            r##"r#"#[unsafe(no_mangle)] pub extern "C" fn nope() {}"#"##,
            r"'\''",
            r"b'\x7d'",
            r"'\u{7d}'",
            "'🦀'",
            "'a'",
            "'{'",
        ];
        assert_eq!(spellings(&literals.join(" ")), literals);
        assert_eq!(
            spellings("'a 'static '_ 'r#for r#fn"),
            ["'a", "'static", "'_", "'r#for", "r#fn"]
        );
    }

    #[test]
    fn numbers_and_operators() {
        assert_eq!(spellings("#![no_std]"), ["#", "!", "[", "no_std", "]"]);
        assert_eq!(
            spellings("1..=2 3..n 0xff_u8.wrapping_add(0b0101)"),
            [
                "1",
                "..=",
                "2",
                "3",
                "..",
                "n",
                "0xff_u8",
                ".",
                "wrapping_add",
                "(",
                "0b0101",
                ")"
            ]
        );
        assert_eq!(
            spellings("0o77 42usize 1. 1.02e-3f32 1e+3"),
            ["0o77", "42usize", "1.", "1.02e-3f32", "1e+3"]
        );
        assert_eq!(
            spellings("x::f()->u32{a<<=b>>2&&c!=d||e>=0} +/**/= > >"),
            [
                "x", "::", "f", "(", ")", "->", "u32", "{", "a", "<<=", "b", ">>", "2", "&&", "c", "!=", "d", "||",
                "e", ">=", "0", "}", "+", "=", ">", ">"
            ]
        );
    }

    #[test]
    fn invalid_input() {
        assert!(lex("#!/bin/example").is_err());
        for bad in ["/* /* */", "r##\"x\"#", "\"\\", "b'}", "1e-", "'ä", "💡", "`"] {
            let e = lex(&format!("a\r\n{bad}")).unwrap_err();
            assert!(e.starts_with("line 2:"), "{bad} => {e}");
        }
    }
}
