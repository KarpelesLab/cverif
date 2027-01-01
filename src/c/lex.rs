//! C lexer and preprocessor.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc as Rc; // shared read-only between verification threads

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct Loc {
    pub file: u16,
    pub line: u32,
}

#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct CError {
    pub loc: Loc,
    pub msg: String,
}

pub type Res<T> = Result<T, CError>;

pub fn err<T>(loc: Loc, msg: impl Into<String>) -> Res<T> {
    Err(CError { loc, msg: msg.into() })
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Tok {
    Ident(Rc<str>),
    /// Preprocessing number, converted by the parser.
    Num(Rc<str>),
    Str(Rc<[u8]>),
    /// Wide string literal: little-endian code units of the given size, no terminator.
    WStr(Rc<[u8]>, u8),
    Char(u32),
    Punct(&'static str),
    /// A preprocessing token that is no C token: a stray character (`@`, `` ` ``, `\\`, a
    /// character outside the basic set) or a lone quote that ends no literal.  It may sit in a
    /// skipped conditional group or a macro that is never expanded, as GCC accepts; one that
    /// reaches the parser is an error there.
    Other(Rc<str>),
    Eof,
    /// A character constant of one plain `char` (`'a'`, `'\xff'`): the byte, whose value as an
    /// `int` depends on whether plain `char` is signed (GCC and clang: `'\xff'` is 255 or -1).
    /// `Char` is a character constant of several characters, whose value does not
    /// (`'\xff\xff'` is 65535 either way).
    PlainChar(u8),
    /// A character constant with a prefix, of one character (`L'a'`, `u'a'`, `U'a'`): its
    /// value and the prefix (`b'L'`, `b'u'` or `b'U'`).  Its type is `wchar_t`, `char16_t`
    /// or `char32_t`, unsigned types here, which the unit's compiler and options choose
    /// (the parser knows them): `L'\xffffffff' > 0`, and `sizeof(u'a')` is 2.  (The
    /// `u8'a'` of C23 is not read as a constant: `u8` is an identifier before C23.)
    WChar(u32, u8),
    /// A string literal with the prefix `U` (an array of `char32_t`): little-endian code
    /// units of 4 bytes, no terminator.  (`WStr` is one with the prefix `L` or `u`.)
    UStr(Rc<[u8]>),
    /// A string literal with the prefix `u8`: its bytes, no terminator.  An array of `char`
    /// before C23 and of `char8_t`, an `unsigned char`, from C23 on.
    U8Str(Rc<[u8]>),
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub loc: Loc,
    /// First token on its line.
    pub bol: bool,
    /// Preceded by whitespace.
    pub space: bool,
    /// What macro replacement left on this token (see [`Mark`]); None: nothing.
    hide: Option<Mark>,
    /// Exact spelling for literals whose decoded value loses information.
    /// A thin pointer fits the padding of a token on 64-bit hosts. It is
    /// shared by expansions, then released before parsing the translation unit.
    literal: Option<Rc<String>>,
    /// The not_sure answers whose other value could change this token, or whether it is
    /// there at all (see [`Dep`]).
    dep: Dep,
}

/// What macro replacement left on a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mark {
    /// It names a macro, and was found while that macro was being replaced (in the rescan of
    /// its replacement list, or in a replacement nested in it): it is not replaced, there or
    /// anywhere it is scanned again later (C11 6.10.3.4p2).
    painted: bool,
    /// What decides the white space before it (see [`Lead`]).
    lead: Lead,
}

/// What decides whether white space precedes a token: itself (as it was written), or the
/// name of a macro or the parameter whose replacement it begins, which had none (`No`) or
/// some (`Yes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ws {
    Own,
    No,
    Yes,
}

/// The white space before a token that macro replacement produced or moved, which `#` turns
/// into one space of its string (C11 6.10.3.2p2 says "white space between the argument's
/// preprocessing tokens" and no more: what follows is what `arm-none-eabi-gcc -E` was
/// observed to give, and `tests/prepro_rescan.rs` compares with it).
///
/// Between two tokens of a scan lie the starts and the ends of replacements:
/// - where the replacement of a macro starts, the white space of the macro's name;
/// - where an argument starts that replaces a parameter (not the first token of the
///   replacement list, not the right operand of `##`), the white space of the parameter (of
///   the `#` for a stringized one);
/// - where either ends.
///
/// Going through them in order, the first start decides: white space if its name had some.
/// A start without white space decides that there is none, unless an end comes right after
/// it or after the starts that follow it (what it started gave no token): then the next
/// start decides, and with no start left the token's own white space.  A `Lead` is what a
/// run of them does: `own` is what decides after it when nothing did before it, `no` when a
/// start without white space did.
///
/// clang gives the same except, in places, where something that gave no token lies before
/// the token: an argument, a macro whose replacement list is not empty, a macro at the end
/// of an argument, or any after a start without white space (clang lets that start decide).
/// `own_doubt` and `no_doubt` say whether the run has one of these (`EMPTY`), for the same
/// two cases: a `#` that needs such white space is done as GCC does it for a unit GCC
/// built, and refused for any other (see `Preprocessor::stringize`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Lead {
    own: Ws,
    no: Ws,
    own_doubt: u8,
    no_doubt: u8,
}

impl Lead {
    const NONE: Lead = Lead {
        own: Ws::Own,
        no: Ws::No,
        own_doubt: 0,
        no_doubt: 0,
    };
    /// The end of a replacement or of an argument.
    const END: Lead = Lead {
        own: Ws::Own,
        no: Ws::Own,
        own_doubt: 0,
        no_doubt: Lead::EMPTY,
    };
    /// Something that gave no token is in the run, where GCC and clang may differ.
    const EMPTY: u8 = 1;
    /// Something whose white space is not modelled is in the run.
    const UNSURE: u8 = 2;

    /// The start of the replacement of a name, or of the argument of a parameter, that had
    /// white space before it or not.
    fn begin(white: bool) -> Lead {
        Lead {
            own: if white { Ws::Yes } else { Ws::No },
            no: Ws::No,
            own_doubt: 0,
            no_doubt: 0,
        }
    }

    /// A macro with an empty replacement list, replaced: its start and its end.
    fn gone(white: bool) -> Lead {
        Lead {
            own: if white { Ws::Yes } else { Ws::Own },
            no: Ws::Own,
            own_doubt: 0,
            no_doubt: Lead::EMPTY,
        }
    }

    /// This run, then `next`.
    fn then(self, next: Lead) -> Lead {
        let go = |s: Ws, doubt: u8| match s {
            Ws::Own => (next.own, doubt | next.own_doubt),
            Ws::No => (next.no, doubt | next.no_doubt),
            Ws::Yes => (Ws::Yes, doubt),
        };
        let (own, own_doubt) = go(self.own, self.own_doubt);
        let (no, no_doubt) = go(self.no, self.no_doubt);
        Lead {
            own,
            no,
            own_doubt,
            no_doubt,
        }
    }

    fn doubted(self, doubt: u8) -> Lead {
        Lead {
            own_doubt: self.own_doubt | doubt,
            no_doubt: self.no_doubt | doubt,
            ..self
        }
    }
}

/// A set of the not_sure answers of a unit: bit `i` for its atom `i` (see [`Atoms`]), and
/// [`DEP_MANY`] for any atom past the 127th, which no reading changes: what depends on one
/// is not verified.
pub(crate) type Dep = u128;

/// The atoms past the 127th of a unit.
pub(crate) const DEP_MANY: Dep = 1 << 127;

/// The atom of whether the unit was built with `-fsingle-precision-constant` (see
/// `Preprocessor::single_constants`).
pub(crate) const SINGLE_CONSTANT: &str = "-fsingle-precision-constant";

/// Whether the preprocessing number `s` is a floating constant without a suffix (one that
/// ends in a digit or a `.`: `1.0`, `1.`, `1e5`, `0x1p3`).  A hexadecimal one is floating
/// only with its binary exponent (`0x1.8` is no constant).
fn unsuffixed_float(s: &str) -> bool {
    let hex = s.starts_with("0x") || s.starts_with("0X");
    let floating = if hex {
        s.contains(['p', 'P'])
    } else {
        s.contains(['.', 'e', 'E'])
    };
    floating && s.ends_with(|c: char| c.is_ascii_digit() || c == '.')
}

/// The not_sure answers of one translation unit: what cverif cannot know of the compiler
/// that built it, so that the unit is read under each answer (see `Preprocessor::eval_if`).
/// An atom is either
/// - a feature query, `__has_builtin(x)`, `__has_attribute(x)`, `__has_include(<x.h>)` of a
///   header not found, ... (0 or some nonzero value);
/// - whether the compiler has a query operator, `defined(__has_builtin)`;
/// - or the truth of a whole `#if` whose value cannot be decided otherwise (it depends on a
///   predefined macro whose value only the compiler knows, such as `__ARM_FEATURE_LDREX`, or
///   compares the value of a query): `#if <the expression as expanded>`.
///
/// Keys are stable between readings: the atoms of a unit are numbered once, in the order
/// the readings meet them.
#[derive(Clone, Debug, Default)]
pub(crate) struct Atoms {
    pub keys: Vec<String>,
}

impl Atoms {
    /// The atom of `key` (added if new), as (index, its bit).
    pub fn atom(&mut self, key: &str) -> (usize, Dep) {
        let i = match self.keys.iter().position(|k| k == key) {
            Some(i) => i,
            None => {
                self.keys.push(key.to_string());
                self.keys.len() - 1
            }
        };
        (i, if i < 127 { 1 << i } else { DEP_MANY })
    }

    /// Whether the atom `i` holds in the first reading, which every other reading flips some
    /// of: the compiler has the query operators (`defined(__has_builtin)`, see
    /// `has::is_query`), and nothing else.
    pub fn first(&self, i: usize) -> bool {
        (self.keys[i].strip_prefix("defined("))
            .and_then(|k| k.strip_suffix(')'))
            .is_some_and(super::has::is_query)
    }

    /// The value of atom `i` in the reading that flips `flips`.
    pub fn value(&self, i: usize, flips: Dep) -> bool {
        self.first(i) != (i < 127 && flips >> i & 1 == 1)
    }

    /// The key of atom `i` as the source spells it: `__has_extension(x)` for
    /// `__has_extension@2(x)` (the definition a macro had there, see `Preprocessor::opaque`).
    pub fn spelled(&self, i: usize) -> String {
        let k = &self.keys[i];
        let mut out = String::with_capacity(k.len());
        let mut chars = k.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '@' && chars.peek().is_some_and(char::is_ascii_digit) {
                while chars.peek().is_some_and(char::is_ascii_digit) {
                    chars.next();
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    /// The keys of the atoms of `dep`.
    pub fn keys_of(&self, dep: Dep) -> String {
        let keys: Vec<String> = (0..self.keys.len().min(127))
            .filter(|&i| dep >> i & 1 == 1)
            .map(|i| self.spelled(i))
            .collect();
        keys.join(", ")
    }

    /// The atoms of `dep` with the values `flips` gives them, in words (`__has_builtin(x) is
    /// 0`, `defined(__has_builtin) is true`, `#if X > 1 is false`).
    pub fn describe(&self, dep: Dep, flips: Dep) -> String {
        let words: Vec<String> = (0..self.keys.len().min(127))
            .filter(|&i| dep >> i & 1 == 1)
            .map(|i| {
                let v = self.value(i, flips);
                let k = &self.spelled(i);
                if k == SINGLE_CONSTANT {
                    format!("built {} {k}", if v { "with" } else { "without" })
                } else if k.starts_with("#if ") || k.starts_with("defined(") {
                    format!("{k} is {v}")
                } else {
                    format!("{k} is {}", if v { "nonzero" } else { "0" })
                }
            })
            .collect();
        words.join(", ")
    }
}

impl Token {
    /// The not_sure answers this token depends on.
    pub(crate) fn dep(&self) -> Dep {
        self.dep
    }

    /// Whether it is a macro's name that is never to be replaced (see [`Mark`]).
    fn painted(&self) -> bool {
        self.hide.is_some_and(|m| m.painted)
    }

    fn paint(&mut self) {
        let lead = self.lead();
        self.hide = Some(Mark { painted: true, lead });
    }

    fn lead(&self) -> Lead {
        self.hide.map_or(Lead::NONE, |m| m.lead)
    }

    fn set_lead(&mut self, lead: Lead) {
        let painted = self.painted();
        self.hide = (painted || lead != Lead::NONE).then_some(Mark { painted, lead });
    }

    /// Whether white space precedes it, as `#` sees it (a new line among the arguments of a
    /// macro is white space).
    fn white(&self) -> bool {
        match self.lead().own {
            Ws::Own => self.space || self.bol,
            Ws::No => false,
            Ws::Yes => true,
        }
    }

    pub fn is_punct(&self, p: &str) -> bool {
        matches!(self.tok, Tok::Punct(q) if q == p)
    }

    pub fn ident(&self) -> Option<&Rc<str>> {
        match &self.tok {
            Tok::Ident(s) => Some(s),
            _ => None,
        }
    }

    /// Before preprocessing has finished, a literal's source spelling
    /// takes precedence over the diagnostic rendering of its value.
    fn push_spelling(&self, out: &mut String) {
        if let Some(raw) = &self.literal {
            out.push_str(raw);
        } else {
            out.push_str(&self.text());
        }
    }

    pub fn text(&self) -> String {
        match &self.tok {
            Tok::Ident(s) => s.to_string(),
            Tok::Num(s) => s.to_string(),
            Tok::Str(b) | Tok::U8Str(b) => {
                let mut s = String::from(if matches!(self.tok, Tok::U8Str(_)) {
                    "u8\""
                } else {
                    "\""
                });
                for &c in b.iter() {
                    match c {
                        b'"' => s.push_str("\\\""),
                        b'\\' => s.push_str("\\\\"),
                        b'\n' => s.push_str("\\n"),
                        0x20..=0x7e => s.push(c as char),
                        _ => s.push_str(&format!("\\{c:03o}")),
                    }
                }
                s.push('"');
                s
            }
            Tok::WStr(..) => "L\"...\"".into(),
            Tok::UStr(..) => "U\"...\"".into(),
            Tok::Char(c) | Tok::WChar(c, _) => format!("{c}"),
            Tok::PlainChar(c) => format!("{c}"),
            Tok::Punct(p) => p.to_string(),
            Tok::Other(s) => s.to_string(),
            Tok::Eof => String::new(),
        }
    }
}

const PUNCTS: &[&str] = &[
    "<<=", ">>=", "...", "->", "++", "--", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "*=", "/=", "%=", "+=",
    "-=", "&=", "^=", "|=", "##", "[", "]", "(", ")", "{", "}", ".", "&", "*", "+", "-", "~", "!", "/", "%", "<", ">",
    "^", "|", "?", ":", ";", "=", ",", "#",
];

const DIGRAPHS: &[(&str, &str)] = &[
    ("%:%:", "##"),
    ("<:", "["),
    (":>", "]"),
    ("<%", "{"),
    ("%>", "}"),
    ("%:", "#"),
];

fn read_escape(b: &[u8], i: &mut usize) -> u32 {
    // b[*i] is the character after the backslash.
    let c = b[*i];
    *i += 1;
    match c {
        b'n' => 10,
        b't' => 9,
        b'r' => 13,
        b'a' => 7,
        b'b' => 8,
        b'f' => 12,
        b'v' => 11,
        b'e' => 27,
        b'x' => {
            let mut v = 0u32;
            while *i < b.len() && b[*i].is_ascii_hexdigit() {
                v = v.wrapping_mul(16) + (b[*i] as char).to_digit(16).unwrap();
                *i += 1;
            }
            v
        }
        b'0'..=b'7' => {
            let mut v = (c - b'0') as u32;
            let mut n = 1;
            while n < 3 && *i < b.len() && (b'0'..=b'7').contains(&b[*i]) {
                v = v * 8 + (b[*i] - b'0') as u32;
                *i += 1;
                n += 1;
            }
            v
        }
        _ => c as u32,
    }
}

pub fn tokenize(src: &str, file: u16) -> Res<Vec<Token>> {
    // Generated tables repeat a small alphabet of numbers. Share their
    // spellings, and repeated identifiers in large headers, while lexing
    // this file. Bound the table for files containing all distinct names.
    // Only the spelling is shared. Locations and macro state stay local.
    let mut spellings = std::collections::HashSet::<Rc<str>>::new();
    let mut spelling = |s: &str| -> Rc<str> {
        if src.len() < 4096 || s.len() > 64 {
            return Rc::from(s);
        }
        if let Some(found) = spellings.get(s) {
            return found.clone();
        }
        let word: Rc<str> = Rc::from(s);
        if spellings.len() < 4096 {
            spellings.insert(word.clone());
        }
        word
    };
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1u32;
    let mut bol = true;
    let mut space = false;
    while i < b.len() {
        let c = b[i];
        let loc = Loc { file, line };
        if c == b'\n' {
            line += 1;
            bol = true;
            space = false;
            i += 1;
            continue;
        }
        if c == b'\\' && i + 1 < b.len() && (b[i + 1] == b'\n' || (b[i + 1] == b'\r' && b.get(i + 2) == Some(&b'\n'))) {
            i += if b[i + 1] == b'\n' { 2 } else { 3 };
            line += 1;
            space = true;
            continue;
        }
        if c == b' ' || c == b'\t' || c == b'\r' || c == 0x0c || c == 0x0b {
            space = true;
            i += 1;
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                if b[i] == b'\\' && b.get(i + 1) == Some(&b'\n') {
                    line += 1;
                    i += 1;
                }
                i += 1;
            }
            space = true;
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            loop {
                if i + 1 >= b.len() {
                    return err(loc, "unterminated comment");
                }
                if b[i] == b'*' && b[i + 1] == b'/' {
                    i += 2;
                    break;
                }
                if b[i] == b'\n' {
                    line += 1;
                }
                i += 1;
            }
            space = true;
            continue;
        }
        let start = i;
        let tok = if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            i += 1;
            while i < b.len() {
                let d = b[i];
                if (d == b'+' || d == b'-') && matches!(b[i - 1], b'e' | b'E' | b'p' | b'P') {
                    // exponent sign, unless this is a hex integer like 0xE+1
                    let hex = src[start..i].starts_with("0x") || src[start..i].starts_with("0X");
                    if hex && !matches!(b[i - 1], b'p' | b'P') {
                        break;
                    }
                    i += 1;
                } else if d.is_ascii_alphanumeric() || d == b'.' || d == b'_' {
                    i += 1;
                } else {
                    break;
                }
            }
            Tok::Num(spelling(&src[start..i]))
        } else if (c == b'"' || c == b'\'')
            || ((c == b'L' || c == b'u' || c == b'U') && matches!(b.get(i + 1), Some(b'"') | Some(b'\'')))
            || (c == b'u' && b.get(i + 1) == Some(&b'8') && b.get(i + 2) == Some(&b'"'))
        {
            while b[i] != b'"' && b[i] != b'\'' {
                i += 1;
            }
            // Code-unit size of a prefixed literal (u8 strings are plain byte strings).
            let unit: u8 = match c {
                b'L' | b'U' => 4,
                b'u' if b[start + 1] != b'8' => 2,
                _ => 1,
            };
            let q = b[i];
            i += 1;
            let mut bytes = Vec::new();
            let mut chars: Vec<u32> = Vec::new();
            // A quote that ends no literal on its line (`don't` in a skipped group) is a
            // preprocessing token of its own, the rest of the line, as GCC reads it.
            let unterminated = {
                let mut k = i;
                loop {
                    if k >= b.len() || b[k] == b'\n' {
                        break true;
                    }
                    if b[k] == q {
                        break false;
                    }
                    k += if b[k] == b'\\' { 2 } else { 1 };
                }
            };
            if unterminated {
                let end = b[i..].iter().position(|&c| c == b'\n').map_or(b.len(), |e| i + e);
                let text = src[start..end].trim_end();
                i = end;
                out.push(Token {
                    tok: Tok::Other(text.into()),
                    loc,
                    bol,
                    space,
                    hide: None,
                    literal: None,
                    dep: 0,
                });
                bol = false;
                space = false;
                continue;
            }
            loop {
                if i >= b.len() || b[i] == b'\n' {
                    return err(loc, "unterminated literal");
                }
                if b[i] == q {
                    i += 1;
                    break;
                }
                // (value, whether it is a code point rather than a code unit: a universal
                // character name or a non-ASCII source character)
                let (v, point) = if b[i] == b'\\' {
                    i += 1;
                    if i >= b.len() {
                        return err(loc, "unterminated literal");
                    }
                    if let Some(n) = match b[i] {
                        b'u' => Some(4),
                        b'U' => Some(8),
                        _ => None,
                    } {
                        // A universal character name: exactly 4 or 8 hex digits (C11 6.4.3).
                        let digits = b.get(i + 1..i + 1 + n).filter(|d| d.iter().all(u8::is_ascii_hexdigit));
                        let Some(d) = digits else {
                            return err(loc, "incomplete universal character name");
                        };
                        i += 1 + n;
                        (
                            u32::from_str_radix(std::str::from_utf8(d).unwrap_or("0"), 16).unwrap_or(0),
                            true,
                        )
                    } else if b[i].is_ascii() {
                        (read_escape(b, &mut i), false)
                    } else {
                        // read_escape consumes one byte for an unknown escape.
                        // That would leave i inside this UTF-8 character (#179).
                        let ch = src[i..].chars().next().unwrap();
                        return err(loc, format!("unsupported escape sequence `\\{}`", ch.escape_debug()));
                    }
                } else if b[i] >= 0x80 {
                    // A wide literal holds code points, not the bytes of their UTF-8 form.
                    let ch = src[i..].chars().next().unwrap_or('?');
                    i += ch.len_utf8();
                    (ch as u32, true)
                } else {
                    i += 1;
                    (b[i - 1] as u32, false)
                };
                if !point {
                    chars.push(v);
                    bytes.push(v as u8);
                } else if unit == 1 {
                    // In a narrow literal a code point is its UTF-8 bytes (GCC's execution
                    // character set).
                    let mut buf = [0u8; 4];
                    let utf8 = char::from_u32(v).map_or(&b"?"[..], |c| c.encode_utf8(&mut buf).as_bytes());
                    for &x in utf8 {
                        chars.push(x as u32);
                        bytes.push(x);
                    }
                } else if unit == 2 && v > 0xffff {
                    // UTF-16: a surrogate pair.
                    let w = v - 0x10000;
                    for u in [0xd800 | (w >> 10), 0xdc00 | (w & 0x3ff)] {
                        chars.push(u);
                        bytes.push(u as u8);
                    }
                } else {
                    chars.push(v);
                    bytes.push(v as u8);
                }
            }
            // (`u8`: the only prefix with one-byte units.)
            let u8_prefix = unit == 1 && c == b'u';
            if q == b'"' && u8_prefix {
                Tok::U8Str(bytes.into())
            } else if q == b'"' && unit == 1 {
                Tok::Str(bytes.into())
            } else if q == b'"' {
                let enc: Vec<u8> = chars
                    .iter()
                    .flat_map(|v| v.to_le_bytes().into_iter().take(unit as usize))
                    .collect();
                // (An array of `char32_t` is not one of `wchar_t`: `unsigned long` to GCC,
                // where `L"..."` is an array of `unsigned int`.)
                if b[start] == b'U' {
                    Tok::UStr(enc.into())
                } else {
                    Tok::WStr(enc.into(), unit)
                }
            } else if unit > 1 {
                match chars[..] {
                    [c] => Tok::WChar(c, b[start]),
                    // No character, or several code units (`L'ab'`; `u'\U0001F600'` is two):
                    // clang refuses the constant and GCC takes its last unit with a warning.
                    // No C token here.
                    _ => Tok::Other(src[start..i].into()),
                }
            } else if let [c] = chars[..] {
                Tok::PlainChar(c as u8)
            } else {
                // A multi-character constant packs its characters big-end first, as GCC and
                // Clang do, whatever the signedness of plain char.
                Tok::Char(chars.iter().fold(0u32, |v, c| v << 8 | (c & 0xff)))
            }
        } else if c.is_ascii_alphabetic() || c == b'_' || c == b'$' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$') {
                i += 1;
            }
            Tok::Ident(spelling(&src[start..i]))
        } else if let Some((d, p)) = DIGRAPHS
            .iter()
            .find(|(d, _)| d.as_bytes()[0] == c && b[i..].starts_with(d.as_bytes()))
        {
            i += d.len();
            Tok::Punct(p)
        } else if let Some(p) = PUNCTS
            .iter()
            .find(|p| p.as_bytes()[0] == c && b[i..].starts_with(p.as_bytes()))
        {
            i += p.len();
            Tok::Punct(p)
        } else {
            // Any other character is a preprocessing token by itself (C11 6.4p1).
            let ch = src[i..].chars().next().unwrap_or('?');
            i += ch.len_utf8().max(1);
            Tok::Other(ch.to_string().into())
        };
        // Splicing has already happened. Keep the source of every
        // character and wide literal, plus byte strings where re-quoting
        // decoded bytes could change the spelling, such as "\x41" vs "A".
        let literal = match &tok {
            Tok::PlainChar(_) | Tok::Char(_) | Tok::WChar(..) | Tok::WStr(..) | Tok::UStr(_) => true,
            Tok::Str(_) | Tok::U8Str(_) => b[start..i].iter().any(|c| !matches!(c, 0x20..=0x7e) || *c == b'\\'),
            _ => false,
        };
        out.push(Token {
            tok,
            loc,
            bol,
            space,
            hide: None,
            literal: literal.then(|| Rc::new(src[start..i].to_owned())),
            dep: 0,
        });
        bol = false;
        space = false;
    }
    Ok(out)
}

#[derive(Clone)]
struct Macro {
    func: bool,
    params: Vec<Rc<str>>,
    variadic: bool,
    /// GNU named variable arguments (`args...`).
    va_name: Option<Rc<str>>,
    body: Vec<Token>,
}

/// The arguments of one invocation of a function-like macro.
struct Call {
    /// As written (C11 6.10.3p11): what `#` and `##` take.
    args: Vec<Vec<Token>>,
    /// Completely macro-replaced (6.10.3.1), once, when a parameter first needs it; with
    /// what lies after its last token (see [`Lead`]).
    expanded: Vec<Option<(Vec<Token>, Lead)>>,
    /// The variable arguments were left out altogether (`F(a)` for `F(x, ...)`), which is
    /// not the same to GNU's `, ## __VA_ARGS__` as giving them empty (`F(a,)`).
    omitted: bool,
}

/// A piece of a replacement list after its parameters are replaced, before its `##` are
/// applied (C11 6.10.3.3).
enum Piece {
    Tok(Token),
    /// A `##` of the replacement list itself (one that comes from an argument is a token).
    Paste,
    /// A placemarker: an operand of `##` that has no token.
    Empty,
}

/// Keep at most this much header text per active reader, only for files large
/// enough for repeated tokenization to matter.
const GUARD_BYTES: usize = 2 << 20;
const MIN_HEADER_BYTES: usize = 4096;

/// For an entire file guarded by `#ifndef NAME`, the opening and closing directives.
/// Use the lexer's tokens to recognize logical lines, comments and digraphs exactly as
/// `scan_tokens` does. A nested conditional must stay inside the guard, with no arm
/// of the guard itself that might be taken when NAME is defined.
fn header_guard(tokens: &[Token]) -> Option<[Token; 5]> {
    let [open, test, name, body @ .., close, end] = tokens else {
        return None;
    };
    if !open.bol
        || !open.is_punct("#")
        || test.bol
        || test.ident()?.as_ref() != "ifndef"
        || name.bol
        || name.ident().is_none()
        || body.first().is_some_and(|t| !t.bol)
        || !close.bol
        || !close.is_punct("#")
        || end.bol
        || end.ident()?.as_ref() != "endif"
    {
        return None;
    }
    let mut nested = 0usize;
    for w in body.windows(2) {
        if w[0].bol && w[0].is_punct("#") && !w[1].bol {
            match w[1].ident().map(|n| &**n) {
                Some("if" | "ifdef" | "ifndef") => nested += 1,
                Some("endif") => nested = nested.checked_sub(1)?,
                Some("else" | "elif") if nested == 0 => return None,
                _ => {}
            }
        }
    }
    (nested == 0).then(|| [open.clone(), test.clone(), name.clone(), close.clone(), end.clone()])
}

pub struct Preprocessor {
    pub files: Vec<PathBuf>,
    macros: HashMap<Rc<str>, Rc<Macro>>,
    include_dirs: Vec<PathBuf>,
    once: Vec<PathBuf>,
    /// Exact file text and the tokens enclosing a single guarded group.
    guards: HashMap<PathBuf, (Vec<u8>, [Token; 5])>,
    guard_bytes: usize,
    /// `#pragma STDC FP_CONTRACT OFF` was met (see `FpContract`).
    pub fp_contract_off: bool,
    /// A pragma that may give functions options of their own was met, in any reading
    /// (`#pragma GCC optimize`, or `_Pragma` of it): the unit's own options are then not
    /// known to be each function's (see `c::GccFacts::aliasing`).
    pub(crate) function_options: bool,
    /// A `#pragma GCC optimize` was met, in any reading, whose operands do not tell whether
    /// it turns strict aliasing off for the functions after it
    /// (`target::gcc_optimize_strict_aliasing`): whether the unit's functions were built
    /// with the rule is then not known (see `c::GccFacts::optimize_unread`).
    pub(crate) aliasing_unread: bool,
    depth: u32,
    counter: u32,
    /// The main source file, for `__BASE_FILE__`.
    base_file: Option<String>,
    /// `__FILE_NAME__` is predefined (GCC 12 and later, clang 9 and later).
    file_name_macro: bool,
    /// Whether it is known (`c::GccFacts::file_name`): `defined(__FILE_NAME__)` is then
    /// 1 where the source and `-U` leave it, rather than not_sure.
    file_name_known: bool,
    /// GCC built this unit, and which (its major version): as the unit's own records say, or
    /// `--compiler` where it has none (`c::GccFacts::gcc`).  Not what the image names as a
    /// whole: a unit without records of its own may come from another compiler than the
    /// one `.comment` or the other units name (see `query_opaque`).
    unit_gcc: Option<u32>,
    /// The names whose meaning rests on which compiler built the unit, where that is only
    /// assumed (see `set_compiler_names`); empty otherwise.
    compiler_names: std::collections::HashSet<Rc<str>>,
    /// A file of the unit names one of `compiler_names`.
    compiler_consulted: bool,
    /// The directory relative file names are taken from (the compiler's working directory
    /// in a compilation database); file names keep the form the compiler saw, for
    /// `__FILE__` and the messages.  None: the current directory.
    work_dir: Option<PathBuf>,
    /// Directories searched for `#include "..."` only (`-iquote`), after the including
    /// file's own directory and before the others.
    quote_dirs: Vec<PathBuf>,
    /// How `__FILE__` and `__BASE_FILE__` name files: see [`FileNames`].
    names: FileNames,
    /// Files named by `#line` (their names are the directive's, not of a file read).
    line_named: Vec<u16>,
    /// The compiler whose answers `__has_builtin(x)` and the like give (see `c::has`).
    queries: super::target::Target,
    /// `queries` was set (`set_target_queries`): the unit is read for a build, whose
    /// floating constants' type its records decide (see `single_constants`).
    for_build: bool,
    /// Names a `#define` or `#undef` has decided (in the predefined text, by `-D` or `-U`,
    /// or in the source): of these it is known whether they are defined, whatever the
    /// compiler (see [`COMPILER_MACROS`]).
    settled: std::collections::HashSet<Rc<str>>,
    /// The names the predefined text defines or undefines (the compiler's and the target's,
    /// decided or undecided): whatever a header does, these are the compiler's.
    predefined_names: std::collections::HashSet<Rc<str>>,
    /// One of cverif's own stand-ins for a standard header (`BUILTIN_HEADERS`) was read,
    /// the real one not being found: what the real one defines beyond the standard is not
    /// known (see `compiler_dependent`).
    substituted: bool,
    /// The standard headers read as cverif's stand-ins, in the order first read.
    stand_ins: Vec<&'static str>,
    /// Per hint (what would decide the answer: an option to give cverif), the atoms whose
    /// value it would decide (see `hints`).
    hints: Vec<(String, Dep)>,
    /// Predefined macros whose definition is not known, with what would decide it (see
    /// [`Preprocessor::set_target_queries`]).
    undecided: HashMap<&'static str, &'static str>,
    /// The definitions of cverif's [`MODEL`] macros: a name still defined so is no macro of
    /// the compiler's.
    model: HashMap<Rc<str>, Rc<Macro>>,
    /// The not_sure answers of the unit met so far (see [`Atoms`]), and the reading: the
    /// atoms whose value is the other one than in the first reading.
    atoms: Atoms,
    flips: Dep,
    /// What decides whether the text being read is there at all: the not_sure answers that
    /// the `#if`s around it depend on, in the files that include this one (the conditions
    /// of the current file are in its `Cond`s).
    base_ctx: Dep,
    /// What every token and definition from here on depends on: an `#include` or `#line`
    /// in a group another reading would have read, whose effect is not known.
    ambient: Dep,
    /// What decides whether the `push_options`, `pop_options` and `reset_options` pragmas
    /// met so far are read, before any `#pragma GCC optimize` that names the stack
    /// protector (`options_set`): with none, they change nothing; from the first one on,
    /// every declaration depends on them (see `options_pragma_seen`).
    options_pending: Dep,
    options_set: bool,
    /// Per macro name, the not_sure answers its definition depends on: a `#define` or
    /// `#undef` of it in a group whose presence depends on them (read, or skipped here but
    /// read by another reading).
    mdep: HashMap<Rc<str>, Dep>,
    /// Per macro name with a `mdep`, every definition it may have in some reading (None: it
    /// may be undefined), for `#if`s that use it (see `opaque`).
    mdefs: HashMap<Rc<str>, Vec<Option<Rc<Macro>>>>,
    /// Per identifier, the not_sure answers of the groups at file scope that another reading
    /// would have read and this one skipped, and that name it (a declaration of it may be
    /// there).
    name_dep: HashMap<Rc<str>, Dep>,
    /// Given to the next token emitted: a group skipped here but read by another reading
    /// lies just before it.
    pending: Dep,
    /// `__COUNTER__`'s value depends on these (a group another reading reads used it).
    counter_dep: Dep,
    /// `#pragma STDC FP_CONTRACT OFF` met in, or skipped in, groups depending on these.
    pub(crate) fp_dep: Dep,
    /// Nesting of the parentheses, brackets and braces of the tokens emitted so far, and
    /// how the text of the group skipped since changes it.
    out_depth: i64,
    skip_delta: i64,
    /// While text is skipped (see `skipped`): a name that may be a declarator, waiting for
    /// what follows it (and whether `struct`, `union` or `enum` came before); the depths of
    /// the operands of macros and of enumerations it opened; what came last; what it
    /// depends on.
    skip_ident: Option<(Rc<str>, bool)>,
    skip_args: Vec<i64>,
    skip_enum: Vec<i64>,
    skip_prev_tag: bool,
    skip_prev_enum: bool,
    skip_prev_macro: bool,
    skip_dep: Dep,
    /// Files whose `#pragma once` was met in a group depending on these not_sure answers.
    once_dep: HashMap<PathBuf, Dep>,
    /// `#error` was met in a group that depends on these not_sure answers: no compiler
    /// read the unit so (the binary exists), and the reading is not one to verify.
    infeasible: Option<Dep>,
    /// The atoms that stand for a query's value that several answers decide together (see
    /// `eval_if`): per atom, the query whose answer it is in this reading, and the atoms that
    /// decide that it is (its macros' definitions).
    derived: HashMap<usize, (String, Dep)>,
    /// Names a `#pragma weak` makes weak (read here, or skipped here and read by another
    /// reading), [`WEAK_ANY`] among them where one may make any symbol weak: see
    /// `weak_pragma`.
    weak_names: std::collections::HashSet<String>,
    /// While evaluating an `#if`: the opaque values the expansion met (see `opaque`), and
    /// the file it is in.
    opaques: Option<Vec<Opaque>>,
    eval_cur: Option<PathBuf>,
    /// The macros being replaced, innermost last (C11 6.10.3.4p2): each with the number of
    /// tokens of the scan's input that lie after what its replacement gave.  Its replacement
    /// is over when the input is no longer than that, and it is taken off when the next token
    /// is asked for after that, not before (see `next`).
    replacing: Vec<(Rc<str>, usize)>,
    /// The first of `replacing` that the scan in progress put there: those before it belong
    /// to the scans around it (an argument is replaced while the macros around its
    /// invocation are being replaced).
    scan_base: usize,
    /// What lies after the last token the scan in progress has left to read (see [`Lead`]).
    trail: Lead,
    /// The scan in progress replaces an argument: its tokens are scanned again, and keep
    /// their marks (see [`Mark`]).
    arg_scan: bool,
}

/// What `Preprocessor::name_values` says a name may stand for: (its values, the one here,
/// what decides which, the feature query whose answer the one here is, if it is one's).
type Values = (Vec<Option<i64>>, Option<i64>, Dep, Option<String>);

/// A value of an `#if` expression that differs between the readings: a feature query, or
/// a macro whose definition depends on not_sure answers but that stands for a value in every
/// reading (`#define __has_builtin(x) 0`, newlib's `#define __has_extension __has_feature`).
#[derive(Clone, Debug)]
struct Opaque {
    /// What it is, for the key of an `#if` that depends on it.
    text: String,
    /// The values it may have in some reading: a number, or some nonzero value (None).
    candidates: Vec<Option<i64>>,
    /// Its value in this reading.
    actual: Option<i64>,
    /// The not_sure answers its value depends on.
    dep: Dep,
    /// Those the tokens that spell it depend on (another reading may spell another one).
    tokdep: Dep,
    /// Its value here is the answer of this feature query (an atom of its own, which the
    /// compiler answers alike in every unit it builds with the same options), not one this
    /// reading's macros decide.
    native: Option<String>,
}

/// Macros whose definition depends on which compiler built the unit (`__GNUC__`,
/// `__clang__`, `__ARMCC_VERSION`, `__IAR_SYSTEMS_ICC__`...), or on options that only the
/// compiler's records tell (`__OPTIMIZE__`, `__STRICT_ANSI__`).
///
/// Code chooses between implementations with them (`#ifdef __GNUC__` a built-in, `#else` a
/// portable fallback).  Where the image identifies the compiler, the predefined macros are
/// that compiler's and each of these is known to be defined or not.  Where it does not (a
/// raw image, an ELF file without debug information or `.comment`), reading the source as
/// if none were defined would verify the binary against a branch the compiler may not have
/// taken (an ARM binary is almost always GCC's or clang's, which define `__GNUC__`), and a
/// binary of that other branch could be proved although it is not what was compiled.  So of
/// an unidentified compiler, whether any of these is defined is unknown: an `#ifdef`, a
/// `defined()` or a use in an `#if` whose value depends on it refuses the unit (`X || 1`
/// does not), unless the source, `-D` or `-U` decided the name first or `--compiler` names
/// the compiler.
pub(crate) const COMPILER_MACROS: &[&str] = &[
    "__GNUC__",
    "__GNUC_MINOR__",
    "__GNUC_PATCHLEVEL__",
    "__GNUC_STDC_INLINE__",
    "__GNUC_GNU_INLINE__",
    "__GNUG__",
    "__VERSION__",
    "__clang__",
    "__clang_major__",
    "__clang_minor__",
    "__clang_patchlevel__",
    "__clang_version__",
    "__llvm__",
    "__ARMCC_VERSION",
    "__ARMCOMPILER_VERSION",
    "__CC_ARM",
    "__IAR_SYSTEMS_ICC__",
    "__ICCARM__",
    "__VER__",
    "__TASKING__",
    "__TI_ARM__",
    "__TMS470__",
    "__TI_COMPILER_VERSION__",
    "__ti__",
    "__CSMC__",
    "__GHS__",
    "__ghs__",
    "__COMPCERT__",
    "__TINYC__",
    "__SDCC",
    "__CROSSWORKS_ARM",
    "__MWERKS__",
    "__CC_NORCROFT",
    "__INTEL_COMPILER",
    "_MSC_VER",
    "__OPTIMIZE__",
    "__OPTIMIZE_SIZE__",
    "__NO_INLINE__",
    "__STRICT_ANSI__",
    "__FILE_NAME__",
];

/// What `__FILE__` says of a file cverif reads: the name the compiler was given, which a
/// build need not have spelt as cverif finds the file (a build run from `core/` with
/// `vendor/x.c`, the file read here from a copy of the tree elsewhere).
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct FileNames {
    /// cverif's own `-ffile-prefix-map` / `-fmacro-prefix-map` (OLD, NEW), in command-line
    /// order: for the names as cverif reads them (where one applies, that is the name), else
    /// for the names the compiler was given, after the build's own.
    pub own_maps: Vec<(String, String)>,
    /// The build's own prefix maps (from its command line or its records), in command-line
    /// order, for the names the compiler was given.
    pub build_maps: Vec<(String, String)>,
    /// The main file as cverif reads it and as the compiler was given it (its compile
    /// unit's `DW_AT_name`).
    pub main: Option<(PathBuf, String)>,
}

/// GCC's `-fmacro-prefix-map`: the last map whose OLD is a prefix of `name` replaces it
/// with NEW (a prefix of the string, as GCC compares).
pub fn remap(maps: &[(String, String)], name: &str) -> Option<String> {
    let (old, new) = maps.iter().rev().find(|(old, _)| name.starts_with(old.as_str()))?;
    Some(format!("{new}{}", &name[old.len()..]))
}

/// The components of `p` made absolute (from `base`) with `.` and `..` resolved.
fn absolute(p: &Path, base: &Path) -> Vec<String> {
    let p = if p.is_absolute() { p.to_path_buf() } else { base.join(p) };
    let mut v: Vec<String> = Vec::new();
    for c in p.to_string_lossy().split(['/', '\\']) {
        match c {
            "" | "." => {}
            ".." => {
                v.pop();
            }
            _ => v.push(c.to_string()),
        }
    }
    v
}

impl FileNames {
    /// The root of the tree the main file is in, as cverif reads it and as the compiler
    /// was given it: what is left of each name once their longest common tail (of whole
    /// components, the file's own name at least) is taken off.  (`/copy/core` and `` for
    /// `/copy/core/vendor/x.c` built as `vendor/x.c`.)
    fn root(&self, base: &Path) -> Option<(Vec<String>, String)> {
        let (read, given) = self.main.as_ref()?;
        let mine = absolute(read, base);
        let theirs: Vec<&str> = given
            .split(['/', '\\'])
            .filter(|c| !c.is_empty() && *c != ".")
            .collect();
        let k = (mine.iter().rev())
            .zip(theirs.iter().rev())
            .take_while(|(a, b)| *a == *b && **b != "..")
            .count();
        if k == 0 {
            return None;
        }
        let mut root = theirs[..theirs.len() - k].join("/");
        if given.starts_with('/') {
            root.insert(0, '/');
        }
        Some((mine[..mine.len() - k].to_vec(), root))
    }

    /// What `__FILE__` says of the file cverif reads as `read` (relative names taken from
    /// `base`); `named` when the name is a `#line` directive's.
    pub fn spell(&self, read: &str, named: bool, base: &Path) -> String {
        if let Some(n) = remap(&self.own_maps, read) {
            return n;
        }
        let given = match &self.main {
            _ if named => read.to_string(),
            Some((r, g)) if Path::new(read) == r => g.clone(),
            // (Read under the name it was given: so are the headers, as far as is known.)
            Some((r, g)) if Path::new(g) == r => read.to_string(),
            Some(_) => {
                // A header under the main file's tree: named from the root as the compiler
                // was given it, as a build with relative `-I` directories names it.
                let path = absolute(Path::new(read), base);
                match self.root(base) {
                    Some((root, given_root)) if path.len() > root.len() && path.starts_with(&root) => {
                        let rest = path[root.len()..].join("/");
                        match given_root.as_str() {
                            "" => rest,
                            "/" => format!("/{rest}"),
                            g => format!("{g}/{rest}"),
                        }
                    }
                    _ => read.to_string(),
                }
            }
            None => read.to_string(),
        };
        remap(&self.own_maps, &given)
            .or_else(|| remap(&self.build_maps, &given))
            .unwrap_or(given)
    }
}

struct Cond {
    /// Some branch of this #if chain has been taken.
    taken: bool,
    /// Currently emitting tokens.
    active: bool,
    /// The enclosing region is active.
    parent: bool,
    /// What decides whether the text of the current group is read: what decides whether
    /// the chain is (the groups around it), and the not_sure answers its conditions so far
    /// depended on.
    dep: Dep,
    /// The not_sure answers this chain's conditions so far depended on.
    own: Dep,
    /// Where the chain lies in text skipped here: the not_sure answers under which another
    /// reading reads that text (see `Preprocessor::skip_rel`).
    outer_skip: Dep,
}

/// Whether the words of a pragma may give the functions after it options of their own:
/// `#pragma GCC optimize (...)`.
///
/// `push_options`, `pop_options` and `reset_options` give none.  They set nothing: the
/// first saves the options in force, the second goes back to the ones last saved, the
/// third to the unit's.  What they go back to is the unit's own options, or options that
/// an `optimize` pragma before them set, and it is that pragma that counts here, for the
/// whole unit and in any reading.  (`<arm_acle.h>` has a `push_options` and a
/// `pop_options` around some of its definitions, with nothing but `target` pragmas
/// between them: a unit that includes it has no function with options of its own, issue
/// #262.  Measured with GCC 16.2.1, as for `target::gcc_optimize_keeps_unit_options`:
/// after `push_options` and `pop_options`, after `reset_options`, after a `pop_options`
/// with nothing saved, and after any of them with a function, a `target` pragma or an
/// `optimize` pragma of another level between, a function keeps a value across a store
/// of another type, contracts `a * b + c` and joins two divisions by one divisor exactly
/// where it does without the pragmas, under each of `-Os`, `-O1`, `-O1
/// -fstrict-aliasing`, `-O2`, `-O2 -fno-strict-aliasing`, `-O3`, `-Og`, the three
/// `-ffp-contract` settings, `-std=c11`, `-std=gnu11` and `-ffast-math`.)
///
/// `operands`: what follows `optimize`, as text.  A pragma whose operands leave what
/// cverif takes from the unit's options as it is (`target::gcc_optimize_keeps_unit_options`:
/// the stack protector's, as `#pragma GCC optimize("no-stack-protector")`) gives none.
fn function_options(words: &[&str], operands: Option<&str>) -> bool {
    match words {
        ["GCC", "optimize", ..] => !operands.is_some_and(super::target::gcc_optimize_keeps_unit_options),
        _ => false,
    }
}

/// Whether the words of a pragma are those of a `#pragma GCC optimize` whose operands do
/// not tell what it does to strict aliasing (`Preprocessor::aliasing_unread`).
fn aliasing_unread(words: &[&str], operands: Option<&str>) -> bool {
    match words {
        ["GCC", "optimize", ..] => operands.is_none_or(|o| super::target::gcc_optimize_strict_aliasing(o).is_none()),
        _ => false,
    }
}

/// The operands of `#pragma GCC optimize`, as text, from the tokens of the directive after
/// `pragma`; None where it does not begin with those two words.
fn optimize_operands(rest: &[Token]) -> Option<String> {
    let word = |k: usize, w: &str| rest.get(k).and_then(|t| t.ident()).is_some_and(|i| &**i == w);
    (word(0, "GCC") && word(1, "optimize")).then(|| rest[2..].iter().map(Token::text).collect::<Vec<_>>().join(" "))
}

/// The start of the token that stands for a pragma that may change the stack protector of
/// the functions declared after it, in what the parser reads (see
/// `Preprocessor::options_pragma`): no identifier of the source has a `#` or a space.
pub(crate) const PRAGMA_OPTIMIZE: &str = "#pragma optimize ";

/// What a pragma (the tokens of the directive after `pragma`, or of the string of a
/// `_Pragma`) does to the stack protector GCC builds the functions declared after it with:
/// `push` (`#pragma GCC push_options`), `pop`, `reset`, or what `#pragma GCC optimize` asks
/// for: `off` (`"no-stack-protector"`), `on` (`"stack-protector"`, `-all`, `-strong`,
/// `-explicit`), `unknown`.  None for any other pragma, and for an `optimize` that leaves
/// the protector as it is.
///
/// GCC changes what the operands name and nothing else (measured, GCC 13, 14, 15 and
/// 16.2.1: after `optimize("no-stack-protector")` a level, as a string or a number, or
/// another option leaves the functions without a protector, and alone leaves them the
/// unit's).  Read so: string literals and numbers separated by commas, in parentheses or
/// not; a string is a list of options separated by commas.  An option that names the stack
/// protector asks for what it says, the last one named being the one in force; an option
/// with `stack` in it that is none of those, and a form not read here (GCC drops some with
/// a warning, takes others) leave it unknown.
fn protector_pragma(rest: &[Token]) -> Option<&'static str> {
    let word = |k: usize| rest.get(k).and_then(|t| t.ident()).map(|i| &**i);
    if word(0) != Some("GCC") {
        return None;
    }
    match word(1)? {
        "push_options" => return Some("push"),
        "pop_options" => return Some("pop"),
        "reset_options" => return Some("reset"),
        "optimize" => {}
        _ => return None,
    }
    let operands = match &rest[2..] {
        [open, inner @ .., close] if open.is_punct("(") => {
            if !close.is_punct(")") {
                return Some("unknown");
            }
            inner
        }
        other => other,
    };
    if operands.is_empty() || operands.len() % 2 == 0 {
        return Some("unknown");
    }
    let mut asked: Option<&'static str> = None;
    for (i, t) in operands.iter().enumerate() {
        if i % 2 == 1 {
            if !t.is_punct(",") {
                return Some("unknown");
            }
            continue;
        }
        match &t.tok {
            Tok::Num(n) if n.bytes().all(|c| c.is_ascii_digit()) => {}
            Tok::Str(s) => {
                let text = String::from_utf8_lossy(s);
                if text.contains('\\') {
                    return Some("unknown");
                }
                for option in text.split(',') {
                    match super::target::gcc_optimize_stack_protector(option) {
                        Some(Some(false)) => asked = Some("off"),
                        Some(Some(true)) => asked = Some("on"),
                        _ if option.contains("stack") => return Some("unknown"),
                        _ => {}
                    }
                }
            }
            _ => return Some("unknown"),
        }
    }
    asked
}

/// What a pragma does to the options GCC builds the functions declared after it with, of
/// those cverif reads from it: what it does to the stack protector (`protector_pragma`),
/// followed by ` untyped` where a `#pragma GCC optimize` turns strict aliasing off by name
/// (`"no-strict-aliasing"`) and by ` typed` where it turns it on
/// (`target::gcc_optimize_strict_aliasing`), `keep` standing for a protector left as it
/// is.  None for a pragma that does neither.
fn options_pragma(rest: &[Token]) -> Option<&'static str> {
    let protector = protector_pragma(rest);
    let aliasing = optimize_operands(rest)
        .and_then(|o| super::target::gcc_optimize_strict_aliasing(&o))
        .flatten();
    Some(match (protector, aliasing) {
        (p, None) => return p,
        (None, Some(false)) => "keep untyped",
        (None, Some(true)) => "keep typed",
        (Some("off"), Some(false)) => "off untyped",
        (Some("off"), Some(true)) => "off typed",
        (Some("on"), Some(false)) => "on untyped",
        (Some("on"), Some(true)) => "on typed",
        (Some(_), Some(false)) => "unknown untyped",
        (Some(_), Some(true)) => "unknown typed",
    })
}

/// The pragma that sets the largest alignment of the members of the structures defined after
/// it: `#pragma pack(1)`.
const PACK: &str = "pack";

/// What starts the token a `#pragma pack` is given to the parser as (see
/// `Preprocessor::pragma_pack`): no identifier of the source has a `#` or a space.
pub(crate) const PRAGMA_PACK: &str = "#pragma pack ";

/// What starts the token a `#pragma weak` is given to the parser as (see
/// `Preprocessor::weak_pragma`), followed by the names it makes weak, a space between them.
pub(crate) const PRAGMA_WEAK: &str = "#pragma weak ";

/// What a `#pragma weak` names where the symbol it makes weak is not known: any symbol of
/// the program may be the one (see `Preprocessor::weak_pragma`).  No identifier.
pub(crate) const WEAK_ANY: &str = "*";

/// The operands of `__has_feature` / `__has_extension` that ask whether a sanitizer is on
/// (clang's names; GCC 14 and later answer the same names).
const SANITIZER_FEATURES: &[&str] = &[
    "address_sanitizer",
    "hwaddress_sanitizer",
    "memory_sanitizer",
    "thread_sanitizer",
    "dataflow_sanitizer",
    "undefined_behavior_sanitizer",
    "safe_stack",
    "kcfi",
    "memtag_stack",
    "memtag_heap",
    "memtag_globals",
    "realtime_sanitizer",
    "type_sanitizer",
    "numerical_stability_sanitizer",
];

/// Those of them that name a sanitizer GCC does not have: no option of GCC turns one on,
/// and GCC answers 0 for each, whatever its options.  Measured with GCC 14.3, 15.3 and 16.2
/// (for ARM, 16.2), under every `-fsanitize=` they accept; GCC 13 and earlier have no
/// `__has_feature` at all, so a unit one of them built asks none.  What a later GCC answers
/// is not known.
const NOT_GCC_SANITIZERS: &[&str] = &[
    "memory_sanitizer",
    "dataflow_sanitizer",
    "safe_stack",
    "kcfi",
    "memtag_stack",
    "memtag_heap",
    "memtag_globals",
    "realtime_sanitizer",
    "type_sanitizer",
    "numerical_stability_sanitizer",
];

/// The last GCC whose answers to [`NOT_GCC_SANITIZERS`] are known.
pub(crate) const GCC_SANITIZERS_KNOWN: u32 = 16;

const BUILTIN_HEADERS: &[(&str, &str)] = &[
    (
        "stdint.h",
        "// (The types and limits are the predefined macros': what the image records, see\n\
         // `target::Target::predefines`.)\n\
         #ifndef __INT8_TYPE__\n#define __INT8_TYPE__ signed char\n#endif\ntypedef __INT8_TYPE__ int8_t;\n\
         #ifndef __UINT8_TYPE__\n#define __UINT8_TYPE__ unsigned char\n#endif\ntypedef __UINT8_TYPE__ uint8_t;\n\
         #ifndef __INT16_TYPE__\n#define __INT16_TYPE__ short int\n#endif\ntypedef __INT16_TYPE__ int16_t;\n\
         #ifndef __UINT16_TYPE__\n#define __UINT16_TYPE__ short unsigned int\n#endif\ntypedef __UINT16_TYPE__ uint16_t;\n\
         #ifndef __INT32_TYPE__\n#define __INT32_TYPE__ int\n#endif\ntypedef __INT32_TYPE__ int32_t;\n\
         #ifndef __UINT32_TYPE__\n#define __UINT32_TYPE__ unsigned int\n#endif\ntypedef __UINT32_TYPE__ uint32_t;\n\
         #ifndef __INT64_TYPE__\n#define __INT64_TYPE__ long long int\n#endif\ntypedef __INT64_TYPE__ int64_t;\n\
         #ifndef __UINT64_TYPE__\n#define __UINT64_TYPE__ long long unsigned int\n#endif\ntypedef __UINT64_TYPE__ uint64_t;\n\
         #ifndef __INT_LEAST8_TYPE__\n#define __INT_LEAST8_TYPE__ signed char\n#endif\ntypedef __INT_LEAST8_TYPE__ int_least8_t;\n\
         #ifndef __UINT_LEAST8_TYPE__\n#define __UINT_LEAST8_TYPE__ unsigned char\n#endif\ntypedef __UINT_LEAST8_TYPE__ uint_least8_t;\n\
         #ifndef __INT_LEAST16_TYPE__\n#define __INT_LEAST16_TYPE__ short int\n#endif\ntypedef __INT_LEAST16_TYPE__ int_least16_t;\n\
         #ifndef __UINT_LEAST16_TYPE__\n#define __UINT_LEAST16_TYPE__ short unsigned int\n#endif\ntypedef __UINT_LEAST16_TYPE__ uint_least16_t;\n\
         #ifndef __INT_LEAST32_TYPE__\n#define __INT_LEAST32_TYPE__ int\n#endif\ntypedef __INT_LEAST32_TYPE__ int_least32_t;\n\
         #ifndef __UINT_LEAST32_TYPE__\n#define __UINT_LEAST32_TYPE__ unsigned int\n#endif\ntypedef __UINT_LEAST32_TYPE__ uint_least32_t;\n\
         #ifndef __INT_LEAST64_TYPE__\n#define __INT_LEAST64_TYPE__ long long int\n#endif\ntypedef __INT_LEAST64_TYPE__ int_least64_t;\n\
         #ifndef __UINT_LEAST64_TYPE__\n#define __UINT_LEAST64_TYPE__ long long unsigned int\n#endif\ntypedef __UINT_LEAST64_TYPE__ uint_least64_t;\n\
         #ifndef __INT_FAST8_TYPE__\n#define __INT_FAST8_TYPE__ int\n#endif\ntypedef __INT_FAST8_TYPE__ int_fast8_t;\n\
         #ifndef __UINT_FAST8_TYPE__\n#define __UINT_FAST8_TYPE__ unsigned int\n#endif\ntypedef __UINT_FAST8_TYPE__ uint_fast8_t;\n\
         #ifndef __INT_FAST16_TYPE__\n#define __INT_FAST16_TYPE__ int\n#endif\ntypedef __INT_FAST16_TYPE__ int_fast16_t;\n\
         #ifndef __UINT_FAST16_TYPE__\n#define __UINT_FAST16_TYPE__ unsigned int\n#endif\ntypedef __UINT_FAST16_TYPE__ uint_fast16_t;\n\
         #ifndef __INT_FAST32_TYPE__\n#define __INT_FAST32_TYPE__ int\n#endif\ntypedef __INT_FAST32_TYPE__ int_fast32_t;\n\
         #ifndef __UINT_FAST32_TYPE__\n#define __UINT_FAST32_TYPE__ unsigned int\n#endif\ntypedef __UINT_FAST32_TYPE__ uint_fast32_t;\n\
         #ifndef __INT_FAST64_TYPE__\n#define __INT_FAST64_TYPE__ long long int\n#endif\ntypedef __INT_FAST64_TYPE__ int_fast64_t;\n\
         #ifndef __UINT_FAST64_TYPE__\n#define __UINT_FAST64_TYPE__ long long unsigned int\n#endif\ntypedef __UINT_FAST64_TYPE__ uint_fast64_t;\n\
         #ifndef __INTPTR_TYPE__\n#define __INTPTR_TYPE__ int\n#endif\ntypedef __INTPTR_TYPE__ intptr_t;\n\
         #ifndef __UINTPTR_TYPE__\n#define __UINTPTR_TYPE__ unsigned int\n#endif\ntypedef __UINTPTR_TYPE__ uintptr_t;\n\
         #ifndef __INTMAX_TYPE__\n#define __INTMAX_TYPE__ long long int\n#endif\ntypedef __INTMAX_TYPE__ intmax_t;\n\
         #ifndef __UINTMAX_TYPE__\n#define __UINTMAX_TYPE__ long long unsigned int\n#endif\ntypedef __UINTMAX_TYPE__ uintmax_t;\n\
         #define INT8_MIN (-__INT8_MAX__ - 1)\n#define INT8_MAX __INT8_MAX__\n\
         #define UINT8_MAX __UINT8_MAX__\n\
         #define INT16_MIN (-__INT16_MAX__ - 1)\n#define INT16_MAX __INT16_MAX__\n\
         #define UINT16_MAX __UINT16_MAX__\n\
         #define INT32_MIN (-__INT32_MAX__ - 1)\n#define INT32_MAX __INT32_MAX__\n\
         #define UINT32_MAX __UINT32_MAX__\n\
         #define INT64_MIN (-__INT64_MAX__ - 1)\n#define INT64_MAX __INT64_MAX__\n\
         #define UINT64_MAX __UINT64_MAX__\n\
         #define INT_LEAST8_MIN (-__INT_LEAST8_MAX__ - 1)\n#define INT_LEAST8_MAX __INT_LEAST8_MAX__\n\
         #define UINT_LEAST8_MAX __UINT_LEAST8_MAX__\n\
         #define INT_LEAST16_MIN (-__INT_LEAST16_MAX__ - 1)\n#define INT_LEAST16_MAX __INT_LEAST16_MAX__\n\
         #define UINT_LEAST16_MAX __UINT_LEAST16_MAX__\n\
         #define INT_LEAST32_MIN (-__INT_LEAST32_MAX__ - 1)\n#define INT_LEAST32_MAX __INT_LEAST32_MAX__\n\
         #define UINT_LEAST32_MAX __UINT_LEAST32_MAX__\n\
         #define INT_LEAST64_MIN (-__INT_LEAST64_MAX__ - 1)\n#define INT_LEAST64_MAX __INT_LEAST64_MAX__\n\
         #define UINT_LEAST64_MAX __UINT_LEAST64_MAX__\n\
         #define INT_FAST8_MIN (-__INT_FAST8_MAX__ - 1)\n#define INT_FAST8_MAX __INT_FAST8_MAX__\n\
         #define UINT_FAST8_MAX __UINT_FAST8_MAX__\n\
         #define INT_FAST16_MIN (-__INT_FAST16_MAX__ - 1)\n#define INT_FAST16_MAX __INT_FAST16_MAX__\n\
         #define UINT_FAST16_MAX __UINT_FAST16_MAX__\n\
         #define INT_FAST32_MIN (-__INT_FAST32_MAX__ - 1)\n#define INT_FAST32_MAX __INT_FAST32_MAX__\n\
         #define UINT_FAST32_MAX __UINT_FAST32_MAX__\n\
         #define INT_FAST64_MIN (-__INT_FAST64_MAX__ - 1)\n#define INT_FAST64_MAX __INT_FAST64_MAX__\n\
         #define UINT_FAST64_MAX __UINT_FAST64_MAX__\n\
         #define INTPTR_MIN (-__INTPTR_MAX__ - 1)\n#define INTPTR_MAX __INTPTR_MAX__\n\
         #define UINTPTR_MAX __UINTPTR_MAX__\n\
         #define INTMAX_MIN (-__INTMAX_MAX__ - 1)\n#define INTMAX_MAX __INTMAX_MAX__\n\
         #define UINTMAX_MAX __UINTMAX_MAX__\n\
         #define SIZE_MAX __SIZE_MAX__\n#define PTRDIFF_MIN (-__PTRDIFF_MAX__ - 1)\n#define PTRDIFF_MAX __PTRDIFF_MAX__\n\
         #define WCHAR_MIN __WCHAR_MIN__\n#define WCHAR_MAX __WCHAR_MAX__\n#define WINT_MIN __WINT_MIN__\n#define WINT_MAX __WINT_MAX__\n\
         #define SIG_ATOMIC_MIN __SIG_ATOMIC_MIN__\n#define SIG_ATOMIC_MAX __SIG_ATOMIC_MAX__\n\
         #define INT8_C(x) __INT8_C(x)\n#define UINT8_C(x) __UINT8_C(x)\n#define INT16_C(x) __INT16_C(x)\n\
         #define UINT16_C(x) __UINT16_C(x)\n#define INT32_C(x) __INT32_C(x)\n\
         #define UINT32_C(x) __UINT32_C(x)\n#define INT64_C(x) __INT64_C(x)\n\
         #define UINT64_C(x) __UINT64_C(x)\n#define INTMAX_C(x) __INTMAX_C(x)\n\
         #define UINTMAX_C(x) __UINTMAX_C(x)\n",
    ),
    (
        "stddef.h",
        "typedef __SIZE_TYPE__ size_t; typedef __PTRDIFF_TYPE__ ptrdiff_t; typedef __WCHAR_TYPE__ wchar_t;\n\
         typedef struct { long long __max_align_ll; long double __max_align_ld; } max_align_t;\n#define NULL ((void*)0)\n\
         #define offsetof(t, m) __builtin_offsetof(t, m)\n",
    ),
    ("stdbool.h", "#define bool _Bool\n#define true 1\n#define false 0\n"),
    (
        "limits.h",
        "#define CHAR_BIT 8\n#define SCHAR_MIN (-128)\n#define SCHAR_MAX 127\n#define UCHAR_MAX 255\n\
         #ifdef __CHAR_UNSIGNED__\n#define CHAR_MIN 0\n#define CHAR_MAX 255\n#else\n#define CHAR_MIN (-128)\n#define CHAR_MAX 127\n#endif\n\
         #define SHRT_MIN (-32768)\n#define SHRT_MAX 32767\n#define USHRT_MAX 65535\n#define INT_MIN (-2147483647-1)\n#define INT_MAX 2147483647\n\
         #define UINT_MAX 4294967295U\n#define LONG_MIN (-2147483647L-1)\n#define LONG_MAX 2147483647L\n#define ULONG_MAX 4294967295UL\n\
         #define LLONG_MIN (-9223372036854775807LL-1)\n#define LLONG_MAX 9223372036854775807LL\n#define ULLONG_MAX 18446744073709551615ULL\n",
    ),
    (
        "string.h",
        "#include <stddef.h>\nvoid *memcpy(void *, const void *, size_t); void *memmove(void *, const void *, size_t);\n\
         void *memset(void *, int, size_t); int memcmp(const void *, const void *, size_t); size_t strlen(const char *);\n\
         int strcmp(const char *, const char *); int strncmp(const char *, const char *, size_t); char *strcpy(char *, const char *);\n\
         char *strncpy(char *, const char *, size_t); char *strchr(const char *, int); char *strrchr(const char *, int);\n\
         char *strcat(char *, const char *); void *memchr(const void *, int, size_t);\n",
    ),
    (
        "strings.h",
        "typedef __SIZE_TYPE__ size_t;\n\
         void bzero(void *, size_t); void explicit_bzero(void *, size_t);\n\
         int bcmp(const void *, const void *, size_t); void bcopy(const void *, void *, size_t);\n\
         int ffs(int); int strcasecmp(const char *, const char *); int strncasecmp(const char *, const char *, size_t);\n",
    ),
    (
        "math.h",
        "float fabsf(float); double fabs(double); float sqrtf(float); double sqrt(double); float floorf(float); double floor(double);\n\
         float ceilf(float); double ceil(double); float fmodf(float, float); double fmod(double, double); float roundf(float);\n\
         double round(double); float powf(float, float); double pow(double, double); float expf(float); double exp(double);\n\
         float logf(float); double log(double); float sinf(float); double sin(double); float cosf(float); double cos(double);\n\
         float tanf(float); double tan(double); float atan2f(float, float); double atan2(double, double);\n\
         float fminf(float, float); double fmin(double, double); float fmaxf(float, float); double fmax(double, double);\n\
         float fmaf(float, float, float); double fma(double, double, double); float truncf(float); double trunc(double);\n\
         float rintf(float); double rint(double); float nearbyintf(float); double nearbyint(double);\n\
         float copysignf(float, float); double copysign(double, double);\n\
         #define M_PI 3.14159265358979323846\n\
         #define INFINITY (__builtin_inff())\n#define HUGE_VALF (__builtin_huge_valf())\n#define HUGE_VAL (__builtin_huge_val())\n\
         #define NAN (__builtin_nanf(\"\"))\n#define signbit(x) (__builtin_signbit(x))\n#define isinf(x) (__builtin_isinf_sign(x))\n\
         #define isnan(x) (__builtin_isnan(x))\n#define isfinite(x) (__builtin_isfinite(x))\n",
    ),
    (
        "float.h",
        "#define FLT_RADIX 2\n#define FLT_MANT_DIG 24\n#define DBL_MANT_DIG 53\n#define LDBL_MANT_DIG 53\n#define FLT_DIG 6\n#define DBL_DIG 15\n\
         #define FLT_EPSILON 1.1920928955078125e-7F\n#define DBL_EPSILON 2.220446049250313080847263336181640625e-16\n\
         #define FLT_MAX 3.40282346638528859811704183484516925e+38F\n#define DBL_MAX 1.79769313486231570814527423731704357e+308\n\
         #define FLT_MIN 1.17549435082228750796873653722224568e-38F\n#define DBL_MIN 2.22507385850720138309023271733240406e-308\n\
         #define FLT_MAX_EXP 128\n#define DBL_MAX_EXP 1024\n#define FLT_MIN_EXP (-125)\n#define DBL_MIN_EXP (-1021)\n\
         #define LDBL_EPSILON DBL_EPSILON\n#define LDBL_MAX DBL_MAX\n#define LDBL_MIN DBL_MIN\n",
    ),
    (
        "stdlib.h",
        "#include <stddef.h>\nvoid *malloc(size_t); void *calloc(size_t, size_t); void *realloc(void *, size_t); void free(void *);\n\
         void abort(void); void exit(int); int abs(int); long labs(long); int atoi(const char *);\n",
    ),
    (
        "stdio.h",
        "#include <stddef.h>\ntypedef struct __cverif_FILE FILE;\nint printf(const char *, ...); int puts(const char *); int putchar(int);\n\
         int sprintf(char *, const char *, ...); int snprintf(char *, size_t, const char *, ...);\n",
    ),
    (
        "assert.h",
        "#undef assert\n#ifdef NDEBUG\n#define assert(x) ((void)0)\n#else\n\
         void __assert_fail(const char *, const char *, int);\n#define assert(x) ((x) ? (void)0 : __assert_fail(#x, __FILE__, __LINE__))\n\
         #endif\n",
    ),
    ("inttypes.h", "#include <stdint.h>\n"),
    (
        "stdarg.h",
        "typedef __builtin_va_list va_list; typedef __builtin_va_list __gnuc_va_list;\n\
         #define va_start(ap, last) __builtin_va_start(ap, last)\n#define va_end(ap) __builtin_va_end(ap)\n\
         #define va_arg(ap, type) __builtin_va_arg(ap, type)\n#define va_copy(d, s) __builtin_va_copy(d, s)\n",
    ),
    (
        "stdatomic.h",
        "typedef enum { memory_order_relaxed = 0, memory_order_consume = 1, memory_order_acquire = 2,\n\
         memory_order_release = 3, memory_order_acq_rel = 4, memory_order_seq_cst = 5 } memory_order;\n\
         typedef _Atomic _Bool atomic_bool; typedef _Atomic char atomic_char; typedef _Atomic signed char atomic_schar;\n\
         typedef _Atomic unsigned char atomic_uchar; typedef _Atomic short atomic_short; typedef _Atomic unsigned short atomic_ushort;\n\
         typedef _Atomic int atomic_int; typedef _Atomic unsigned int atomic_uint; typedef _Atomic long atomic_long;\n\
         typedef _Atomic unsigned long atomic_ulong; typedef _Atomic long long atomic_llong; typedef _Atomic unsigned long long atomic_ullong;\n\
         typedef _Atomic int atomic_intptr_t; typedef _Atomic unsigned int atomic_uintptr_t; typedef _Atomic unsigned int atomic_size_t;\n\
         typedef _Atomic struct { unsigned char __val; } atomic_flag;\n\
         #define ATOMIC_FLAG_INIT { 0 }\n#define ATOMIC_VAR_INIT(v) (v)\n#define kill_dependency(y) (y)\n\
         #define atomic_init(p, v) __c11_atomic_init(p, v)\n\
         #define atomic_thread_fence(mo) __atomic_thread_fence(mo)\n#define atomic_signal_fence(mo) __atomic_signal_fence(mo)\n\
         #define atomic_is_lock_free(p) ((_Bool)(sizeof(*(p)) <= 4))\n\
         #define atomic_store_explicit(p, v, mo) __atomic_store_n(p, v, mo)\n#define atomic_store(p, v) __atomic_store_n(p, v, 5)\n\
         #define atomic_load_explicit(p, mo) __atomic_load_n(p, mo)\n#define atomic_load(p) __atomic_load_n(p, 5)\n\
         #define atomic_exchange_explicit(p, v, mo) __atomic_exchange_n(p, v, mo)\n#define atomic_exchange(p, v) __atomic_exchange_n(p, v, 5)\n\
         #define atomic_compare_exchange_strong_explicit(p, e, d, s, f) __atomic_compare_exchange_n(p, e, d, 0, s, f)\n\
         #define atomic_compare_exchange_strong(p, e, d) __atomic_compare_exchange_n(p, e, d, 0, 5, 5)\n\
         #define atomic_compare_exchange_weak_explicit(p, e, d, s, f) __atomic_compare_exchange_n(p, e, d, 1, s, f)\n\
         #define atomic_compare_exchange_weak(p, e, d) __atomic_compare_exchange_n(p, e, d, 1, 5, 5)\n\
         #define atomic_fetch_add_explicit(p, v, mo) __atomic_fetch_add(p, v, mo)\n#define atomic_fetch_add(p, v) __atomic_fetch_add(p, v, 5)\n\
         #define atomic_fetch_sub_explicit(p, v, mo) __atomic_fetch_sub(p, v, mo)\n#define atomic_fetch_sub(p, v) __atomic_fetch_sub(p, v, 5)\n\
         #define atomic_fetch_or_explicit(p, v, mo) __atomic_fetch_or(p, v, mo)\n#define atomic_fetch_or(p, v) __atomic_fetch_or(p, v, 5)\n\
         #define atomic_fetch_xor_explicit(p, v, mo) __atomic_fetch_xor(p, v, mo)\n#define atomic_fetch_xor(p, v) __atomic_fetch_xor(p, v, 5)\n\
         #define atomic_fetch_and_explicit(p, v, mo) __atomic_fetch_and(p, v, mo)\n#define atomic_fetch_and(p, v) __atomic_fetch_and(p, v, 5)\n\
         #define atomic_flag_test_and_set_explicit(p, mo) __atomic_test_and_set(p, mo)\n\
         #define atomic_flag_test_and_set(p) __atomic_test_and_set(p, 5)\n\
         #define atomic_flag_clear_explicit(p, mo) __atomic_clear(p, mo)\n#define atomic_flag_clear(p) __atomic_clear(p, 5)\n",
    ),
    ("stdalign.h", "#define alignas _Alignas\n#define alignof _Alignof\n"),
    ("stdnoreturn.h", "#define noreturn _Noreturn\n"),
    (
        "iso646.h",
        "#define and &&\n#define or ||\n#define not !\n#define xor ^\n#define bitand &\n#define bitor |\n#define compl ~\n#define not_eq !=\n#define and_eq &=\n#define or_eq |=\n#define xor_eq ^=\n",
    ),
];

const PREDEFINED: &str = "\
#define __STDC__ 1\n#define __STDC_VERSION__ 201710L\n#define __STDC_HOSTED__ 1\n#define __arm__ 1\n#define __thumb__ 1\n\
#define __thumb2__ 1\n#define __ARM_EABI__ 1\n#define __ARMEL__ 1\n#define __CHAR_UNSIGNED__ 1\n#define __ORDER_LITTLE_ENDIAN__ 1234\n\
#define __ORDER_BIG_ENDIAN__ 4321\n#define __BYTE_ORDER__ __ORDER_LITTLE_ENDIAN__\n#define __SIZEOF_INT__ 4\n#define __SIZEOF_LONG__ 4\n\
#define __SIZEOF_LONG_LONG__ 8\n#define __SIZEOF_SHORT__ 2\n#define __SIZEOF_POINTER__ 4\n#define __SIZEOF_SIZE_T__ 4\n#define __CHAR_BIT__ 8\n\
#define __INT_MAX__ 2147483647\n#define __LONG_MAX__ 2147483647L\n#define __LONG_LONG_MAX__ 9223372036854775807LL\n\
#define __SIZE_TYPE__ unsigned int\n#define __PTRDIFF_TYPE__ int\n#define __INTPTR_TYPE__ int\n#define __UINTPTR_TYPE__ unsigned int\n\
#define __WCHAR_TYPE__ unsigned int\n\
#define __INT32_TYPE__ int\n#define __UINT32_TYPE__ unsigned int\n#define __cverif__ 1\n";

/// cverif's own model of keywords and built-ins as macros (`__inline__`, `__const__`,
/// `__builtin_add_overflow(a, b, r)`...): the compilers have these as keywords or built-ins,
/// not as macros, so a query (`__has_builtin(__builtin_add_overflow)`,
/// `__has_attribute(__const__)`) asks of the name itself, not of what these macros expand to
/// (see `Preprocessor::model`).  Their static assertion is spelt `__cverif_static_assert`,
/// which the parser reads as `_Static_assert`: a name of cverif's own, which no source
/// redefines (newlib's `<sys/cdefs.h>` may define `_Static_assert` as a macro).
const MODEL: &str = "\
#define __inline inline\n#define __inline__ inline\n#define __signed__ signed\n#define __const const\n#define __const__ const\n\
#define __volatile__ volatile\n#define __restrict restrict\n#define __restrict__ restrict\n#define __extension__\n\
#define __alignof__ _Alignof\n#define __typeof__ typeof\n#define __asm__ asm\n#define __attribute __attribute__\n\
#define __builtin_add_overflow(a, b, r) __cverif_overflow(+, long long, a, b, r)\n\
#define __builtin_sub_overflow(a, b, r) __cverif_overflow(-, long long, a, b, r)\n\
#define __builtin_mul_overflow(a, b, r) __cverif_overflow(*, unsigned long long, a, b, r)\n\
#define __builtin_add_overflow_p(a, b, c) ({ typeof(c) __cv_p; __builtin_add_overflow(a, b, &__cv_p); })\n\
#define __builtin_sub_overflow_p(a, b, c) ({ typeof(c) __cv_p; __builtin_sub_overflow(a, b, &__cv_p); })\n\
#define __builtin_mul_overflow_p(a, b, c) ({ typeof(c) __cv_p; __builtin_mul_overflow(a, b, &__cv_p); })\n\
#define __builtin_popcountg(x) __builtin_popcountll(x)\n\
#define __builtin_ctzg(x) (sizeof(x) <= 4 ? __builtin_ctz(x) : __builtin_ctzll(x))\n\
#define __builtin_clzg(x) (sizeof(x) <= 4 ? __builtin_clz(x) - (32 - 8 * (int)sizeof(x)) : __builtin_clzll(x))\n\
#define __cverif_overflow(op, wide, a, b, r) ({ typeof(a) __cv_a; typeof(b) __cv_b; (void)((__cv_a = (a)) + (__cv_b = (b))); typeof(r) __cv_r = (r); \
__cverif_static_assert(sizeof(__cv_a) <= 4 && sizeof(__cv_b) <= 4 && sizeof(*__cv_r) <= 4, \"64-bit overflow built-ins are not modelled\"); \
wide __cv_t = (wide)(long long)__cv_a op (wide)(long long)__cv_b; *__cv_r = (typeof(*__cv_r))__cv_t; \
(_Bool)((wide)(long long)*__cv_r != __cv_t); })\n";

impl Preprocessor {
    /// `defines` holds `-D` and `-U` options in command-line order; a `None` value undefines.
    /// `target` is preprocessor text with the predefined macros of the compiler and target.
    pub fn new(include_dirs: Vec<PathBuf>, target: &str, defines: &[(String, Option<String>)]) -> Res<Preprocessor> {
        let mut pp = Preprocessor {
            files: Vec::new(),
            macros: HashMap::new(),
            include_dirs,
            once: Vec::new(),
            guards: HashMap::new(),
            guard_bytes: 0,
            fp_contract_off: false,
            function_options: false,
            aliasing_unread: false,
            depth: 0,
            counter: 0,
            base_file: None,
            file_name_macro: true,
            file_name_known: false,
            unit_gcc: None,
            compiler_names: Default::default(),
            compiler_consulted: false,
            work_dir: None,
            quote_dirs: Vec::new(),
            names: FileNames::default(),
            line_named: Vec::new(),
            queries: super::target::Target::default(),
            for_build: false,
            settled: Default::default(),
            predefined_names: Default::default(),
            substituted: false,
            stand_ins: Vec::new(),
            hints: Vec::new(),
            undecided: HashMap::new(),
            model: HashMap::new(),
            atoms: Atoms::default(),
            flips: 0,
            base_ctx: 0,
            ambient: 0,
            options_pending: 0,
            options_set: false,
            mdep: HashMap::new(),
            mdefs: HashMap::new(),
            name_dep: HashMap::new(),
            pending: 0,
            counter_dep: 0,
            fp_dep: 0,
            out_depth: 0,
            skip_delta: 0,
            skip_ident: None,
            skip_args: Vec::new(),
            skip_enum: Vec::new(),
            skip_prev_tag: false,
            skip_prev_enum: false,
            skip_prev_macro: false,
            skip_dep: 0,
            once_dep: HashMap::new(),
            infeasible: None,
            derived: HashMap::new(),
            weak_names: Default::default(),
            opaques: None,
            eval_cur: None,
            replacing: Vec::new(),
            scan_base: 0,
            trail: Lead::NONE,
            arg_scan: false,
        };
        pp.files.push(PathBuf::from("<predefined>"));
        let mut text = String::from(PREDEFINED);
        text.push_str(MODEL);
        text.push_str(target);
        let toks = tokenize(&text, 0)?;
        pp.run(toks.into(), true, None)?;
        for line in MODEL.lines() {
            if let Some(name) = line.strip_prefix("#define ").and_then(|l| l.split(['(', ' ']).next())
                && let Some((k, m)) = pp.macros.get_key_value(name)
            {
                pp.model.insert(k.clone(), m.clone());
            }
        }
        // (What the predefined text leaves undefined, it does not decide: a macro the target
        // does not know is left out of it, see `set_target_queries`.  -D and -U do decide.)
        pp.predefined_names = std::mem::take(&mut pp.settled);
        pp.predefined_names.extend(pp.macros.keys().cloned());
        let mut text = String::new();
        for (k, v) in defines {
            match v {
                Some(v) => text.push_str(&format!("#define {k} {v}\n")),
                None => text.push_str(&format!("#undef {k}\n")),
            }
        }
        let toks = tokenize(&text, 0)?;
        pp.run(toks.into(), true, None)?;
        Ok(pp)
    }

    /// Whether `__FILE_NAME__` is predefined, as by the compilers that have it (GCC 12 and
    /// later, clang 9 and later; the default): code that tests `#ifdef __FILE_NAME__` takes
    /// the branch the compiler took.
    pub fn set_file_name_macro(&mut self, on: bool) {
        self.file_name_macro = on;
    }

    /// Whether the compiler is known to predefine `__FILE_NAME__` (with
    /// `set_file_name_macro(true)`): GCC 12 and later, where the unit's records (or cverif's
    /// command line) say GCC built it (see `c::GccFacts::file_name`).
    pub(crate) fn set_file_name_known(&mut self, known: bool) {
        self.file_name_known = known;
    }

    /// GCC of major version `major` is known to have built this unit (see `unit_gcc`).
    pub(crate) fn set_unit_gcc(&mut self, major: Option<u32>) {
        self.unit_gcc = major;
    }

    /// The unit is read as built by a compiler that nothing of its own names (the one the
    /// image names elsewhere, `c::target::CompilerBy::Image`): `names` are the macros that
    /// compiler predefines otherwise than another would.  A unit whose files name one of
    /// them, or a macro defined so far (predefined, `-D`) whose body names one, rests on the
    /// assumption ([`Preprocessor::compiler_consulted`]); one that names none is read alike
    /// whichever compiler built it.  A name `-D` or `-U` decided is not the compiler's.
    ///
    /// Any mention counts, in a group that is skipped too: more units than need be say
    /// what they assume, none fewer.
    pub(crate) fn set_compiler_names(&mut self, names: Vec<String>) {
        let mut set: std::collections::HashSet<Rc<str>> = (names.into_iter())
            .map(Rc::from)
            .filter(|n: &Rc<str>| !self.settled.contains(n))
            .collect();
        loop {
            let more: Vec<Rc<str>> = (self.macros.iter())
                .filter(|(k, m)| !set.contains(*k) && m.body.iter().any(|t| t.ident().is_some_and(|i| set.contains(i))))
                .map(|(k, _)| k.clone())
                .collect();
            if more.is_empty() {
                break;
            }
            set.extend(more);
        }
        self.compiler_names = set;
        // Mentions in skipped groups count, so check the full text again.
        self.guards.clear();
        self.guard_bytes = 0;
    }

    /// Whether the unit rests on its assumed compiler (see `set_compiler_names`).
    pub(crate) fn compiler_consulted(&self) -> bool {
        self.compiler_consulted
    }

    /// Answer `__has_builtin(x)`, `__has_attribute(x)`, `defined(__has_feature)` and the
    /// like as the compiler of `target` does (see `c::has`); by default as an unidentified
    /// compiler, whose answers are generally read both ways.
    ///
    /// Also take the target's [`undecided`](super::target::Target::undecided) macros, those
    /// whose definition the image does not tell (the build's options not recorded): `target`
    /// is the one whose `predefines` this preprocessor was made with.
    pub fn set_target_queries(&mut self, target: &super::target::Target) {
        self.queries = target.clone();
        self.for_build = true;
        self.undecided = target.undecided().into_iter().collect();
    }

    /// Read the unit as the reading that flips the atoms `flips` of `atoms` (see [`Atoms`]):
    /// the atoms of the unit met so far by other readings, which this one numbers alike and
    /// adds to.
    pub(crate) fn set_reading(&mut self, atoms: Atoms, flips: Dep) {
        self.atoms = atoms;
        self.flips = flips;
    }

    /// The atoms of the unit, those this reading met added.
    pub(crate) fn atoms(&self) -> &Atoms {
        &self.atoms
    }

    /// The not_sure answers each identifier depends on, beyond the tokens that name it: those
    /// of groups at file scope another reading reads, which name it (see `name_dep`).
    pub(crate) fn name_deps(&self) -> &HashMap<Rc<str>, Dep> {
        &self.name_dep
    }

    /// What the whole unit depends on: an `#include` or `#line` in a group another reading
    /// reads, a `#pragma STDC FP_CONTRACT` in one.
    pub(crate) fn unit_dep(&self) -> Dep {
        self.ambient | self.fp_dep
    }

    /// Per atom standing for a query's value that several answers decide together: the
    /// query whose answer it is here, and what decides that it is (see `derived`).
    pub(crate) fn derived(&self) -> &HashMap<usize, (String, Dep)> {
        &self.derived
    }

    /// What would decide not_sure answers of the unit, each with the atoms whose value it
    /// would decide: the option to give cverif where a predefined macro is not known for want
    /// of the build's options or of its compiler, the toolchain's include directories where a
    /// name reserved for the implementation is not known because cverif read its own
    /// stand-in for a standard header.  Only words for the results: nothing is decided by
    /// them.
    pub(crate) fn hints(&self) -> &[(String, Dep)] {
        &self.hints
    }

    /// Note that `hint` would decide the atoms `dep` (see `hints`).
    fn add_hint(&mut self, hint: String, dep: Dep) {
        match self.hints.iter_mut().find(|(h, _)| *h == hint) {
            Some((_, d)) => *d |= dep,
            None => self.hints.push((hint, dep)),
        }
    }

    /// The names a `#pragma weak` makes weak, in some reading.
    pub(crate) fn weak_names(&self) -> &std::collections::HashSet<String> {
        &self.weak_names
    }

    /// `#pragma weak` followed by `operands` (or `_Pragma("weak ...")`) was met: note the
    /// symbols it may make weak (`weak_names`), and return them.
    ///
    /// The pragma names an identifier of the program, which a declaration before or after
    /// it declares (`#pragma weak f`), or defines one as another name of a second
    /// (`#pragma weak f = g`).  Every identifier among its operands is taken: GCC makes the
    /// first weak whatever follows it and clang drops a pragma with anything after the
    /// name (measured, GCC 16.2 and clang 22 for ARM), so the names taken are at least
    /// those either makes weak.  Where an operand is the name of a macro (as defined here
    /// or in any reading), clang makes weak what the macro expands to and GCC the name
    /// itself: which symbol is weak is then not known, and any may be ([`WEAK_ANY`]).
    fn weak_pragma(&mut self, operands: &[Token]) -> Vec<String> {
        let ids = || operands.iter().filter_map(|t| t.ident());
        let mut names: Vec<String> = ids().map(|i| i.to_string()).collect();
        if ids().any(|i| self.macros.contains_key(i) || self.mdefs.contains_key(i) || self.compiler_dependent(i)) {
            names.push(WEAK_ANY.to_string());
        }
        self.weak_names.extend(names.iter().cloned());
        names
    }

    /// The token that stands for a `#pragma weak` of `names` in what the parser reads, made
    /// from `like`: an identifier no source can spell, [`PRAGMA_WEAK`] followed by the
    /// names.  The parser is given the pragma itself, as it is given `#pragma pack`, so
    /// that every way to it has the names: a program read without them would take a weak
    /// symbol's address for one that cannot be null (`Program::may_be_weak`).
    fn weak_token(loc: Loc, like: &Token, names: &[String]) -> Token {
        Token {
            tok: Tok::Ident(format!("{PRAGMA_WEAK}{}", names.join(" ")).into()),
            loc,
            bol: false,
            ..like.clone()
        }
    }

    /// Where the unit could not be read: an `#error` in a group that depends on these
    /// not_sure answers (no compiler read the unit so).
    pub(crate) fn infeasible(&self) -> Option<Dep> {
        self.infeasible
    }

    /// Formerly: the include directories are all the compiler searched, so that
    /// `__has_include` of a header not found in them is 0.  That is a belief about the build,
    /// not something the image or the files show: a header not found is now not_sure
    /// whatever this says (the unit is read both ways), and one found is there.
    #[deprecated(
        since = "0.1.11",
        note = "has no effect: `__has_include` of a header not found is not_sure, read both ways"
    )]
    pub fn set_include_paths_complete(&mut self, on: bool) {
        let _ = on;
    }

    /// Take relative file names (the source, `-I` directories, `#include`d files) from `dir`.
    pub fn set_work_dir(&mut self, dir: PathBuf) {
        self.work_dir = Some(dir);
    }

    /// How `__FILE__` names files (by default as cverif reads them).
    pub fn set_file_names(&mut self, names: FileNames) {
        self.names = names;
    }

    /// What `__FILE__` says in the file `id`.
    fn spelled(&self, id: u16) -> String {
        let read = self
            .files
            .get(id as usize)
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let base = match (&self.work_dir, std::env::current_dir()) {
            (Some(d), Ok(cwd)) => cwd.join(d),
            (Some(d), Err(_)) => d.clone(),
            (None, Ok(cwd)) => cwd,
            (None, Err(_)) => PathBuf::new(),
        };
        self.names.spell(&read, self.line_named.contains(&id), &base)
    }

    /// Search `dirs` for quoted includes only (`-iquote`).
    pub fn set_quote_dirs(&mut self, dirs: Vec<PathBuf>) {
        self.quote_dirs = dirs;
    }

    /// Where the file named `p` is.
    fn real(&self, p: &Path) -> PathBuf {
        match &self.work_dir {
            Some(d) if p.is_relative() => d.join(p),
            _ => p.to_path_buf(),
        }
    }

    /// Run the files of `-imacros`: their macros are kept, their text is not.
    pub fn macro_files(&mut self, files: &[PathBuf]) -> Res<()> {
        for f in files {
            let toks = self.load(f, Loc::default())?;
            self.sub_run(toks, Some(f.clone()), Loc::default())?;
        }
        Ok(())
    }

    pub fn file_name(&self, loc: Loc) -> String {
        self.files
            .get(loc.file as usize)
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    }

    /// Preprocess a source file into a token list terminated by `Tok::Eof`.
    pub fn preprocess_file(&mut self, path: &Path, forced: &[PathBuf]) -> Res<Vec<Token>> {
        self.base_file = Some(path.display().to_string());
        let mut out = Vec::new();
        for f in forced {
            let toks = self.load(f, Loc::default())?;
            out.extend(self.sub_run(toks, Some(f.clone()), Loc::default())?);
        }
        let toks = self.load(path, Loc::default())?;
        let body = self.run(toks.into(), true, Some(path.to_path_buf()))?;
        if out.is_empty() {
            out = body;
        } else {
            out.extend(body);
        }
        self.single_constants(&mut out);
        let loc = out.last().map(|t| t.loc).unwrap_or_default();
        out.push(Token {
            tok: Tok::Eof,
            loc,
            bol: true,
            space: false,
            hide: None,
            literal: None,
            dep: 0,
        });
        Ok(out)
    }

    /// Like [`Preprocessor::preprocess_file`], for text that is not in a file (`name` is what
    /// messages call it).
    pub fn preprocess_text(&mut self, name: &Path, src: &str) -> Res<Vec<Token>> {
        self.base_file = Some(name.display().to_string());
        let toks = self.load_text(name.to_path_buf(), src)?;
        let mut out = self.run(toks.into(), true, Some(name.to_path_buf()))?;
        self.single_constants(&mut out);
        let loc = out.last().map(|t| t.loc).unwrap_or_default();
        out.push(Token {
            tok: Tok::Eof,
            loc,
            bol: true,
            space: false,
            hide: None,
            literal: None,
            dep: 0,
        });
        Ok(out)
    }

    /// The type of the unsuffixed floating constants of the preprocessed tokens `out`.
    ///
    /// C11 6.4.4.2p4 gives an unsuffixed floating constant type `double`; GCC's
    /// `-fsingle-precision-constant` gives it type `float`, its value the text rounded once
    /// to single precision, exactly as if it had the suffix `f` (an `l`- or `f`-suffixed
    /// constant is unchanged; `__FLT_EVAL_METHOD__` stays 0, so nothing is evaluated in a
    /// wider type).  So under the option each such token is read with an `f` appended, after
    /// preprocessing (stringizing and pasting saw the source's spelling, as the compiler's
    /// did).
    ///
    /// Whether the unit was built with it is what the image's records of the unit's options
    /// say (`Target::single_constant`).  Where they do not say, it is a not_sure answer of
    /// the unit, an atom (`-fsingle-precision-constant`, made where the unit has such a
    /// constant) that every such token depends on: the first reading reads them as `double`,
    /// another as `float`, and a function whose source has one is proved only if proved
    /// under both (see `readings`).  A wrong type would have the source compute in another
    /// precision than the build did (issue #126: `1024.0 / adc - 1` divided in single
    /// precision by the binary, in double by the source, one unit in the last place apart).
    fn single_constants(&mut self, out: &mut [Token]) {
        if !self.for_build || self.queries.single_constant == Some(false) {
            return;
        }
        let known = self.queries.single_constant.is_some();
        for t in out.iter_mut() {
            let Tok::Num(s) = &t.tok else { continue };
            if !unsuffixed_float(s) {
                continue;
            }
            let single = known || {
                let (i, bit) = self.atoms.atom(SINGLE_CONSTANT);
                t.dep |= bit;
                self.atoms.value(i, self.flips)
            };
            if single {
                t.tok = Tok::Num(format!("{s}f").into());
            }
        }
    }

    fn load(&mut self, path: &Path, loc: Loc) -> Res<Vec<Token>> {
        let bytes = match std::fs::read(self.real(path)) {
            Ok(b) => b,
            Err(e) => return err(loc, format!("cannot read {}: {e}", path.display())),
        };
        self.load_bytes(path, bytes)
    }

    fn load_bytes(&mut self, path: &Path, bytes: Vec<u8>) -> Res<Vec<Token>> {
        // On a repeat, a guard macro defined in every reading makes the body
        // inert. Still run both directives, including their normal bookkeeping.
        // Check the bytes themselves: neither a path nor a timestamp identifies them.
        if let Some((previous, guard)) = self.guards.get(path)
            && *previous == bytes
            && let Some(name) = guard[2].ident()
            && self.macros.contains_key(name)
            && !self.mdep.contains_key(name)
        {
            let id = self.files.len() as u16;
            self.files.push(path.to_path_buf());
            let mut pair = guard.to_vec();
            for t in &mut pair {
                t.loc.file = id;
            }
            return Ok(pair);
        }
        let toks = self.load_text(path.to_path_buf(), &String::from_utf8_lossy(&bytes))?;
        if bytes.len() >= MIN_HEADER_BYTES
            && self.guard_bytes + bytes.len() <= GUARD_BYTES
            && !self.guards.contains_key(path)
            && let Some(guard) = header_guard(&toks)
        {
            self.guard_bytes += bytes.len();
            self.guards.insert(path.to_path_buf(), (bytes, guard));
        }
        Ok(toks)
    }

    fn load_text(&mut self, path: PathBuf, src: &str) -> Res<Vec<Token>> {
        let id = self.files.len() as u16;
        self.files.push(path);
        // A UTF-8 byte-order mark at the very start of a file (and only there) is not part of
        // its text: GCC, clang and the usual preprocessors skip it.
        let src = src.strip_prefix('\u{feff}').unwrap_or(src);
        let toks = tokenize(src, id)?;
        if !self.compiler_consulted && !self.compiler_names.is_empty() {
            self.compiler_consulted = (toks.iter()).any(|t| t.ident().is_some_and(|i| self.compiler_names.contains(i)));
        }
        Ok(toks)
    }

    /// Files an `#include` of `name` may designate, in search order.  With `next`
    /// (`#include_next`), only directories after the one holding the current file.
    fn include_candidates(&self, name: &str, angled: bool, next: bool, cur: Option<&Path>) -> Vec<PathBuf> {
        let mut cands = Vec::new();
        let dir = cur.and_then(|c| c.parent());
        if !angled
            && !next
            && let Some(dir) = dir
        {
            cands.push(dir.join(name));
        }
        if Path::new(name).is_absolute() {
            return vec![PathBuf::from(name)];
        }
        // (`#include_next` goes on after the directory the current file was found in, among
        // the quote directories too for a quoted include.)
        let dirs: Vec<&PathBuf> = if angled {
            self.include_dirs.iter().collect()
        } else {
            self.quote_dirs.iter().chain(&self.include_dirs).collect()
        };
        let skip = match (next, dir) {
            (true, Some(dir)) => dirs.iter().position(|d| *d == dir).map_or(0, |i| i + 1),
            _ => 0,
        };
        for d in dirs.into_iter().skip(skip) {
            cands.push(d.join(name));
        }
        cands
    }

    /// Whether `__has_include` finds the header `name` in the directories cverif was given
    /// (or the including file's own): it is there, so the compiler, which read the unit from
    /// them, finds it too.  Of cverif's own stand-ins for the standard headers, only those
    /// the C standard requires of every implementation, freestanding ones included
    /// (C11 4p6).  A header not found is not known to be absent: the compiler may have had
    /// other directories (its own, a `-I` nobody gave cverif), so the query is not_sure.
    fn has_include(&self, name: &str, angled: bool, next: bool, cur: Option<&Path>) -> bool {
        const FREESTANDING: &[&str] = &[
            "float.h",
            "iso646.h",
            "limits.h",
            "stdalign.h",
            "stdarg.h",
            "stdbool.h",
            "stddef.h",
            "stdint.h",
            "stdnoreturn.h",
        ];
        self.include_candidates(name, angled, next, cur)
            .iter()
            .any(|c| self.real(c).is_file())
            || FREESTANDING.contains(&name)
    }

    fn include(&mut self, name: &str, angled: bool, next: bool, cur: Option<&Path>, loc: Loc) -> Res<Vec<Token>> {
        for c in self.include_candidates(name, angled, next, cur) {
            if self.real(&c).is_file() {
                if self.once.contains(&c) {
                    // (Read by a reading that did not read its `#pragma once`.)
                    if let Some(d) = self.once_dep.get(&c) {
                        self.ambient |= *d;
                    }
                    return Ok(Vec::new());
                }
                let toks = self.load(&c, loc)?;
                return self.sub_run(toks, Some(c), loc);
            }
        }
        if let Some((std_name, text)) = BUILTIN_HEADERS.iter().find(|(n, _)| *n == name) {
            let p = PathBuf::from(format!("<builtin>/{name}"));
            if self.once.contains(&p) {
                return Ok(Vec::new());
            }
            self.once.push(p.clone());
            self.substituted = true;
            self.stand_ins.push(std_name);
            let toks = self.load_text(p.clone(), text)?;
            return self.sub_run(toks, Some(p), loc);
        }
        err(loc, format!("include file not found: {name}"))
    }

    fn sub_run(&mut self, toks: Vec<Token>, path: Option<PathBuf>, loc: Loc) -> Res<Vec<Token>> {
        if self.depth > 100 {
            return err(loc, "#include nested too deeply");
        }
        self.depth += 1;
        let r = self.run(toks.into(), true, path);
        self.depth -= 1;
        r
    }

    /// What decides whether the text after the conditional directives `conds` (of the
    /// current file) is read: see `Cond::dep`.
    fn ctx(&self, conds: &[Cond]) -> Dep {
        conds.last().map_or(self.base_ctx, |c| c.dep) | self.ambient
    }

    /// For text the conditional directives `conds` skip here: the not_sure answers under
    /// which another reading reads it (0: no reading does).
    fn skip_rel(conds: &[Cond]) -> Dep {
        match conds.last() {
            Some(c) if !c.active => {
                if c.parent {
                    c.own
                } else {
                    c.outer_skip
                }
            }
            _ => 0,
        }
    }

    /// Emit `t` (read here): it depends on what decides whether it is read (with
    /// `directives`, the text of a file; otherwise an expansion's, emitted again later) and
    /// on the definitions of the macro it names.
    fn emit(&mut self, out: &mut Vec<Token>, mut t: Token, conds: &[Cond], directives: bool) {
        // (Nothing scans these again: the white space is what the marks say, see `Lead`.)
        if !self.arg_scan && t.hide.is_some() {
            t.space = match t.lead().own {
                Ws::Own => t.space,
                Ws::No => false,
                Ws::Yes => true,
            };
            t.hide = None;
        }
        if directives {
            t.literal = None;
            self.end_skip();
            t.dep |= self.ctx(conds) | std::mem::take(&mut self.pending);
            match &t.tok {
                Tok::Punct("(" | "[" | "{") => self.out_depth += 1,
                Tok::Punct(")" | "]" | "}") => self.out_depth -= 1,
                _ => {}
            }
        }
        if let Tok::Ident(name) = &t.tok
            && let Some(d) = self.mdep.get(name)
        {
            t.dep |= *d;
        }
        out.push(t);
    }

    /// A token of text skipped here that another reading reads (under `d`): what it may
    /// declare, at file scope, depends on `d`; so does the token read after it, next to
    /// which it lies, and `__COUNTER__` from here on, if it uses it.
    ///
    /// What it may declare: a name in declarator position at file scope (followed by `(`,
    /// `[`, `=`, `,`, `;`, `:`, `{` or `)`, or after `struct`, `union` or `enum`, or the
    /// last of the text), an enumeration constant, and, where it names a macro (as defined
    /// here or in any reading), whatever the macro's replacement lists name and its
    /// operands: they may expand to declarations.  A name the text only uses (a type of a
    /// parameter, a local of a function it defines) gains no declaration there.
    fn skipped(&mut self, t: &Token, d: Dep) {
        self.pending |= d;
        let depth = self.out_depth + self.skip_delta;
        if let Some((name, tag)) = self.skip_ident.take() {
            let declares = tag || matches!(t.tok, Tok::Punct("(" | "[" | "=" | "," | ";" | ":" | "{" | ")"));
            if declares {
                *self.name_dep.entry(name).or_default() |= d;
            }
        }
        match &t.tok {
            Tok::Punct(p @ ("(" | "[" | "{")) => {
                if *p == "(" && self.skip_prev_macro {
                    self.skip_args.push(depth);
                }
                if *p == "{" && self.skip_prev_enum {
                    self.skip_enum.push(depth);
                }
                self.skip_delta += 1;
            }
            Tok::Punct(")" | "]" | "}") => {
                self.skip_delta -= 1;
                let depth = self.out_depth + self.skip_delta;
                self.skip_args.retain(|&a| a < depth);
                self.skip_enum.retain(|&a| a < depth);
            }
            Tok::Ident(name) => {
                let is_macro = self.macros.contains_key(name) || self.mdefs.contains_key(name);
                if is_macro {
                    self.taint_macro(name, d, 0);
                }
                if !self.skip_args.is_empty() || !self.skip_enum.is_empty() || self.skip_delta < 0 {
                    *self.name_dep.entry(name.clone()).or_default() |= d;
                } else if depth <= 0 {
                    self.skip_ident = Some((name.clone(), self.skip_prev_tag));
                }
                if &**name == "__COUNTER__" {
                    self.counter_dep |= d;
                }
            }
            // (`_Pragma("weak f")` in the reading that reads this: the names are weak in
            // every reading, as those of a `#pragma weak` skipped here are.  Any string
            // that reads so is taken for one.)
            Tok::Str(text) => {
                if let Ok(toks) = tokenize(&String::from_utf8_lossy(text), t.loc.file)
                    && toks.first().and_then(|w| w.ident()).is_some_and(|w| &**w == "weak")
                {
                    self.weak_pragma(&toks[1..]);
                }
            }
            _ => {}
        }
        let word = t.ident().map(|n| &**n);
        self.skip_prev_tag = matches!(word, Some("struct" | "union" | "enum"));
        self.skip_prev_enum = word == Some("enum") || (self.skip_prev_enum && word.is_some());
        self.skip_prev_macro = word.is_some_and(|n| self.macros.contains_key(n) || self.mdefs.contains_key(n));
        self.skip_dep = d;
    }

    /// The end of a text skipped here: its last name may declare (see `skipped`).
    fn end_skip(&mut self) {
        if let Some((name, _)) = self.skip_ident.take() {
            *self.name_dep.entry(name).or_default() |= self.skip_dep;
        }
        self.skip_args.clear();
        self.skip_enum.clear();
        (self.skip_prev_tag, self.skip_prev_enum, self.skip_prev_macro) = (false, false, false);
    }

    /// The names the replacement lists of macro `name` (every definition it has in some
    /// reading) name, and theirs: they may be declared where the macro is expanded.
    fn taint_macro(&mut self, name: &Rc<str>, d: Dep, depth: u32) {
        if depth > 4 {
            return;
        }
        let mut bodies: Vec<Rc<Macro>> = self.macros.get(name).cloned().into_iter().collect();
        bodies.extend(self.mdefs.get(name).into_iter().flatten().flatten().cloned());
        for m in bodies {
            for t in &m.body {
                if let Some(id) = t.ident() {
                    let e = self.name_dep.entry(id.clone()).or_default();
                    if *e & d == d {
                        continue;
                    }
                    *e |= d;
                    if self.macros.contains_key(id) || self.mdefs.contains_key(id) {
                        self.taint_macro(&id.clone(), d, depth + 1);
                    }
                }
            }
        }
    }

    /// Expand macros in `input`; with `directives`, also process preprocessor directives.
    fn run(&mut self, input: VecDeque<Token>, directives: bool, cur: Option<PathBuf>) -> Res<Vec<Token>> {
        Ok(self.scan(input, directives, cur, false)?.0)
    }

    /// One scan of `input` for macros to replace (C11 6.10.3.4), with what lies after its
    /// last token.  `arg`: the input is an argument of a macro, replaced before it is
    /// substituted (6.10.3.1): "as if [its tokens] formed the rest of the preprocessing
    /// file; no other preprocessing tokens are available", while the macros being replaced
    /// around the invocation still are.
    fn scan(
        &mut self,
        input: VecDeque<Token>,
        directives: bool,
        cur: Option<PathBuf>,
        arg: bool,
    ) -> Res<(Vec<Token>, Lead)> {
        let base = std::mem::replace(&mut self.scan_base, self.replacing.len());
        let trail = std::mem::replace(&mut self.trail, Lead::NONE);
        let was_arg = std::mem::replace(&mut self.arg_scan, arg);
        let out = self.scan_tokens(input, directives, cur);
        self.replacing.truncate(self.scan_base);
        self.scan_base = base;
        self.arg_scan = was_arg;
        let trail = std::mem::replace(&mut self.trail, trail);
        Ok((out?, trail))
    }

    /// The replacements of this scan that are over (`input` holds no more of their tokens)
    /// end: their macros may be replaced again.
    fn ended(&mut self, input: &VecDeque<Token>) {
        while self.replacing.len() > self.scan_base && self.replacing.last().is_some_and(|r| input.len() <= r.1) {
            self.replacing.pop();
        }
    }

    /// The next token of `input`.
    ///
    /// A replacement ends only here, when a token is asked for after its last one: a macro
    /// invoked by the last tokens of a replacement list is replaced while that list's macro
    /// still is (`#define f(a) a*g` / `#define g(a) f(a)`: `f(2)(9)` is `2*9*g`, which C11
    /// 6.10.3.4p4 leaves unspecified and GCC and clang both give).
    ///
    /// A token that names a macro being replaced is marked: it is not replaced, now or
    /// later (6.10.3.4p2), whether it is read to be scanned or as part of an argument.
    fn next(&mut self, input: &mut VecDeque<Token>) -> Option<Token> {
        self.ended(input);
        let mut t = input.pop_front()?;
        if let Tok::Ident(name) = &t.tok
            && self.replacing.iter().any(|r| r.0 == *name)
        {
            t.paint();
        }
        Some(t)
    }

    /// `lead` lies before the next token of `input` (see [`Lead`]).  `gone`: it is of a
    /// replacement that gave no token, which clang forgets at the end of an argument.
    fn pad_front(&mut self, input: &mut VecDeque<Token>, lead: Lead, gone: bool) {
        match input.front_mut() {
            Some(n) => n.set_lead(lead.then(n.lead())),
            None if gone => self.trail = lead.doubted(Lead::EMPTY).then(self.trail),
            None => self.trail = lead.then(self.trail),
        }
    }

    fn scan_tokens(&mut self, mut input: VecDeque<Token>, directives: bool, cur: Option<PathBuf>) -> Res<Vec<Token>> {
        let mut out = Vec::new();
        let mut conds: Vec<Cond> = Vec::new();
        while let Some(t) = self.next(&mut input) {
            let active = conds.last().is_none_or(|c| c.active);
            // (No token of a replacement begins a line: see `expand_macro`.)
            if directives && t.bol && t.is_punct("#") {
                let mut line = Vec::new();
                while input.front().is_some_and(|n| !n.bol) {
                    line.push(input.pop_front().unwrap());
                }
                self.directive(t.loc, line, &mut conds, &mut input, &mut out, cur.as_deref())?;
                continue;
            }
            if !active {
                let rel = Self::skip_rel(&conds);
                if directives && rel != 0 {
                    let d = rel | self.ctx(&conds);
                    self.skipped(&t, d);
                }
                continue;
            }
            if let Tok::Ident(name) = &t.tok {
                if &**name == "__LINE__" {
                    let t = Token {
                        tok: Tok::Num(t.loc.line.to_string().into()),
                        ..t
                    };
                    self.emit(&mut out, t, &conds, directives);
                    continue;
                }
                if &**name == "__COUNTER__" {
                    self.counter += 1;
                    let mut t = Token {
                        tok: Tok::Num((self.counter - 1).to_string().into()),
                        ..t
                    };
                    t.dep |= self.counter_dep;
                    // (Another reading that does not read this one counts otherwise after it.)
                    self.counter_dep |= self.ctx(&conds) | t.dep;
                    self.emit(&mut out, t, &conds, directives);
                    continue;
                }
                if &**name == "_Pragma" && input.front().is_some_and(|n| n.is_punct("(")) {
                    // `_Pragma("...")`: like the directive, nothing here depends on it (but
                    // whether it may give functions options of their own), but for `pack`
                    // and `weak`, which the parser is given (see `pragma_pack`,
                    // `weak_pragma`).
                    let mut pack = None;
                    let mut weak = None;
                    while let Some(n) = input.pop_front() {
                        if n.is_punct(")") {
                            break;
                        }
                        if let Tok::Str(s) = &n.tok {
                            let text = String::from_utf8_lossy(s);
                            let words: Vec<&str> = (text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')))
                                .filter(|w| !w.is_empty())
                                .collect();
                            // (The text after the two words, where it begins with them.)
                            let operands = (text.trim_start().strip_prefix("GCC"))
                                .and_then(|r| r.trim_start().strip_prefix("optimize"));
                            self.function_options |= function_options(&words, operands);
                            self.aliasing_unread |= aliasing_unread(&words, operands);
                            if words.first() == Some(&PACK) {
                                // (The string's tokens are the pragma's, as in the directive.)
                                let toks = tokenize(&text, t.loc.file)?;
                                let ctx = self.ctx(&conds);
                                let p = self.pragma_pack(t.loc, &t, toks.get(1..).unwrap_or(&[]), ctx)?;
                                pack = Some(p);
                            }
                            if words.first() == Some(&"GCC")
                                && let Ok(toks) = tokenize(&text, t.loc.file)
                                && let Some(what) = options_pragma(&toks)
                            {
                                let ctx = self.ctx(&conds);
                                pack = Some(self.options_pragma(t.loc, &t, what, ctx));
                            }
                            if words.first() == Some(&"weak")
                                && let Ok(toks) = tokenize(&text, t.loc.file)
                            {
                                // (The string's tokens are the pragma's, as in the directive.)
                                let names = self.weak_pragma(toks.get(1..).unwrap_or(&[]));
                                weak = (!names.is_empty()).then(|| Self::weak_token(t.loc, &t, &names));
                            }
                        }
                    }
                    for p in [pack, weak].into_iter().flatten() {
                        self.emit(&mut out, p, &conds, directives);
                    }
                    continue;
                }
                // The file names: of the file the token is in (as `#line` names it), its last
                // component, and of the main source file.
                let file = match &**name {
                    "__FILE__" => Some(self.spelled(t.loc.file)),
                    // (Not once the source or -U undefined it: then it is no macro.)
                    "__FILE_NAME__"
                        if self.file_name_macro && !self.macros.contains_key(name) && !self.settled.contains(name) =>
                    {
                        let f = self.file_name(t.loc);
                        Some(f.rsplit(['/', '\\']).next().unwrap_or(&f).to_string())
                    }
                    "__BASE_FILE__" if !self.macros.contains_key(name) => self.base_file.as_ref().map(|b| {
                        let base = self.files.iter().position(|f| f.display().to_string() == *b);
                        match base {
                            Some(i) => self.spelled(i as u16),
                            None => b.clone(),
                        }
                    }),
                    _ => None,
                };
                if let Some(f) = file {
                    let t = Token {
                        tok: Tok::Str(f.as_bytes().into()),
                        ..t
                    };
                    self.emit(&mut out, t, &conds, directives);
                    continue;
                }
                if &**name == "__INCLUDE_LEVEL__" && !self.macros.contains_key(name) {
                    let t = Token {
                        tok: Tok::Num(self.depth.to_string().into()),
                        ..t
                    };
                    self.emit(&mut out, t, &conds, directives);
                    continue;
                }
                // In an `#if`: a name whose definition differs between the readings but that
                // stands for a value in each is that value (see `opaque`).
                if self.opaques.is_some()
                    && !t.painted()
                    && self.mdep.get(name).is_some_and(|d| *d != 0)
                    && let Some(m) = self.opaque(&t, &mut input)
                {
                    out.push(m);
                    continue;
                }
                if !t.painted()
                    && let Some(m) = self.macros.get(name).cloned()
                    && self.expand_macro(
                        &t,
                        name.clone(),
                        &m,
                        &mut input,
                        directives.then_some(&mut conds),
                        cur.as_deref(),
                    )?
                {
                    continue;
                }
                // A macro can introduce __has_builtin(NAME) during an #if.
                // Clang takes NAME literally, even if expanding it would
                // spell a known built-in. Keep it for query_opaque just
                // as eval_if_inner does for a directly written query.
                if self.opaques.is_some()
                    && &**name == "__has_builtin"
                    && matches!(self.queries.compiler, super::target::Compiler::Clang(..))
                    && input.front().is_some_and(|t| t.is_punct("("))
                    && input.get(2).is_some_and(|t| t.is_punct(")"))
                    && let Some(arg) = input.get_mut(1)
                {
                    arg.paint();
                }
            }
            self.emit(&mut out, t, &conds, directives);
        }
        if !conds.is_empty() {
            return err(out.last().map(|t| t.loc).unwrap_or_default(), "unterminated #if");
        }
        Ok(out)
    }

    /// Replace the invocation of macro `m` that its name `t` begins (C11 6.10.3): the
    /// replacement list, with its parameters replaced by the arguments (6.10.3.1) and its `#`
    /// and `##` applied (6.10.3.2, 6.10.3.3), is put at the front of `input`, where it is
    /// scanned again along with the tokens after the invocation (6.10.3.4p1).
    ///
    /// Returns false if `t` names a function-like macro not followed by `(`: that is no
    /// invocation, and the name may still be replaced where it is scanned again with a `(`
    /// after it.  `conds`: the conditional directives open where the call is (None where
    /// directives are not processed), which those between its arguments continue.
    fn expand_macro(
        &mut self,
        t: &Token,
        name: Rc<str>,
        m: &Macro,
        input: &mut VecDeque<Token>,
        conds: Option<&mut Vec<Cond>>,
        cur: Option<&Path>,
    ) -> Res<bool> {
        let mut call = Call {
            args: Vec::new(),
            expanded: Vec::new(),
            omitted: false,
        };
        if m.func {
            if !input.front().is_some_and(|n| n.is_punct("(")) {
                return Ok(false);
            }
            self.next(input);
            let mut args: Vec<Vec<Token>> = vec![Vec::new()];
            let mut depth = 0;
            // Conditional directives between the arguments of a call spanning several lines
            // (C11 6.10.3p11 leaves them undefined; GCC and clang process them as they
            // collect the arguments): only the active lines are arguments.  They belong to
            // the conditionals of the text around the call, as GCC's do: an `#if` may open
            // among the arguments and close after the call (`F(a |` / `#if X` / `b));` /
            // `#else` / `0));` / `#endif`), or one opened before the call close among them.
            let mut local: Vec<Cond> = Vec::new();
            let conds = match conds {
                Some(c) => c,
                None => &mut local,
            };
            let mut sink = Vec::new();
            loop {
                let Some(a) = self.next(input) else {
                    return err(t.loc, format!("unterminated call to macro {name}"));
                };
                if a.bol && a.is_punct("#") {
                    let mut line = Vec::new();
                    while input.front().is_some_and(|n| !n.bol) {
                        line.push(input.pop_front().unwrap());
                    }
                    self.directive(a.loc, line, conds, input, &mut sink, cur)?;
                    if !sink.is_empty() {
                        // (Text a directive brings in, `#include`, is not modelled there.)
                        return err(a.loc, format!("#include among the arguments of macro {name}"));
                    }
                    continue;
                }
                if conds.last().is_some_and(|c| !c.active) {
                    continue;
                }
                if a.is_punct("(") {
                    depth += 1;
                } else if a.is_punct(")") {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                } else if a.is_punct(",") && depth == 0 && (args.len() <= m.params.len() || !m.variadic) {
                    args.push(Vec::new());
                    continue;
                }
                args.last_mut().unwrap().push(a);
            }
            // The number of arguments (6.10.3p4): as many as parameters, the variable ones
            // being one more that may be left out.  No token at all is one empty argument,
            // or none for a macro without parameters.
            let named = m.params.len();
            let given = args.len();
            let none = given == 1 && args[0].is_empty();
            if m.variadic && given == named && named > 0 {
                args.push(Vec::new());
                call.omitted = true;
            } else if named == 0 && !m.variadic && none {
                args.clear();
            } else if given != named + m.variadic as usize {
                return err(
                    t.loc,
                    format!(
                        "macro {name} expects {}{named} arguments, got {}",
                        if m.variadic { "at least " } else { "" },
                        if none { 0 } else { given }
                    ),
                );
            }
            call.expanded = vec![None; args.len()];
            call.args = args;
        }
        let (pieces, pend) = self.substitute(t, &name, m, &mut call, &m.body, 0)?;
        let mut body = Self::tokens(Self::paste(t, &name, pieces)?);
        // (What the expansion gives depends on what the call's own token does and on the
        // macro's definition.)
        let dep = t.dep | self.mdep.get(&name).copied().unwrap_or(0);
        for b in body.iter_mut() {
            b.dep |= dep;
            b.loc = t.loc;
            // (A new line among the arguments was white space; no token of a replacement
            // begins a line, so none is taken for a directive.)
            b.space |= b.bol;
            b.bol = false;
        }
        // The white space around the replacement (see `Lead`).
        let white = t.space || t.bol;
        let before = t.lead().then(Lead::begin(white));
        let after = pend.then(Lead::END);
        match body.first_mut() {
            Some(f) => {
                f.set_lead(before.then(f.lead()));
                self.pad_front(input, after, false);
            }
            None if m.body.is_empty() => self.pad_front(input, t.lead().then(Lead::gone(white)), true),
            None => self.pad_front(input, before.then(after).doubted(Lead::EMPTY), true),
        }
        // The macro is being replaced until the tokens of its replacement are all read: its
        // name found among them, or in what they are replaced by, is not replaced.
        self.replacing.push((name, input.len()));
        for b in body.into_iter().rev() {
            input.push_front(b);
        }
        Ok(true)
    }

    /// Argument `pi` of `call`, completely macro-replaced (C11 6.10.3.1): once, however
    /// often its parameter is used (`__COUNTER__` in it counts once), and not at all where
    /// only `#` and `##` use it.
    fn expanded<'c>(&mut self, call: &'c mut Call, pi: usize) -> Res<&'c (Vec<Token>, Lead)> {
        if call.expanded[pi].is_none() {
            let mut raw = call.args[pi].clone();
            if let Some(f) = raw.first_mut() {
                f.set_lead(Lead::NONE);
            }
            call.expanded[pi] = Some(self.scan(raw.into(), false, None, true)?);
        }
        Ok(call.expanded[pi].as_ref().expect("replaced above"))
    }

    /// The part `body` of the replacement list of macro `m` (the token `at` of the list and
    /// those after it), its parameters replaced by the arguments of `call` (C11 6.10.3.1),
    /// its `#` applied (6.10.3.2) and its `##` left to apply (`paste`); with what lies after
    /// its last token (see [`Lead`]).
    fn substitute(
        &mut self,
        t: &Token,
        name: &Rc<str>,
        m: &Macro,
        call: &mut Call,
        body: &[Token],
        at: usize,
    ) -> Res<(Vec<Piece>, Lead)> {
        fn put(out: &mut Vec<Piece>, pend: &mut Lead, mut tk: Token) {
            tk.set_lead(pend.then(tk.lead()));
            *pend = Lead::NONE;
            out.push(Piece::Tok(tk));
        }
        let va = m.params.len();
        let param_index = |tk: &Token| -> Option<usize> {
            let id = tk.ident()?;
            if m.variadic && (&**id == "__VA_ARGS__" || m.va_name.as_ref() == Some(id)) {
                return Some(va);
            }
            m.params.iter().position(|p| p == id)
        };
        let is_paste = |k: usize| body.get(k).is_some_and(|n| n.is_punct("##"));
        // `__VA_OPT__(` at `k`: the index of its `)`.
        let opt_end = |k: usize| -> Res<Option<usize>> {
            if !(m.variadic
                && body
                    .get(k)
                    .and_then(|b| b.ident())
                    .is_some_and(|i| &**i == "__VA_OPT__"))
                || !body.get(k + 1).is_some_and(|n| n.is_punct("("))
            {
                return Ok(None);
            }
            let mut depth = 0;
            for (j, c) in body.iter().enumerate().skip(k + 2) {
                if c.is_punct("(") {
                    depth += 1;
                } else if c.is_punct(")") {
                    if depth == 0 {
                        return Ok(Some(j));
                    }
                    depth -= 1;
                } else if c.ident().is_some_and(|i| &**i == "__VA_OPT__") {
                    return err(t.loc, format!("__VA_OPT__ within __VA_OPT__ in macro {name}"));
                }
            }
            err(t.loc, format!("unterminated __VA_OPT__ in macro {name}"))
        };
        let mut out = Vec::new();
        let mut pend = Lead::NONE;
        let mut i = 0;
        while i < body.len() {
            let bt = &body[i];
            // (Every `##` of a replacement list is the operator, in an object-like macro too.)
            if bt.is_punct("##") {
                out.push(Piece::Paste);
                i += 1;
                continue;
            }
            let first = at + i == 0;
            let after_paste = i > 0 && is_paste(i - 1);
            // GNU `, ## __VA_ARGS__`: the comma goes where the variable arguments are left
            // out; given, even empty, they follow it as they were written (an operand of
            // `##` is not replaced first), and nothing is pasted.
            if m.variadic && bt.is_punct(",") && is_paste(i + 1) && body.get(i + 2).and_then(param_index) == Some(va) {
                if is_paste(i + 3) {
                    return err(
                        t.loc,
                        format!(
                            "`, ## {}` followed by `##` in macro {name}: not supported",
                            body[i + 2].text()
                        ),
                    );
                }
                let dropped =
                    call.omitted || (va == 0 && call.args[va].is_empty() && self.gnu_comma_dropped(t.loc, name)?);
                if !dropped {
                    put(&mut out, &mut pend, bt.clone());
                    let mut raw = call.args[va].clone();
                    if let Some(f) = raw.first_mut() {
                        f.set_lead(Lead::NONE);
                    }
                    for a in raw {
                        put(&mut out, &mut pend, a);
                    }
                    pend = pend.then(Lead::END);
                }
                i += 3;
                continue;
            }
            // `# parameter`, `# __VA_OPT__(...)`: the spelling of the argument as written.
            if m.func && bt.is_punct("#") {
                let operand = match body.get(i + 1).and_then(param_index) {
                    Some(pi) => Some((call.args[pi].clone(), i + 2)),
                    None => match opt_end(i + 1)? {
                        Some(close) => Some((
                            Self::tokens(self.va_opt(t, name, m, call, &body[i + 3..close], at + i + 3)?.0),
                            close + 1,
                        )),
                        None => None,
                    },
                };
                if let Some((toks, after)) = operand {
                    let s = self.stringize(t, name, bt, &toks)?;
                    if !first && !after_paste {
                        pend = pend.then(Lead::begin(bt.space));
                    }
                    put(&mut out, &mut pend, s);
                    if !is_paste(after) {
                        pend = pend.then(Lead::END);
                    }
                    i = after;
                    continue;
                }
                // (6.10.3.2p1: both compilers refuse the definition.)
                return err(t.loc, format!("`#` is not followed by a parameter in macro {name}"));
            }
            // `__VA_OPT__(content)`: like a parameter whose argument is the content, replaced
            // as a replacement list of its own, where there are variable arguments.
            if let Some(close) = opt_end(i)? {
                let (pieces, inner) = self.va_opt(t, name, m, call, &body[i + 2..close], at + i + 2)?;
                if !first && !after_paste {
                    pend = pend.then(Lead::begin(bt.space));
                }
                if !pieces.iter().any(|p| matches!(p, Piece::Tok(_))) {
                    // No token: a placemarker.  Where the content is more than one empty
                    // argument, GCC keeps a placemarker for each (`x ## __VA_OPT__(a b) ## y`
                    // is `x y`) and clang one for all (`xy`).
                    if pieces.len() > 1 && after_paste && is_paste(close + 1) {
                        return err(
                            t.loc,
                            format!(
                                "__VA_OPT__ between two `##` in macro {name} holds empty arguments only: GCC and \
                                 clang do not join the same tokens around it: not supported"
                            ),
                        );
                    }
                    if pieces.is_empty() {
                        out.push(Piece::Empty);
                    }
                    pend = pend.doubted(Lead::EMPTY);
                }
                // (Its placemarkers stay: a `##` next to it joins what is at its end.)
                for p in pieces {
                    match p {
                        Piece::Tok(a) => put(&mut out, &mut pend, a),
                        p => out.push(p),
                    }
                }
                pend = pend.then(inner);
                if !is_paste(close + 1) {
                    pend = pend.then(Lead::END);
                }
                i = close + 1;
                continue;
            }
            let Some(pi) = param_index(bt) else {
                put(&mut out, &mut pend, bt.clone());
                i += 1;
                continue;
            };
            let before_paste = is_paste(i + 1);
            if !first && !after_paste {
                pend = pend.then(Lead::begin(bt.space));
            }
            if after_paste || before_paste {
                // An operand of `##`: the argument as written, or a placemarker (6.10.3.3p2).
                let mut raw = call.args[pi].clone();
                if let Some(f) = raw.first_mut() {
                    f.set_lead(Lead::NONE);
                }
                if raw.is_empty() {
                    out.push(Piece::Empty);
                    pend = pend.doubted(Lead::EMPTY);
                }
                for a in raw {
                    put(&mut out, &mut pend, a);
                }
            } else {
                let (toks, trail) = self.expanded(call, pi)?.clone();
                if toks.is_empty() {
                    // (A placemarker where it ends the content of a `__VA_OPT__` that is an
                    // operand of `##`; nothing anywhere else.)
                    out.push(Piece::Empty);
                    pend = pend.doubted(Lead::EMPTY);
                }
                for a in toks {
                    put(&mut out, &mut pend, a);
                }
                pend = pend.then(trail);
            }
            if !before_paste {
                pend = pend.then(Lead::END);
            }
            i += 1;
        }
        Ok((out, pend))
    }

    /// What `__VA_OPT__(content)` stands for in macro `m` (C23 6.10.4.1): nothing where the
    /// variable arguments have no token once macro-replaced, otherwise `content` with the
    /// parameters replaced and its own `#` and `##` applied, "before removal of placemarker
    /// tokens".
    fn va_opt(
        &mut self,
        t: &Token,
        name: &Rc<str>,
        m: &Macro,
        call: &mut Call,
        content: &[Token],
        at: usize,
    ) -> Res<(Vec<Piece>, Lead)> {
        use super::target::Compiler;
        // (As GCC 16 and clang 22 were observed to read it; GCC and clang took the rules of
        // the published standard in their versions 12.)
        if let Compiler::Gcc(major, ..) | Compiler::Clang(major, ..) = self.queries.compiler
            && major < 12
        {
            return err(
                t.loc,
                format!(
                    "__VA_OPT__ in macro {name}: how compilers before GCC 12 and clang 12 read it is not supported"
                ),
            );
        }
        if self.expanded(call, m.params.len())?.0.is_empty() {
            return Ok((Vec::new(), Lead::NONE));
        }
        let (pieces, pend) = self.substitute(t, name, m, call, content, at)?;
        Ok((Self::paste(t, name, pieces)?, pend))
    }

    /// Whether GNU's `, ## __VA_ARGS__` drops its comma where the macro `name` has variable
    /// arguments only and is given no token at all (an empty argument, or none?): GCC and
    /// clang drop it, except under a strict `-std=c..`, where they keep it.
    fn gnu_comma_dropped(&self, loc: Loc, name: &Rc<str>) -> Res<bool> {
        if !self.queries.strict_ansi_known {
            return err(
                loc,
                format!(
                    "macro {name} is given no argument: whether the comma before its `## __VA_ARGS__` stays depends on \
                     the unit's -std= (c.. keeps it, gnu.. drops it), which is not known"
                ),
            );
        }
        Ok(!self.queries.strict_ansi)
    }

    /// `# operand` (C11 6.10.3.2): the spelling of the tokens `toks`, one space where white
    /// space lies between two of them.
    fn stringize(&self, t: &Token, name: &Rc<str>, hash: &Token, toks: &[Token]) -> Res<Token> {
        let gcc = matches!(self.queries.compiler, super::target::Compiler::Gcc(..));
        let mut s = String::new();
        for (k, a) in toks.iter().enumerate() {
            let kept = a.literal.is_some()
                || match &a.tok {
                    Tok::Char(_) | Tok::PlainChar(_) | Tok::WChar(..) | Tok::WStr(..) | Tok::UStr(_) => false,
                    Tok::Str(b) => b.iter().all(|c| matches!(c, 0x20..=0x7e | b'\n')),
                    Tok::Other(o) => !o.contains(['\\', '"', '\'']),
                    _ => true,
                };
            if !kept {
                return err(
                    t.loc,
                    format!("`#` in macro {name}: the spelling of an argument token is not available"),
                );
            }
            if k > 0 {
                let doubt = a.lead().own_doubt;
                if doubt & Lead::UNSURE != 0 || (doubt & Lead::EMPTY != 0 && !gcc) {
                    return err(
                        t.loc,
                        format!(
                            "`#` in macro {name}: whether white space lies before `{}` is not the same in GCC and clang \
                             after a macro or an argument that gives no token, and GCC's is what is modelled: not \
                             supported for a unit that GCC is not known to have built",
                            a.text()
                        ),
                    );
                }
                if a.white() {
                    s.push(' ');
                }
            }
            a.push_spelling(&mut s);
        }
        Ok(Token {
            tok: Tok::Str(s.as_bytes().into()),
            loc: t.loc,
            bol: false,
            space: hash.space,
            hide: None,
            literal: None,
            dep: toks.iter().fold(0, |d, a| d | a.dep),
        })
    }

    /// Apply the `##` of `pieces` (C11 6.10.3.3p3), from left to right: each joins the token
    /// before it with the one after it into one token, which is a new token (it may be
    /// replaced, whatever its operands were); a placemarker joined with a token is that
    /// token.
    fn paste(t: &Token, name: &Rc<str>, pieces: Vec<Piece>) -> Res<Vec<Piece>> {
        if !pieces.iter().any(|p| matches!(p, Piece::Paste)) {
            return Ok(pieces);
        }
        let mut out: Vec<Piece> = Vec::with_capacity(pieces.len());
        let mut it = pieces.into_iter();
        while let Some(p) = it.next() {
            if !matches!(p, Piece::Paste) {
                out.push(p);
                continue;
            }
            let joined = match (out.pop(), it.next()) {
                (Some(Piece::Empty), Some(r @ (Piece::Tok(_) | Piece::Empty))) => r,
                (Some(l @ Piece::Tok(_)), Some(Piece::Empty)) => l,
                (Some(Piece::Tok(l)), Some(Piece::Tok(r))) => Piece::Tok(Self::pasted(t, name, &l, &r)?),
                _ => return err(t.loc, format!("`##` without an operand in macro {name}")),
            };
            out.push(joined);
        }
        Ok(out)
    }

    /// The tokens of `pieces`, whose `##` are applied: the placemarkers left are dropped.
    fn tokens(pieces: Vec<Piece>) -> Vec<Token> {
        (pieces.into_iter())
            .filter_map(|p| match p {
                Piece::Tok(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    /// The token `l ## r` gives.
    fn pasted(t: &Token, name: &Rc<str>, l: &Token, r: &Token) -> Res<Token> {
        let mut text = String::new();
        l.push_spelling(&mut text);
        r.push_spelling(&mut text);
        // (A digraph is tokenized as the token it stands for, and `#` would spell it so.)
        let mut toks = tokenize(&text, t.loc.file).unwrap_or_default();
        if toks.len() != 1 || DIGRAPHS.iter().any(|(d, _)| *d == text) {
            return err(
                t.loc,
                format!(
                    "pasting `{}` and `{}` does not give one preprocessing token (macro {name})",
                    l.text(),
                    r.text()
                ),
            );
        }
        let mut tk = toks.pop().expect("one token");
        tk.loc = t.loc;
        tk.bol = false;
        tk.space = l.space || l.bol;
        tk.dep = l.dep | r.dep;
        tk.set_lead(l.lead());
        Ok(tk)
    }

    /// The macro a `#define` line (`rest`, after the directive's name) defines.
    fn parse_define(loc: Loc, rest: &[Token]) -> Res<(Rc<str>, Macro)> {
        let Some(id) = rest.first().and_then(|t| t.ident()).cloned() else {
            return err(loc, "macro name expected");
        };
        let mut m = Macro {
            func: false,
            params: Vec::new(),
            variadic: false,
            va_name: None,
            body: Vec::new(),
        };
        let mut i = 1;
        if rest.get(1).is_some_and(|t| t.is_punct("(") && !t.space) {
            m.func = true;
            i = 2;
            loop {
                let Some(t) = rest.get(i) else {
                    return err(loc, "unterminated macro parameter list");
                };
                i += 1;
                if t.is_punct(")") {
                    break;
                } else if t.is_punct("...") {
                    m.variadic = true;
                } else if let Some(p) = t.ident() {
                    if rest.get(i).is_some_and(|n| n.is_punct("...")) {
                        m.variadic = true;
                        m.va_name = Some(p.clone());
                        i += 1;
                        continue;
                    }
                    m.params.push(p.clone());
                } else if !t.is_punct(",") {
                    return err(loc, "bad macro parameter list");
                }
            }
        }
        m.body = rest[i..].to_vec();
        Ok((id, m))
    }

    /// `id` is (re)defined as `m` (None: undefined) in text read where `d` decides whether
    /// it is (0: in every reading).  Its definition then depends on `d` as well as on what it
    /// depended on (`d` is 0: on nothing any more); every definition it may have is kept
    /// while it depends on something (see `opaque`).
    fn redefine(&mut self, id: &Rc<str>, m: Option<Rc<Macro>>, d: Dep, read: bool) {
        if d == 0 {
            if read {
                self.mdep.remove(id);
                self.mdefs.remove(id);
            }
            return;
        }
        let before = self.macros.get(id).cloned();
        let defs = self.mdefs.entry(id.clone()).or_insert_with(|| vec![before]);
        if defs.len() < 64 {
            defs.push(m);
        }
        *self.mdep.entry(id.clone()).or_default() |= d;
    }

    fn directive(
        &mut self,
        loc: Loc,
        line: Vec<Token>,
        conds: &mut Vec<Cond>,
        input: &mut VecDeque<Token>,
        out: &mut Vec<Token>,
        cur: Option<&Path>,
    ) -> Res<()> {
        let active = conds.last().is_none_or(|c| c.active);
        let Some(name) = line.first().and_then(|t| t.ident()).cloned() else {
            return Ok(()); // null directive or line marker
        };
        let rest = &line[1..];
        // (A new group starts: the nesting of what it skips counts from here.)
        if matches!(&*name, "if" | "ifdef" | "ifndef" | "elif" | "else" | "endif") {
            self.end_skip();
            self.skip_delta = 0;
        }
        // Text another reading reads although this one skips it (`skip`: under which
        // answers), or text read here (`ctx`: what decides that it is).
        let skip = if active { 0 } else { Self::skip_rel(conds) };
        let ctx = self.ctx(conds);
        match &*name {
            "if" | "ifdef" | "ifndef" | "elif" => {
                let is_elif = &*name == "elif";
                if is_elif && conds.is_empty() {
                    return err(loc, "#elif without #if");
                }
                // Whether the group is read: evaluated only where the chain is read and no
                // earlier branch was taken.
                let evaluate = if is_elif {
                    let c = conds.last().unwrap();
                    c.parent && !c.taken
                } else {
                    active
                };
                let (v, d) = if !evaluate {
                    (false, 0)
                } else if &*name == "if" || is_elif {
                    self.eval_if(loc, rest, cur)?
                } else {
                    let Some(id) = rest.first().filter(|t| t.ident().is_some()) else {
                        return err(loc, "macro name expected");
                    };
                    let mut toks = Vec::new();
                    if &*name == "ifndef" {
                        toks.push(Token {
                            tok: Tok::Punct("!"),
                            ..id.clone()
                        });
                    }
                    toks.push(Token {
                        tok: Tok::Ident("defined".into()),
                        ..id.clone()
                    });
                    toks.push(id.clone());
                    self.eval_if(loc, &toks, cur)?
                };
                if is_elif {
                    let c = conds.last_mut().unwrap();
                    c.own |= d;
                    c.dep |= d;
                    c.active = v;
                    c.taken |= v;
                } else {
                    // (The chain lies in text read here, or in text skipped here that another
                    // reading may read, `skip`.)
                    conds.push(Cond {
                        taken: v,
                        active: v,
                        parent: active,
                        dep: ctx | d | skip,
                        own: d,
                        outer_skip: skip,
                    });
                }
            }
            "else" => {
                let Some(c) = conds.last_mut() else {
                    return err(loc, "#else without #if");
                };
                c.active = c.parent && !c.taken;
                c.taken = true;
            }
            "endif" => {
                if conds.pop().is_none() {
                    return err(loc, "#endif without #if");
                }
            }
            // Skipped here, read by another reading: what it would do depends on `skip`.
            _ if !active && skip != 0 => {
                let d = skip | ctx;
                match &*name {
                    "define" => {
                        // (A malformed one would stop that reading: nothing to record.)
                        if let Ok((id, m)) = Self::parse_define(loc, rest) {
                            self.redefine(&id, Some(Rc::new(m)), d, false);
                        }
                    }
                    "undef" => {
                        if let Some(id) = rest.first().and_then(|t| t.ident()) {
                            self.redefine(id, None, d, false);
                        }
                    }
                    // What another file would bring, or a renumbering, is not known here:
                    // everything after depends on it.
                    "include" | "include_next" | "import" | "line" => self.ambient |= d,
                    "pragma" => {
                        let words: Vec<&str> = rest.iter().filter_map(|t| t.ident()).map(|i| &**i).collect();
                        if words.first() == Some(&"once") {
                            self.ambient |= d;
                        }
                        if words.first() == Some(&"weak") {
                            self.weak_pragma(&rest[1..]);
                        }
                        if words.starts_with(&["STDC", "FP_CONTRACT"]) {
                            self.fp_dep |= d;
                        }
                        // (The layout of every structure after it may depend on it.)
                        if words.first() == Some(&PACK) {
                            self.ambient |= d;
                        }
                        self.function_options |= function_options(&words, optimize_operands(rest).as_deref());
                        self.aliasing_unread |= aliasing_unread(&words, optimize_operands(rest).as_deref());
                        if let Some(what) = options_pragma(rest) {
                            self.options_pragma_seen(what, d);
                        }
                    }
                    _ => {}
                }
            }
            _ if !active => {}
            "define" => {
                let (id, m) = Self::parse_define(loc, rest)?;
                let m = Rc::new(m);
                self.redefine(&id, Some(m.clone()), ctx, true);
                self.settled.insert(id.clone());
                self.macros.insert(id, m);
            }
            "undef" => {
                if let Some(id) = rest.first().and_then(|t| t.ident()) {
                    self.redefine(id, None, ctx, true);
                    self.macros.remove(id);
                    self.settled.insert(id.clone());
                }
            }
            "include" | "include_next" | "import" => {
                let mut toks = rest.to_vec();
                if !matches!(toks.first().map(|t| &t.tok), Some(Tok::Str(_)))
                    && !toks.first().is_some_and(|t| t.is_punct("<"))
                {
                    toks = self.run(toks.into(), false, None)?;
                }
                // (A header named by a macro whose definition depends on not_sure answers:
                // another reading may read another file.)
                let named = toks.iter().fold(0, |d, t| d | t.dep);
                self.ambient |= named;
                let (fname, angled) = match toks.first().map(|t| &t.tok) {
                    Some(Tok::Str(s)) => (String::from_utf8_lossy(s).into_owned(), false),
                    Some(Tok::Punct("<")) => {
                        let mut s = String::new();
                        for t in &toks[1..] {
                            if t.is_punct(">") {
                                break;
                            }
                            if t.space && !s.is_empty() {
                                s.push(' ');
                            }
                            s.push_str(&t.text());
                        }
                        (s, true)
                    }
                    _ => return err(loc, "bad #include"),
                };
                let inner = self.ctx(conds);
                let outer = std::mem::replace(&mut self.base_ctx, inner);
                let toks = self.include(&fname, angled, &*name == "include_next", cur, loc);
                self.base_ctx = outer;
                out.extend(toks?);
                let _ = input;
            }
            "pragma" => {
                if rest.first().and_then(|t| t.ident()).is_some_and(|i| &**i == "once")
                    && let Some(c) = cur
                {
                    self.once.push(c.to_path_buf());
                    if ctx != 0 {
                        *self.once_dep.entry(c.to_path_buf()).or_default() |= ctx;
                    }
                }
                let words: Vec<&str> = rest.iter().filter_map(|t| t.ident()).map(|i| &**i).collect();
                if words.first() == Some(&"weak") {
                    let names = self.weak_pragma(&rest[1..]);
                    if !names.is_empty() {
                        let t = Self::weak_token(loc, &rest[0], &names);
                        self.emit(out, t, conds, true);
                    }
                }
                if words == ["STDC", "FP_CONTRACT", "OFF"] {
                    self.fp_contract_off = true;
                    self.fp_dep |= ctx;
                }
                self.function_options |= function_options(&words, optimize_operands(rest).as_deref());
                self.aliasing_unread |= aliasing_unread(&words, optimize_operands(rest).as_deref());
                if words.first() == Some(&PACK) {
                    let t = self.pragma_pack(loc, &rest[0], &rest[1..], ctx)?;
                    self.emit(out, t, conds, true);
                }
                if let Some(what) = options_pragma(rest) {
                    let t = self.options_pragma(loc, &rest[0], what, ctx);
                    self.emit(out, t, conds, true);
                }
            }
            "error" => {
                let msg: Vec<String> = rest.iter().map(|t| t.text()).collect();
                if ctx != 0 {
                    // No compiler read the unit so: the binary would not exist.
                    self.infeasible = Some(ctx);
                }
                return err(loc, format!("#error {}", msg.join(" ")));
            }
            "line" => {
                self.ambient |= ctx;
                // Renumber the rest of the file (and rename it), as __LINE__ and __FILE__ see it.
                let toks = self.run(rest.to_vec().into(), false, None)?;
                let Some(n) = toks.first().and_then(|t| match &t.tok {
                    Tok::Num(s) => s.parse::<u32>().ok(),
                    _ => None,
                }) else {
                    return err(loc, "#line needs a line number");
                };
                let file = match toks.get(1).map(|t| &t.tok) {
                    Some(Tok::Str(s)) => {
                        self.files.push(PathBuf::from(String::from_utf8_lossy(s).into_owned()));
                        self.line_named.push(self.files.len() as u16 - 1);
                        Some(self.files.len() as u16 - 1)
                    }
                    _ => None,
                };
                let delta = n.wrapping_sub(loc.line + 1);
                for t in input.iter_mut().filter(|t| t.loc.file == loc.file) {
                    t.loc.line = t.loc.line.wrapping_add(delta);
                    if let Some(f) = file {
                        t.loc.file = f;
                    }
                }
            }
            "warning" | "ident" | "sccs" | "assert" | "unassert" => {}
            other => return err(loc, format!("unknown directive #{other}")),
        }
        Ok(())
    }

    /// `id` is not defined here, but whether the compiler would define it is not known: it
    /// is one of the [`COMPILER_MACROS`], the compiler is not identified, and nothing decided
    /// the name.
    /// Also one of the target's [`undecided`](super::target::Target::undecided) macros, which
    /// the build's options or its core decide where nothing records them, or whose value
    /// only the compiler knows.
    fn compiler_dependent(&self, id: &str) -> bool {
        ((self.queries.compiler == super::target::Compiler::Unknown && COMPILER_MACROS.contains(&id))
            || self.undecided.contains_key(id)
            || self.library_dependent(id))
            && !self.macros.contains_key(id)
            && !self.settled.contains(id)
    }

    /// Whether `id` is a name a real standard header might define where cverif read its own
    /// stand-in instead (the header was not found in the directories it was given): a name
    /// reserved for the implementation (`__NEWLIB__`, `__GLIBC__`, `_NEWLIB_VERSION`,
    /// `__STDC_LIB_EXT1__`...) that the compiler's predefined text does not decide.  Whether
    /// the real header defines it, and how, is not known: an `#if` that depends on it is
    /// not_sure, read both ways.  (With the real headers given, they say.)
    fn library_dependent(&self, id: &str) -> bool {
        let b = id.as_bytes();
        self.substituted
            && b.first() == Some(&b'_')
            && b.get(1).is_some_and(|c| *c == b'_' || c.is_ascii_uppercase())
            && !self.predefined_names.contains(id)
            && !COMPILER_MACROS.contains(&id)
    }

    /// A pragma that may change the stack protector of the functions declared after it
    /// (`what`, see [`options_pragma`]) is read, or is skipped here and read by another
    /// reading, under `ctx`: which protector every function declared from here on is built
    /// with may depend on what decides that (and whether with strict aliasing, where the
    /// pragma names it).  Only once the unit has an `optimize` that names the stack
    /// protector or strict aliasing: `push_options` and `pop_options` around anything else
    /// change nothing of what cverif reads.
    fn options_pragma_seen(&mut self, what: &str, ctx: Dep) {
        if !matches!(what, "push" | "pop" | "reset") {
            self.options_set = true;
        }
        self.options_pending |= ctx;
        if self.options_set {
            self.ambient |= std::mem::take(&mut self.options_pending);
        }
    }

    /// The token that stands for such a pragma in what the parser reads, made from `like`:
    /// [`PRAGMA_OPTIMIZE`] followed by `what`.
    fn options_pragma(&mut self, loc: Loc, like: &Token, what: &str, ctx: Dep) -> Token {
        self.options_pragma_seen(what, ctx);
        Token {
            tok: Tok::Ident(format!("{PRAGMA_OPTIMIZE}{what}").into()),
            loc,
            bol: false,
            ..like.clone()
        }
    }

    /// The token that stands for `#pragma pack` followed by `args` (or `_Pragma("pack...")`)
    /// in what the parser reads, made from `like`: an identifier no source can spell,
    /// [`PRAGMA_PACK`] followed by `set N`, `push ID N` or `pop ID` (`-` for an identifier or
    /// a number the pragma does not give, `set -` for `#pragma pack()`).
    ///
    /// Only the forms GCC and clang read alike are taken (measured, GCC 16.2 and clang 22
    /// for ARM): `()`, `(N)`, `(push)`, `(push, N)`, `(push, id)`, `(push, id, N)`, `(pop)`
    /// and `(pop, id)`, with N one of 0, 1, 2, 4, 8 and 16 written in decimal.  Any other is
    /// refused, because the two differ on it or drop it with a warning: `(pop, N)` (GCC
    /// drops it, clang pops and sets), `(push, N, id)`, tokens after the `)` (GCC obeys the
    /// pragma, clang drops it), and an operand that names a macro (clang expands it, GCC for
    /// ARM does not).
    ///
    /// The layout of every structure after the pragma may depend on it, so does everything
    /// after it on what decides that it is read (`ctx`).
    fn pragma_pack(&mut self, loc: Loc, like: &Token, args: &[Token], ctx: Dep) -> Res<Token> {
        self.ambient |= ctx | args.iter().fold(0, |d, t| d | t.dep);
        let spelled = || args.iter().map(Token::text).collect::<Vec<_>>().join(" ");
        if let Some(m) = args.iter().filter_map(|t| t.ident()).find(|a| self.operand_is_macro(a)) {
            return err(
                loc,
                format!(
                    "#pragma pack {}: {m} is a macro, which only some compilers expand here (not modelled)",
                    spelled()
                ),
            );
        }
        let refused = || {
            err(
                loc,
                format!(
                    "#pragma pack {}: not a form GCC and clang read alike (not modelled)",
                    spelled()
                ),
            )
        };
        let [open, inner @ .., close] = args else {
            return refused();
        };
        if !open.is_punct("(") || !close.is_punct(")") {
            return refused();
        }
        let number = |t: &Token| match &t.tok {
            Tok::Num(n) if matches!(&**n, "0" | "1" | "2" | "4" | "8" | "16") => Some(n.to_string()),
            _ => None,
        };
        // (The operands, which commas separate.)
        let mut operands = Vec::new();
        for (i, t) in inner.iter().enumerate() {
            if (i % 2 == 1) != t.is_punct(",") {
                return refused();
            }
            if i % 2 == 0 {
                operands.push(t);
            }
        }
        if inner.len() % 2 == 0 && !inner.is_empty() {
            return refused();
        }
        let word = |t: &Token| t.ident().map(|i| i.to_string());
        let action = operands.first().and_then(|t| word(t));
        let text = match (action.as_deref(), &operands[..]) {
            (_, []) => Some("set -".to_string()),
            (None, [n]) => number(n).map(|n| format!("set {n}")),
            (Some("push"), [_]) => Some("push - -".to_string()),
            (Some("push"), [_, x]) => {
                (number(x).map(|n| format!("push - {n}"))).or(word(x).map(|id| format!("push {id} -")))
            }
            (Some("push"), [_, id, n]) => word(id).zip(number(n)).map(|(id, n)| format!("push {id} {n}")),
            (Some("pop"), [_]) => Some("pop -".to_string()),
            (Some("pop"), [_, id]) => word(id).map(|id| format!("pop {id}")),
            _ => None,
        };
        let Some(text) = text else {
            return refused();
        };
        Ok(Token {
            tok: Tok::Ident(format!("{PRAGMA_PACK}{text}").into()),
            loc,
            bol: false,
            ..like.clone()
        })
    }

    /// Whether the operand `a` of a query (`__has_builtin(a)`) is a macro the compiler
    /// may expand there (GCC does, clang does not, but for `__has_attribute`).  Not one of
    /// cverif's own [`MODEL`] macros, which stand for the compiler's keywords and built-ins
    /// (the compiler has no such macro), and not a function-like macro: the operand is
    /// followed by `)`, not `(`, so the query asks of the name itself.
    fn operand_is_macro(&self, a: &str) -> bool {
        self.macros
            .get(a)
            .is_some_and(|m| !m.func && !self.model.get(a).is_some_and(|own| Rc::ptr_eq(m, own)))
    }

    /// An operand of `__has_feature` or `__has_extension` known to give zero.
    fn feature_off(&self, op: &str, name: &str) -> bool {
        // C11's _Static_assert may be available as an extension in an older C
        // dialect. That never enables the C++ feature queried by newlib (#214).
        if name == "cxx_static_assert" {
            return self.queries.has_defined(op) == Some(true);
        }
        // A sanitizer needs -fsanitize=, which the unit's recorded options
        // would show. One GCC lacks is off whatever its options, where the
        // unit's compiler is known or assumed (see c::unit_compiler).
        SANITIZER_FEATURES.contains(&name)
            && (self.queries.sanitize == Some(false)
                || (NOT_GCC_SANITIZERS.contains(&name)
                    && self.unit_gcc.is_some_and(|major| major <= GCC_SANITIZERS_KNOWN)))
    }

    /// The value of a feature query. An undecided answer is an atom
    /// of the unit (see [`Atoms`]).
    fn query_opaque(&mut self, which: &str, inner: &[Token], cur: Option<&Path>) -> Opaque {
        let text = |ts: &[Token]| ts.iter().map(Token::text).collect::<Vec<_>>().join(" ");
        let mut key = format!("{which}({})", text(inner));
        if matches!(which, "__has_include" | "__has_include_next" | "__has_embed") {
            let operand = match inner.first().map(|t| &t.tok) {
                Some(Tok::Str(s)) => Some((String::from_utf8_lossy(s).into_owned(), false)),
                Some(Tok::Punct("<")) => Some((
                    (inner[1..].iter())
                        .take_while(|t| !t.is_punct(">"))
                        .map(|t| t.text())
                        .collect::<String>(),
                    true,
                )),
                _ => None,
            };
            if let Some((name, angled)) = operand {
                let (o, c) = if angled { ('<', '>') } else { ('"', '"') };
                key = format!("{which}({o}{name}{c})");
                if which != "__has_embed" && self.has_include(&name, angled, which == "__has_include_next", cur) {
                    return Opaque {
                        text: key,
                        candidates: vec![Some(1)],
                        actual: Some(1),
                        dep: 0,
                        tokdep: inner.iter().fold(0, |d, t| d | t.dep),
                        native: None,
                    };
                }
            }
        } else if let [a] = inner
            && let Some(name) = a.ident()
        {
            if self.operand_is_macro(name) {
                // Which name the compiler asks of depends on the macro's definition here.
                let body = self.macros.get(name).map(|m| text(&m.body)).unwrap_or_default();
                key = format!("{which}({name}={body})");
            } else {
                let answer = match which {
                    "__has_builtin" if !self.settled.contains(which) && !self.mdep.contains_key(name) => {
                        self.queries.has_builtin(name)
                    }
                    "__has_feature" | "__has_extension" if self.feature_off(which, name) => Some(false),
                    _ => None,
                };
                if let Some(value) = answer.map(i64::from) {
                    // The operator can itself have been formed by token pasting.
                    self.compiler_consulted |= self.compiler_names.contains(which);
                    return Opaque {
                        text: key,
                        candidates: vec![Some(value)],
                        actual: Some(value),
                        dep: 0,
                        tokdep: a.dep,
                        native: None,
                    };
                }
            }
        }
        let (i, bit) = self.atoms.atom(&key);
        let present = self.atoms.value(i, self.flips);
        Opaque {
            text: key.clone(),
            candidates: vec![Some(0), None],
            actual: if present { None } else { Some(0) },
            dep: bit,
            tokdep: inner.iter().fold(0, |d, t| d | t.dep),
            native: Some(key),
        }
    }

    /// `defined(id)` in an `#if`: None where whether the compiler predefines `id` is not
    /// known (see `compiler_dependent`; the `#if` is then not_sure as a whole).  Whether the
    /// compiler has a query operator (`defined(__has_builtin)`), or `__FILE_NAME__`, is an
    /// atom of the unit unless established by the unit's compiler or standard.
    fn defined_opaque(&mut self, id: &Rc<str>) -> Option<Opaque> {
        let tainted = self.mdep.get(id).copied().unwrap_or(0);
        let text = format!("defined({id})");
        let defined = self.macros.contains_key(id);
        // (`__FILE_NAME__` where the compiler is known to predefine it: defined unless the
        // source or -U undefined it, which `settled` and `tainted` say, as for any macro.)
        let file_name = &**id == "__FILE_NAME__";
        let file_name_known = file_name && self.file_name_known && self.file_name_macro;
        let query = super::has::is_query(id);
        let builtin = self.queries.has_defined(id);
        if !defined && !self.settled.contains(id) && ((query && builtin.is_none()) || (file_name && !file_name_known)) {
            let (i, bit) = self.atoms.atom(&text);
            let v = self.atoms.value(i, self.flips);
            return Some(Opaque {
                text: text.clone(),
                candidates: vec![Some(0), Some(1)],
                actual: Some(v as i64),
                dep: bit | tainted,
                tokdep: 0,
                native: Some(text),
            });
        }
        if !defined && !query && self.compiler_dependent(id) {
            return None;
        }
        let d = defined
            || ((file_name_known || builtin == Some(true)) && !self.settled.contains(id))
            || matches!(
                &**id,
                "__COUNTER__" | "__FILE__" | "__LINE__" | "__BASE_FILE__" | "__INCLUDE_LEVEL__"
            );
        // (A user's fallback for a query operator, `#define __has_builtin(x) 0` under
        // `#ifndef __has_builtin`, is there where the compiler has no such operator.)
        let mut dep = tainted;
        if query && builtin.is_none() && tainted != 0 {
            dep |= self.atoms.atom(&text).1;
        }
        Some(Opaque {
            text,
            candidates: if dep != 0 {
                vec![Some(0), Some(1)]
            } else {
                vec![Some(d as i64)]
            },
            actual: Some(d as i64),
            dep,
            tokdep: 0,
            native: None,
        })
    }

    /// The values `name` (followed by the call's operands `inner` where `call`) may stand
    /// for in an `#if`, in any reading: (the values, the one here, what decides which).
    /// None unless it stands for a value in each: a number (`#define X 1`, `(0)`), a
    /// feature query, or a name that is one of these (`#define __has_extension
    /// __has_feature`).
    fn name_values(
        &mut self,
        name: &Rc<str>,
        inner: &[Token],
        call: bool,
        cur: Option<&Path>,
        depth: u32,
    ) -> Option<Values> {
        if depth > 4 {
            return None;
        }
        let states = self.mdefs.get(name).cloned().unwrap_or_default();
        let mut cands = Vec::new();
        let mut dep = self.mdep.get(name).copied().unwrap_or(0);
        for st in states {
            let (c, _, d, _) = self.state_values(name, st, inner, call, cur, depth)?;
            cands.extend(c);
            dep |= d;
        }
        let current = self.macros.get(name).cloned();
        let (c, actual, d, native) = self.state_values(name, current, inner, call, cur, depth)?;
        cands.extend(c);
        dep |= d;
        let mut uniq = Vec::new();
        for c in cands {
            if !uniq.contains(&c) {
                uniq.push(c);
            }
        }
        Some((uniq, actual, dep, native))
    }

    /// [`name_values`](Self::name_values) of one definition of `name` (None: undefined).
    fn state_values(
        &mut self,
        name: &Rc<str>,
        st: Option<Rc<Macro>>,
        inner: &[Token],
        call: bool,
        cur: Option<&Path>,
        depth: u32,
    ) -> Option<Values> {
        let Some(m) = st else {
            if call && super::has::is_query(name) {
                let q = self.query_opaque(name, inner, cur);
                return Some((q.candidates, q.actual, q.dep, q.native));
            }
            return (!call).then(|| (vec![Some(0)], Some(0), 0, None));
        };
        if m.func != call {
            return None;
        }
        let mut body = &m.body[..];
        while body.len() >= 3 && body[0].is_punct("(") && body[body.len() - 1].is_punct(")") {
            let mid = &body[1..body.len() - 1];
            let mut depth = 0i32;
            if mid.iter().any(|t| {
                depth += t.is_punct("(") as i32 - t.is_punct(")") as i32;
                depth < 0
            }) {
                break;
            }
            body = mid;
        }
        match body {
            [t] => match &t.tok {
                Tok::Num(s) => {
                    let (v, ..) = parse_int(s)?;
                    let v = v as i64;
                    Some((vec![Some(v)], Some(v), 0, None))
                }
                Tok::Ident(id) if !m.func && call => self.name_values(&id.clone(), inner, true, cur, depth + 1),
                _ => None,
            },
            _ => None,
        }
    }

    /// In an `#if`: the name `t` whose definition differs between the readings, if it stands
    /// for a value in each (see `name_values`), as the marker of that value (its call's
    /// operands taken from `input`).  None otherwise: it is expanded as it is defined here,
    /// and the `#if` depends on whatever its definition does.
    fn opaque(&mut self, t: &Token, input: &mut VecDeque<Token>) -> Option<Token> {
        let name = t.ident()?.clone();
        let call = input.front().is_some_and(|n| n.is_punct("("));
        let mut inner = Vec::new();
        let mut taken = 0;
        if call {
            let mut depth = 0usize;
            let mut close = None;
            for (k, p) in input.iter().enumerate() {
                if p.is_punct("(") {
                    depth += 1;
                } else if p.is_punct(")") {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(k);
                        break;
                    }
                }
            }
            let close = close?;
            inner = input.range(1..close).cloned().collect();
            taken = close + 1;
        }
        let cur = self.eval_cur.clone();
        let (candidates, actual, dep, native) = self.name_values(&name, &inner, call, cur.as_deref(), 0)?;
        // (Its definition at this point: a key that names this one only.)
        let serial = self.mdefs.get(&name).map_or(0, Vec::len);
        let args = if call {
            format!("({})", inner.iter().map(Token::text).collect::<Vec<_>>().join(" "))
        } else {
            String::new()
        };
        input.drain(..taken);
        let o = Opaque {
            text: format!("{name}@{serial}{args}"),
            candidates,
            actual,
            dep,
            tokdep: t.dep | inner.iter().fold(0, |d, t| d | t.dep),
            native,
        };
        Some(self.marker(t, o))
    }

    /// The token that stands for the value `o` in the `#if` being evaluated.
    fn marker(&mut self, t: &Token, o: Opaque) -> Token {
        let ops = self.opaques.get_or_insert_with(Vec::new);
        ops.push(o);
        Token {
            tok: Tok::Ident(format!("{MARK}{}", ops.len() - 1).into()),
            hide: None,
            literal: None,
            dep: 0,
            ..t.clone()
        }
    }

    /// The value of an `#if` or `#elif` (`#ifdef X` is `#if defined X`), and the not_sure
    /// answers it depends on.
    ///
    /// What only the compiler knows is never guessed.  The values that differ between the
    /// readings of the unit (feature queries, `defined(__has_builtin)`, macros defined
    /// differently by groups that depend on them: see `opaque`) are each tried with every
    /// value they may have: where the truth of the `#if` is the same for all, it depends on
    /// none of them; otherwise on those whose value changes it (exactly: one is counted if
    /// some values of the others make its own decide), and it is what this reading's values
    /// give.  Where that does not decide it (a predefined macro whose value only the compiler
    /// knows, see `compiler_dependent`; the value of a query compared with a number), the
    /// truth of the whole `#if` is an atom of the unit: both truths are read.  Either way the
    /// unit is read again under the other answers, and a function whose source differs is
    /// proved only if it is proved under each (see `verify::readings`).
    fn eval_if(&mut self, loc: Loc, toks: &[Token], cur: Option<&Path>) -> Res<(bool, Dep)> {
        let saved = self.opaques.replace(Vec::new());
        let saved_cur = std::mem::replace(&mut self.eval_cur, cur.map(Path::to_path_buf));
        let r = self.eval_if_inner(loc, toks, cur);
        self.opaques = saved;
        self.eval_cur = saved_cur;
        let r = r?;
        Ok(r)
    }

    fn eval_if_inner(&mut self, loc: Loc, toks: &[Token], cur: Option<&Path>) -> Res<(bool, Dep)> {
        // Replace defined(X) and the queries before expansion (their operands are not
        // expanded).
        let mut pre = Vec::new();
        let mut i = 0;
        let unknown = |t: &Token, what: String| Token {
            tok: Tok::Ident(format!("{UNKNOWN}{what}").into()),
            ..t.clone()
        };
        // The token after the `)` that closes the parenthesis at `open`.
        let close = |toks: &[Token], open: usize| {
            let mut depth = 0usize;
            for (k, p) in toks.iter().enumerate().skip(open) {
                if p.is_punct("(") {
                    depth += 1;
                } else if p.is_punct(")") {
                    depth -= 1;
                    if depth == 0 {
                        return k;
                    }
                }
            }
            toks.len()
        };
        while i < toks.len() {
            let t = &toks[i];
            if t.ident().is_some_and(|s| &**s == "defined") {
                let (id, n) = if toks.get(i + 1).is_some_and(|p| p.is_punct("(")) {
                    (toks.get(i + 2).and_then(|t| t.ident()), 4)
                } else {
                    (toks.get(i + 1).and_then(|t| t.ident()), 2)
                };
                let Some(id) = id.cloned() else {
                    return err(loc, "bad defined()");
                };
                let tok = match self.defined_opaque(&id) {
                    None => unknown(t, format!("defined({id})")),
                    Some(o) => self.marker(t, o),
                };
                pre.push(tok);
                i += n;
            } else if let Some(which) = t.ident().filter(|s| {
                super::has::is_query(s) && !self.macros.contains_key(&***s) && !self.mdep.contains_key(&***s)
            }) && toks.get(i + 1).is_some_and(|p| p.is_punct("("))
            {
                let end = close(toks, i + 1);
                let inner = toks.get(i + 2..end).unwrap_or(&[]).to_vec();
                let o = self.query_opaque(&which.clone(), &inner, cur);
                pre.push(self.marker(t, o));
                i = (end + 1).min(toks.len());
            } else {
                pre.push(t.clone());
                i += 1;
            }
        }
        let exp = self.run(pre.into(), false, None)?;
        // Queries a macro expansion produced (`#define HAS_X __has_builtin(x)`), and what is
        // left of the predefined macros only the compiler knows.
        let mut post = Vec::with_capacity(exp.len());
        let mut i = 0;
        while i < exp.len() {
            let t = &exp[i];
            if let Some(which) = t
                .ident()
                .filter(|s| super::has::is_query(s) && !self.macros.contains_key(&***s))
                && exp.get(i + 1).is_some_and(|p| p.is_punct("("))
            {
                let end = close(&exp, i + 1);
                let inner = exp.get(i + 2..end).unwrap_or(&[]).to_vec();
                let o = self.query_opaque(&which.clone(), &inner, cur);
                let mut m = self.marker(t, o);
                m.dep = t.dep;
                post.push(m);
                i = (end + 1).min(exp.len());
            } else if let Some(id) = t.ident().filter(|s| self.compiler_dependent(s)) {
                // (An identifier left after expansion is 0 if it is not a macro: whether
                // `__GNUC__` is one, or its value, is not known.)
                post.push(unknown(t, id.to_string()));
                i += 1;
            } else {
                post.push(t.clone());
                i += 1;
            }
        }
        let mut ops = self.opaques.take().unwrap_or_default();
        // A query's value that several not_sure answers decide together (`__has_extension(x)`:
        // newlib's fallback `__has_feature`, or the compiler's own, or 0; which one depends on
        // `defined(__has_extension)` and `defined(__has_feature)`), one of two values, is an
        // atom of its own: the readings give it each value, whatever those answers.  That is
        // more readings than the compiler could make, never fewer: wherever the value is the
        // same, the same `#if` reads the same.  (Only where its value here is a query's: what
        // this reading's own macros decide, `defined(GUARD)`, stays as they decide it.)
        for o in &mut ops {
            if let Some(q) = &o.native
                && o.candidates.len() == 2
                && o.dep.count_ones() > 1
            {
                o.candidates.sort_by_key(|c| c.map_or((1, 0), |v| (0, v)));
                let (k, bit) = self.atoms.atom(&o.text);
                o.actual = o.candidates[self.atoms.value(k, self.flips) as usize];
                // (Here its value is the query's: what decides that, its macros' definitions,
                // is the rest of what it depended on.)
                let (qi, qbit) = self.atoms.atom(q);
                let _ = qi;
                self.derived.entry(k).or_insert((q.clone(), o.dep & !qbit));
                o.dep = bit;
            }
            o.dep |= o.tokdep;
        }
        let tokdep = post.iter().fold(0, |d, t| d | t.dep);
        let signed_char = self.queries.flags.as_ref().is_some_and(|f| f.signed_char);
        let eval = |vals: &[Option<i64>]| -> Res<Option<bool>> {
            let mut e = IfEval {
                toks: &post,
                pos: 0,
                loc,
                uns: false,
                kind: Known::Value,
                signed_char,
                vals,
            };
            let v = e.ternary()?;
            if e.pos != post.len() {
                return err(loc, "junk at end of #if expression");
            }
            Ok(e.truth(v))
        };
        let actual_vals: Vec<Option<i64>> = ops.iter().map(|o| o.actual).collect();
        let actual = match eval(&actual_vals) {
            Ok(a) => a,
            Err(e) => {
                // (Malformed as read here, because of what depends on not_sure answers: no
                // compiler read it so.)
                let d = ops.iter().fold(tokdep, |d, o| d | o.dep);
                if d != 0 {
                    self.infeasible = Some(self.infeasible.unwrap_or(0) | d);
                }
                return Err(e);
            }
        };
        // Every combination of the values that differ between readings.
        let sizes: Vec<usize> = ops.iter().map(|o| o.candidates.len().max(1)).collect();
        let total = sizes
            .iter()
            .try_fold(1usize, |p, &n| p.checked_mul(n).filter(|&p| p <= 256));
        if let (Some(a), Some(total)) = (actual, total) {
            let digits = |mut c: usize| -> Vec<usize> {
                sizes
                    .iter()
                    .map(|&n| {
                        let d = c % n;
                        c /= n;
                        d
                    })
                    .collect()
            };
            let mut table: Vec<Option<bool>> = Vec::with_capacity(total);
            let mut decided = true;
            for c in 0..total {
                let ds = digits(c);
                let vals: Vec<Option<i64>> = (ops.iter().zip(&ds))
                    .map(|(o, &d)| o.candidates.get(d).copied().flatten())
                    .collect();
                match eval(&vals) {
                    Ok(Some(b)) => table.push(Some(b)),
                    Ok(None) => {
                        decided = false;
                        break;
                    }
                    // (No compiler reads an `#if` that is malformed so.)
                    Err(_) => table.push(None),
                }
            }
            if decided {
                let mut dep = tokdep;
                let mut stride = 1;
                for (k, &n) in sizes.iter().enumerate() {
                    let relevant = (0..total).any(|c| {
                        let dk = c / stride % n;
                        (0..n).any(|j| {
                            let c2 = c - dk * stride + j * stride;
                            matches!((table[c], table[c2]), (Some(x), Some(y)) if x != y)
                        })
                    });
                    if relevant {
                        dep |= ops[k].dep;
                    }
                    stride *= n;
                }
                return Ok((a, dep));
            }
        }
        // Not decided by the values that differ between readings: the truth of the whole
        // `#if` is not_sure.
        let text: Vec<String> = (post.iter())
            .map(|t| match t.ident() {
                Some(s) if s.starts_with(MARK) => {
                    let k: usize = s[MARK.len()..].parse().unwrap_or(0);
                    ops.get(k).map_or_else(|| s.to_string(), |o| o.text.clone())
                }
                Some(s) if s.starts_with(UNKNOWN) => s[UNKNOWN.len()..].to_string(),
                _ => t.text(),
            })
            .collect();
        let (k, bit) = self.atoms.atom(&format!("#if {}", text.join(" ")));
        let v = self.atoms.value(k, self.flips);
        // (What would decide it, for the results: see `hints`.)
        for t in &post {
            let Some(id) = t.ident().and_then(|s| s.strip_prefix(UNKNOWN)) else {
                continue;
            };
            let id = id
                .strip_prefix("defined(")
                .and_then(|s| s.strip_suffix(')'))
                .unwrap_or(id);
            let hint = if let Some(why) = self.undecided.get(id) {
                why.to_string()
            } else if self.queries.compiler == super::target::Compiler::Unknown && COMPILER_MACROS.contains(&id) {
                "the image does not identify the compiler: name it with --compiler".to_string()
            } else if self.library_dependent(id) {
                format!(
                    "cverif read its own <{}> in place of the toolchain's, not found in the \
                     include directories given: which names reserved for the implementation \
                     the real one defines is not known; give the toolchain's include \
                     directories with -I (or -isystem in the compilation database)",
                    self.stand_ins.first().copied().unwrap_or("?")
                )
            } else {
                continue;
            };
            self.add_hint(hint, bit);
        }
        Ok((v, ops.iter().fold(bit | tokdep, |d, o| d | o.dep)))
    }
}

/// Markers in an `#if` expression: not identifiers a source can spell.  `MARK<k>` is the
/// `k`th value that differs between readings (see `Opaque`); `UNKNOWN<text>` a predefined
/// macro (or `defined` of one) whose definition only the compiler knows.
const MARK: &str = "#m";
const UNKNOWN: &str = "#unknown:";

/// What is known of a value in an `#if` expression.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Known {
    /// Its value is the one computed.
    Value,
    /// It is nonzero (the value computed is not its value).
    NonZero,
    /// Nothing.
    Unknown,
}

struct IfEval<'a> {
    toks: &'a [Token],
    pos: usize,
    loc: Loc,
    /// The value last computed has an unsigned type (`#if` arithmetic is in intmax_t or
    /// uintmax_t, by the usual conversions).
    uns: bool,
    /// What is known of the value last computed: a query cverif cannot answer makes it
    /// unknown, unless the operators around it make its value irrelevant (`1 || X`).
    kind: Known,
    /// Plain `char` is signed (`-fsigned-char`): a character constant such as `'\xff'` is
    /// negative.
    signed_char: bool,
    /// The values of the markers (`MARK<k>`): a number, or some nonzero value (None).
    vals: &'a [Option<i64>],
}

impl IfEval<'_> {
    fn peek(&self, p: &str) -> bool {
        self.toks.get(self.pos).is_some_and(|t| t.is_punct(p))
    }

    fn eat(&mut self, p: &str) -> bool {
        if self.peek(p) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    /// Is the value `v` last computed (with `self.kind`) known to be nonzero, known to be
    /// zero, or neither?
    fn truth(&self, v: i64) -> Option<bool> {
        match self.kind {
            Known::Value => Some(v != 0),
            Known::NonZero => Some(true),
            Known::Unknown => None,
        }
    }

    /// The operands of a condition nest as deep as the source writes them, one call inside
    /// the other: an error where the stack of the thread is nearly used up (as in the
    /// parser, see `parse::Parser::nested`).
    fn nested(&self) -> Res<()> {
        if crate::stack::low() {
            return err(self.loc, super::parse::NESTED_TOO_DEEP);
        }
        Ok(())
    }

    fn ternary(&mut self) -> Res<i64> {
        self.nested()?;
        let c = self.binary(0)?;
        if self.eat("?") {
            let ct = self.truth(c);
            let a = self.ternary()?;
            let (au, ak) = (self.uns, self.kind);
            if !self.eat(":") {
                return err(self.loc, "expected ':' in #if");
            }
            let b = self.ternary()?;
            self.uns |= au;
            self.kind = match ct {
                Some(true) => ak,
                Some(false) => self.kind,
                None => Known::Unknown,
            };
            return Ok(if ct == Some(true) { a } else { b });
        }
        Ok(c)
    }

    fn binary(&mut self, min: u8) -> Res<i64> {
        const OPS: &[(&str, u8)] = &[
            ("||", 1),
            ("&&", 2),
            ("|", 3),
            ("^", 4),
            ("&", 5),
            ("==", 6),
            ("!=", 6),
            ("<=", 7),
            (">=", 7),
            ("<", 7),
            (">", 7),
            ("<<", 8),
            (">>", 8),
            ("+", 9),
            ("-", 9),
            ("*", 10),
            ("/", 10),
            ("%", 10),
        ];
        let mut l = self.unary()?;
        let mut lu = self.uns;
        loop {
            let Some(&(op, prec)) = OPS.iter().find(|(o, p)| *p >= min && self.peek(o)) else {
                self.uns = lu;
                return Ok(l);
            };
            let (lt, lk) = (self.truth(l), self.kind);
            self.pos += 1;
            let r = self.binary(prec + 1)?;
            let (rt, rk) = (self.truth(r), self.kind);
            // `X || 1` and `X && 0` are known whatever X is; any other operator needs both
            // values.
            match op {
                "||" | "&&" => {
                    let or = op == "||";
                    let v = if lt == Some(or) || rt == Some(or) {
                        Some(or)
                    } else if let (Some(_), Some(_)) = (lt, rt) {
                        Some(!or)
                    } else {
                        None
                    };
                    self.kind = if v.is_some() { Known::Value } else { Known::Unknown };
                    l = v.unwrap_or(false) as i64;
                    lu = false;
                    continue;
                }
                _ if lk != Known::Value || rk != Known::Value => {
                    self.kind = Known::Unknown;
                    l = 0;
                    lu = false;
                    continue;
                }
                _ => {}
            }
            let u = lu || self.uns;
            let (ul, ur) = (l as u64, r as u64);
            let res_u = match op {
                "==" | "!=" | "<=" | ">=" | "<" | ">" => false,
                "<<" | ">>" => lu,
                _ => u,
            };
            l = match op {
                "<=" if u => (ul <= ur) as i64,
                ">=" if u => (ul >= ur) as i64,
                "<" if u => (ul < ur) as i64,
                ">" if u => (ul > ur) as i64,
                ">>" if lu => ul.wrapping_shr(r as u32) as i64,
                "/" if u && r != 0 => (ul / ur) as i64,
                "%" if u && r != 0 => (ul % ur) as i64,
                "|" => l | r,
                "^" => l ^ r,
                "&" => l & r,
                "==" => (l == r) as i64,
                "!=" => (l != r) as i64,
                "<=" => (l <= r) as i64,
                ">=" => (l >= r) as i64,
                "<" => (l < r) as i64,
                ">" => (l > r) as i64,
                "<<" => l.wrapping_shl(r as u32),
                ">>" => l.wrapping_shr(r as u32),
                "+" => l.wrapping_add(r),
                "-" => l.wrapping_sub(r),
                "*" => l.wrapping_mul(r),
                "/" | "%" => {
                    if r == 0 {
                        return err(self.loc, "division by zero in #if");
                    }
                    if op == "/" {
                        l.wrapping_div(r)
                    } else {
                        l.wrapping_rem(r)
                    }
                }
                _ => unreachable!(),
            };
            self.kind = Known::Value;
            lu = res_u;
        }
    }

    fn unary(&mut self) -> Res<i64> {
        self.nested()?;
        if self.eat("!") {
            let v = self.unary()?;
            self.uns = false;
            let t = self.truth(v);
            self.kind = if t.is_some() { Known::Value } else { Known::Unknown };
            return Ok((t == Some(false)) as i64);
        }
        if self.eat("-") {
            // (The negation of a nonzero value is nonzero.)
            return Ok(self.unary()?.wrapping_neg());
        }
        if self.eat("+") {
            return self.unary();
        }
        if self.eat("~") {
            let v = !self.unary()?;
            if self.kind != Known::Value {
                self.kind = Known::Unknown;
            }
            return Ok(v);
        }
        if self.eat("(") {
            let v = self.ternary()?;
            if !self.eat(")") {
                return err(self.loc, "expected ')' in #if");
            }
            return Ok(v);
        }
        let Some(t) = self.toks.get(self.pos) else {
            return err(self.loc, "expression expected in #if");
        };
        self.pos += 1;
        self.kind = Known::Value;
        match &t.tok {
            Tok::Num(s) => match parse_int(s) {
                Some((v, u, _)) => {
                    self.uns = u || v > i64::MAX as u64;
                    Ok(v as i64)
                }
                None => err(self.loc, format!("bad number in #if: {s}")),
            },
            Tok::Char(c) => {
                self.uns = false;
                Ok(*c as i64)
            }
            // (In `#if` a character constant is unsigned where its type is: plain `char`
            // where it is unsigned, `wchar_t`, `char16_t` and `char32_t`.  GCC and clang
            // both have `-'a' < 0` false there on ARM, and true with -fsigned-char.)
            Tok::PlainChar(c) => {
                self.uns = !self.signed_char;
                Ok(if self.signed_char { *c as i8 as i64 } else { *c as i64 })
            }
            Tok::WChar(c, _) => {
                self.uns = true;
                Ok(*c as i64)
            }
            Tok::Ident(s) => {
                self.uns = false;
                if let Some(k) = s.strip_prefix(MARK) {
                    match self.vals.get(k.parse::<usize>().unwrap_or(usize::MAX)) {
                        Some(Some(v)) => Ok(*v),
                        Some(None) => {
                            self.kind = Known::NonZero;
                            Ok(1)
                        }
                        None => {
                            self.kind = Known::Unknown;
                            Ok(0)
                        }
                    }
                } else if s.starts_with(UNKNOWN) {
                    self.kind = Known::Unknown;
                    Ok(0)
                } else {
                    Ok(0)
                }
            }
            _ => err(self.loc, "bad token in #if"),
        }
    }
}

/// Parse an integer literal: (value, has unsigned suffix or needs unsigned, number of `l` suffixes).
/// Returns None for floating-point literals and malformed numbers.
pub fn parse_int(s: &str) -> Option<(u64, bool, u8)> {
    let lower = s.to_ascii_lowercase();
    let (digits, radix) = if let Some(r) = lower.strip_prefix("0x") {
        (r, 16)
    } else if let Some(r) = lower.strip_prefix("0b") {
        (r, 2)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (&lower[1..], 8)
    } else {
        (&lower[..], 10)
    };
    let end = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
    let (num, suffix) = digits.split_at(end);
    let (unsigned, longs) = match suffix {
        "" => (false, 0),
        "u" => (true, 0),
        "l" => (false, 1),
        "ul" | "lu" => (true, 1),
        "ll" => (false, 2),
        "ull" | "llu" => (true, 2),
        _ => return None,
    };
    let v = if num.is_empty() {
        if radix == 8 { 0 } else { return None }
    } else {
        u64::from_str_radix(num, radix).ok()?
    };
    Some((v, unsigned, longs))
}

/// The tokens of a preprocessed unit, held in runs that are shared with every other stream
/// of the same [`TokPool`] that has the same run.
///
/// The units of a firmware image include the same device headers (tens of thousands of
/// lines of register definitions each), and a unit read under another answer only the
/// compiler knows (see `c::readings`) differs from its first reading in a few lines: held
/// as one vector each, the token streams of a run are most of its memory.  A run is a
/// stretch of tokens of one file (and of one block of lines of it); two streams share one
/// only where every token of it is the same in both, field by field, the macros that may
/// not expand in it and the not_sure answers it depends on included.  Nothing is shared
/// because of where it comes from: a header that expands otherwise in another unit has
/// other tokens there.  The file of a run's tokens is kept beside the run (units number
/// their files each in its own order), so [`Toks::to_vec`] gives back exactly the tokens
/// stored.
#[derive(Clone, Debug, Default)]
pub(crate) struct Toks {
    runs: Vec<(u16, Rc<Run>)>,
    len: usize,
}

/// Lines per run: tokens of one file whose lines are in one block of this many are one run.
const RUN_LINES: u32 = 32;

/// The runs of the token streams stored in it (see [`Toks`]), by a hash of their tokens.
#[derive(Default)]
pub(crate) struct TokPool {
    runs: std::sync::Mutex<HashMap<u64, Vec<Rc<Run>>>>,
}

/// After preprocessing, a run usually has no macro marks or literal
/// spellings left, and all its tokens depend on the same answers.
/// Keep that mask once. A mixed run keeps the full tokens.
#[derive(Debug)]
enum Run {
    Uniform(Dep, Box<[Plain]>),
    Full(Box<[Token]>),
}

#[derive(Debug)]
struct Plain {
    tok: Tok,
    line: u32,
    bol: bool,
    space: bool,
}

impl Run {
    fn matches(&self, run: &[Token]) -> bool {
        match self {
            Self::Full(ts) => ts.len() == run.len() && ts.iter().zip(run).all(|(a, b)| same_token(a, b)),
            Self::Uniform(dep, ts) => {
                ts.len() == run.len()
                    && ts.iter().zip(run).all(|(a, b)| {
                        b.dep == *dep
                            && b.hide.is_none()
                            && b.literal.is_none()
                            && a.tok == b.tok
                            && a.line == b.loc.line
                            && a.bol == b.bol
                            && a.space == b.space
                    })
            }
        }
    }

    fn take(it: &mut std::vec::IntoIter<Token>, count: usize) -> Self {
        let run = &it.as_slice()[..count];
        let dep = run[0].dep;
        if run
            .iter()
            .all(|t| t.dep == dep && t.hide.is_none() && t.literal.is_none())
        {
            let ts = it
                .take(count)
                .map(|t| Plain {
                    tok: t.tok,
                    line: t.loc.line,
                    bol: t.bol,
                    space: t.space,
                })
                .collect();
            Self::Uniform(dep, ts)
        } else {
            Self::Full(it.take(count).collect())
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Uniform(_, ts) => ts.len(),
            Self::Full(ts) => ts.len(),
        }
    }
}

/// Whether two tokens are the same in everything (their file aside, which a run keeps for
/// all of its tokens).
fn same_token(a: &Token, b: &Token) -> bool {
    // (Every field: one added later must be compared here.)
    let Token {
        tok,
        loc,
        bol,
        space,
        hide,
        literal,
        dep,
    } = a;
    *tok == b.tok
        && loc.line == b.loc.line
        && *bol == b.bol
        && *space == b.space
        && *hide == b.hide
        && *literal == b.literal
        && *dep == b.dep
}

fn hash_token(h: &mut crate::fxhash::FxHasher, t: &Token) {
    use std::hash::Hasher;
    match &t.tok {
        Tok::Ident(s) => {
            h.write_u8(0);
            h.write(s.as_bytes());
        }
        Tok::Num(s) => {
            h.write_u8(1);
            h.write(s.as_bytes());
        }
        Tok::Str(b) => {
            h.write_u8(2);
            h.write(b);
        }
        Tok::WStr(b, n) => {
            h.write_u8(3 + n);
            h.write(b);
        }
        Tok::Char(c) => h.write_u32(*c),
        Tok::Punct(p) => {
            h.write_u8(4);
            h.write(p.as_bytes());
        }
        Tok::Other(s) => {
            h.write_u8(5);
            h.write(s.as_bytes());
        }
        Tok::Eof => h.write_u8(6),
        Tok::PlainChar(c) => h.write_u16(0x700 | u16::from(*c)),
        Tok::WChar(c, prefix) => {
            h.write_u8(8);
            h.write_u8(*prefix);
            h.write_u32(*c);
        }
        Tok::UStr(b) => {
            h.write_u8(9);
            h.write(b);
        }
        Tok::U8Str(b) => {
            h.write_u8(10);
            h.write(b);
        }
    }
    if let Some(raw) = &t.literal {
        h.write(raw.as_bytes());
    }
    h.write_u32(t.loc.line);
    h.write_u8(u8::from(t.bol) | u8::from(t.space) << 1 | u8::from(t.hide.is_some()) << 2);
    h.write_u64(t.dep as u64 ^ (t.dep >> 64) as u64);
}

impl TokPool {
    /// After the last reading, each surviving stream owns its runs.
    /// Free the lookup table and the runs of discarded readings.
    pub(super) fn clear(&self) {
        *self.runs.lock().unwrap_or_else(|e| e.into_inner()) = HashMap::new();
    }

    /// `toks`, in runs shared with the streams stored before that have the same ones.
    pub(crate) fn store(&self, mut toks: Vec<Token>) -> Toks {
        use std::hash::Hasher;
        let len = toks.len();
        let block = |t: &Token| (t.loc.file, t.loc.line / RUN_LINES);
        // Hash before locking. Keep the boundaries in the original buffer:
        // splitting a large generated unit into temporary vectors can cost
        // another copy of the entire unit, even for runs already in the pool.
        let mut made = Vec::new();
        for run in toks.chunk_by_mut(|a, b| block(a) == block(b)) {
            let file = run[0].loc.file;
            let mut h = crate::fxhash::FxHasher::default();
            for t in run.iter_mut() {
                t.loc.file = 0;
                hash_token(&mut h, t);
            }
            made.push((file, h.finish(), run.len()));
        }
        let mut it = toks.into_iter();
        let mut table = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let mut runs = Vec::with_capacity(made.len());
        for (file, hash, count) in made {
            let run = &it.as_slice()[..count];
            let known = table.entry(hash).or_default();
            let shared = match known.iter().find(|k| k.matches(run)) {
                Some(k) => {
                    it.nth(count - 1);
                    k.clone()
                }
                None => {
                    let k = Rc::new(Run::take(&mut it, count));
                    known.push(k.clone());
                    k
                }
            };
            runs.push((file, shared));
        }
        Toks { runs, len }
    }
}

impl Toks {
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Borrow just what comparing declarations needs.
    pub(super) fn contents(&self) -> impl Iterator<Item = (&Tok, Dep)> {
        self.runs.iter().flat_map(|(_, run)| {
            (0..run.len()).map(|i| match &**run {
                Run::Uniform(dep, ts) => (&ts[i].tok, *dep),
                Run::Full(ts) => (&ts[i].tok, ts[i].dep),
            })
        })
    }

    /// The tokens, as they were stored.
    pub(crate) fn iter(&self) -> impl Iterator<Item = Token> + '_ {
        self.runs.iter().flat_map(|(file, run)| {
            (0..run.len()).map(move |i| match &**run {
                Run::Uniform(dep, ts) => {
                    let t = &ts[i];
                    Token {
                        tok: t.tok.clone(),
                        loc: Loc {
                            file: *file,
                            line: t.line,
                        },
                        bol: t.bol,
                        space: t.space,
                        hide: None,
                        literal: None,
                        dep: *dep,
                    }
                }
                Run::Full(ts) => {
                    let mut t = ts[i].clone();
                    t.loc.file = *file;
                    t
                }
            })
        })
    }

    pub(crate) fn to_vec(&self) -> Vec<Token> {
        let mut v = Vec::with_capacity(self.len);
        v.extend(self.iter());
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Some lines of two files (the second from line 100), as the preprocessor gives them.
    fn stream(files: [u16; 2]) -> Vec<Token> {
        let mut toks = tokenize(
            "typedef struct { int a : 3; } reg_t;\n#define X 1\nint f(void);\n",
            files[0],
        )
        .unwrap();
        let mut more = tokenize(
            "static inline int g(reg_t *r) { return r->a + 'x' + \"s\"[0]; }\n",
            files[1],
        )
        .unwrap();
        for t in &mut more {
            t.loc.line += 100;
        }
        toks.extend(more);
        toks
    }

    fn same_streams(a: &[Token], b: &[Token]) -> bool {
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(x, y)| same_token(x, y) && x.loc.file == y.loc.file)
    }

    #[test]
    fn only_a_single_guarded_group_can_be_skipped() {
        let guarded = |text| header_guard(&tokenize(text, 3).unwrap()).is_some();
        assert!(guarded(
            "/* before */\n%:ifndef H\n#define H\n#if 1\n#else\n#endif\n#endif // end"
        ));
        for text in [
            "#ifndef H\nx\n#else\ny\n#endif",
            "#ifndef H\nx\n#elif 1\ny\n#endif",
            "#ifndef H\nx\n#endif\n#if 1\ny\n#endif",
            "#ifndef H\n#if 1\nx\n#endif",
            "#ifndef H\nx\n#endif\ny",
            "x\n#ifndef H\ny\n#endif",
            "#ifndef H\nx #endif",
            "#ifndef H\n#if 0\n#endif\n%:else\ny\n#endif",
        ] {
            assert!(!guarded(text), "{text}");
        }
    }

    #[test]
    fn repeated_headers_match_full_scans_including_dependencies() {
        let path = Path::new("panel.h");
        let src = format!(
            "#ifndef PANEL_H\n#define PANEL_H\n#if 1\nint field = __COUNTER__;\n#endif\n\
             int choice = TOOLCHAIN_GUESS;\n{}\n#endif\n",
            "int line = __LINE__;\n".repeat(256)
        );
        let mut fast = Preprocessor::new(vec![], "", &[]).unwrap();
        let mut full = Preprocessor::new(vec![], "", &[]).unwrap();
        let compare = |fast: &mut Preprocessor, full: &mut Preprocessor, text: &str, shortened| {
            let a = fast.load_bytes(path, text.as_bytes().to_vec()).unwrap();
            let b = full.load_text(path.into(), text).unwrap();
            assert_eq!(a.len() == 5, shortened);
            if !shortened {
                assert!(same_streams(&a, &b));
            }
            let a = fast.sub_run(a, Some(path.into()), Loc::default()).unwrap();
            let b = full.sub_run(b, Some(path.into()), Loc::default()).unwrap();
            assert!(same_streams(&a, &b));
            assert_eq!(fast.files, full.files);
            assert_eq!(fast.counter, full.counter);
            assert_eq!(fast.compiler_consulted, full.compiler_consulted);
            assert_eq!(fast.name_dep, full.name_dep);
            assert_eq!(fast.unit_dep(), full.unit_dep());
        };
        compare(&mut fast, &mut full, &src, false);
        compare(&mut fast, &mut full, &src, true);
        // Same path and byte count, different file.
        compare(&mut fast, &mut full, &src.replace("PANEL_H", "OTHER_H"), false);
        compare(&mut fast, &mut full, "#undef PANEL_H\n", false);
        compare(&mut fast, &mut full, &src, false);
        for pp in [&mut fast, &mut full] {
            pp.set_compiler_names(vec!["TOOLCHAIN_GUESS".into()]);
        }
        compare(&mut fast, &mut full, &src, false);
        assert!(fast.compiler_consulted);
        compare(&mut fast, &mut full, &src, true);
        // A definition that differs between readings makes even the skipped text
        // relevant. It may declare names that a later token depends on.
        for pp in [&mut fast, &mut full] {
            pp.mdep.insert("PANEL_H".into(), 1);
        }
        compare(&mut fast, &mut full, &src, false);
        assert!(fast.name_dep.contains_key("field"));
    }

    #[test]
    fn repeated_spellings_preserve_token_locations_and_exact_text() {
        let tokens = tokenize(&"pixel 0xff 0XFF 255\n".repeat(512), 7).unwrap();
        assert_eq!(tokens.len(), 4 * 512);
        for (line, row) in tokens.chunks(4).enumerate() {
            assert_eq!(
                row.iter().map(Token::text).collect::<Vec<_>>(),
                ["pixel", "0xff", "0XFF", "255"]
            );
            for (first, token) in tokens.iter().zip(row) {
                assert_eq!(
                    token.loc,
                    Loc {
                        file: 7,
                        line: line as u32 + 1
                    }
                );
                match (&first.tok, &token.tok) {
                    (Tok::Ident(a), Tok::Ident(b)) | (Tok::Num(a), Tok::Num(b)) => assert!(Rc::ptr_eq(a, b)),
                    _ => panic!("unexpected token"),
                }
            }
        }
    }

    /// A stored stream reads back as it was, files included, and two streams share the
    /// runs where every token is the same, whatever number each gives the file.
    #[test]
    fn stored_tokens_read_back_and_equal_runs_are_shared() {
        let pool = TokPool::default();
        let (a, b) = (stream([0, 1]), stream([3, 7]));
        let (sa, sb) = (pool.store(a.clone()), pool.store(b.clone()));
        assert!(same_streams(&sa.to_vec(), &a));
        assert!(same_streams(&sb.to_vec(), &b));
        assert_eq!(sa.runs.len(), 2);
        for (x, y) in sa.runs.iter().zip(&sb.runs) {
            assert!(Rc::ptr_eq(&x.1, &y.1), "the same tokens are held once");
        }
        assert_eq!((sb.runs[0].0, sb.runs[1].0), (3, 7));
    }

    /// The dependency hash folds both halves of the mask together.
    /// Even when hashes coincide, keep every bit in both representations.
    #[test]
    fn shared_masks_and_mixed_runs_keep_exact_dependencies() {
        let pool = TokPool::default();
        let store = |d: Dep, mixed: bool| {
            let mut toks = tokenize("unsigned x;", 17).unwrap();
            for t in &mut toks {
                t.dep = d;
            }
            if mixed {
                toks[1].dep = DEP_MANY;
            }
            let stored = pool.store(toks.clone());
            assert!(same_streams(&stored.to_vec(), &toks));
            assert!(stored.contents().eq(toks.iter().map(|t| (&t.tok, t.dep))));
            stored
        };
        let low = store(1, false);
        let high = store(1 << 64, false);
        let mixed = store(1, true);
        assert!(matches!(&*low.runs[0].1, Run::Uniform(1, _)));
        assert!(matches!(&*mixed.runs[0].1, Run::Full(_)));
        assert!(!Rc::ptr_eq(&low.runs[0].1, &high.runs[0].1));
        assert!(Rc::ptr_eq(&low.runs[0].1, &store(1, false).runs[0].1));
    }

    #[test]
    fn new_and_shared_runs_consume_exactly_their_own_tokens() {
        let pool = TokPool::default();
        assert!(pool.store(Vec::new()).to_vec().is_empty());
        let first = pool.store(stream([0, 1]));
        let mut mixed = stream([8, 9]);
        mixed.extend(tokenize("x", 10).unwrap());
        mixed.extend(stream([11, 12]));
        let stored = pool.store(mixed.clone());
        assert_eq!(stored.len(), mixed.len());
        assert!(same_streams(&stored.to_vec(), &mixed));
        assert_eq!(stored.runs.len(), 5);
        for i in [0, 1] {
            assert!(Rc::ptr_eq(&first.runs[i].1, &stored.runs[i + 3].1));
        }
    }

    /// A token that differs in anything (what may not expand in it, what it depends on,
    /// its spacing, its text) is not shared, and neither is the rest of its run; the runs
    /// around it are.
    #[test]
    fn a_run_with_any_difference_is_not_shared() {
        let base = stream([0, 1]);
        let last = base.len() - 2;
        let changes: [&dyn Fn(&mut Token); 5] = [
            &|t| t.paint(),
            &|t| t.dep = 2,
            &|t| t.space = !t.space,
            &|t| t.bol = !t.bol,
            &|t| t.tok = Tok::Ident("other".into()),
        ];
        for change in changes {
            let pool = TokPool::default();
            let first = pool.store(base.clone());
            let mut other = base.clone();
            change(&mut other[last]);
            let stored = pool.store(other.clone());
            assert!(same_streams(&stored.to_vec(), &other));
            assert!(same_streams(&first.to_vec(), &base));
            assert!(Rc::ptr_eq(&first.runs[0].1, &stored.runs[0].1));
            assert!(!Rc::ptr_eq(&first.runs[1].1, &stored.runs[1].1));
        }
        // (Another line is another token: `__LINE__`, and what a message or a coverage
        // record says.)
        let pool = TokPool::default();
        let first = pool.store(base.clone());
        let mut moved = base.clone();
        moved[last].loc.line += 1;
        let stored = pool.store(moved.clone());
        assert!(same_streams(&stored.to_vec(), &moved));
        assert!(!Rc::ptr_eq(&first.runs[1].1, &stored.runs[1].1));
    }
}
