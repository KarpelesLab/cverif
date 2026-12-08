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
    /// `Char` is any other character constant, wide or of several characters, whose value does
    /// not (`'\xff\xff'` is 65535 either way).
    PlainChar(u8),
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub loc: Loc,
    /// First token on its line.
    pub bol: bool,
    /// Preceded by whitespace.
    pub space: bool,
    /// Macros that must not be expanded again in this token.
    hide: Option<Rc<Vec<Rc<str>>>>,
}

impl Token {
    fn hidden(&self, name: &str) -> bool {
        self.hide.as_ref().is_some_and(|h| h.iter().any(|n| &**n == name))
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

    pub fn text(&self) -> String {
        match &self.tok {
            Tok::Ident(s) => s.to_string(),
            Tok::Num(s) => s.to_string(),
            Tok::Str(b) => {
                let mut s = String::from("\"");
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
            Tok::Char(c) => format!("{c}"),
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
            Tok::Num(src[start..i].into())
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
                    } else {
                        (read_escape(b, &mut i), false)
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
            if q == b'"' && unit == 1 {
                Tok::Str(bytes.into())
            } else if q == b'"' {
                let enc: Vec<u8> = chars
                    .iter()
                    .flat_map(|v| v.to_le_bytes().into_iter().take(unit as usize))
                    .collect();
                Tok::WStr(enc.into(), unit)
            } else if unit > 1 {
                Tok::Char(chars.first().copied().unwrap_or(0))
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
            Tok::Ident(src[start..i].into())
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
        out.push(Token {
            tok,
            loc,
            bol,
            space,
            hide: None,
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

pub struct Preprocessor {
    pub files: Vec<PathBuf>,
    macros: HashMap<Rc<str>, Rc<Macro>>,
    include_dirs: Vec<PathBuf>,
    once: Vec<PathBuf>,
    /// `#pragma STDC FP_CONTRACT OFF` was met (see `FpContract`).
    pub fp_contract_off: bool,
    depth: u32,
    counter: u32,
    /// The main source file, for `__BASE_FILE__`.
    base_file: Option<String>,
    /// `__FILE_NAME__` is predefined (GCC 12 and later, clang 9 and later).
    file_name_macro: bool,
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
    /// Names a `#define` or `#undef` has decided (in the predefined text, by `-D` or `-U`,
    /// or in the source): of these it is known whether they are defined, whatever the
    /// compiler (see [`COMPILER_MACROS`]).
    settled: std::collections::HashSet<Rc<str>>,
    /// The include directories are all the compiler had: a header `__has_include` does
    /// not find in them does not exist (see [`Preprocessor::set_include_paths_complete`]).
    include_paths_complete: bool,
    /// Predefined macros whose definition is not known, with what would decide it (see
    /// [`Preprocessor::set_target_queries`]).
    undecided: HashMap<&'static str, &'static str>,
    /// The definitions of cverif's [`MODEL`] macros: a name still defined so is no macro of
    /// the compiler's.
    model: HashMap<Rc<str>, Rc<Macro>>,
    /// The reading of the unit: answers to queries whose answer cverif does not know, as
    /// (operator, name, answer) (see `Preprocessor::query_token`).
    reading: Vec<(String, String, super::has::Answer)>,
    /// The queries whose answer cverif does not know that an `#if` depended on, read as 0
    /// here: (operator, name).  The unit is read again with each other answer.
    split: Vec<(String, String)>,
    /// The `#if` being evaluated depended on a query of `split` or of `reading`.
    split_if: bool,
    /// The `#if` groups whose branch depended on such a query, as (file, line of the first
    /// such `#if` or `#elif`, line of the `#endif`; `u32::MAX` where it is in another file):
    /// what differs between the readings of the unit is in them.
    regions: Vec<(u16, u32, u32)>,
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
const COMPILER_MACROS: &[&str] = &[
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
    /// Where an `#if` or `#elif` of the chain depended on a query whose answer cverif does
    /// not know (see `Preprocessor::regions`).
    split: Option<Loc>,
}

const BUILTIN_HEADERS: &[(&str, &str)] = &[
    (
        "stdint.h",
        "typedef signed char int8_t; typedef unsigned char uint8_t; typedef short int16_t; typedef unsigned short uint16_t;\n\
         typedef __INT32_TYPE__ int32_t; typedef __UINT32_TYPE__ uint32_t; typedef long long int64_t; typedef unsigned long long uint64_t;\n\
         typedef int intptr_t; typedef unsigned int uintptr_t; typedef long long intmax_t; typedef unsigned long long uintmax_t;\n\
         typedef signed char int_least8_t; typedef unsigned char uint_least8_t; typedef short int_least16_t; typedef unsigned short uint_least16_t;\n\
         typedef __INT_LEAST32_TYPE__ int_least32_t; typedef __UINT_LEAST32_TYPE__ uint_least32_t; typedef long long int_least64_t; typedef unsigned long long uint_least64_t;\n\
         typedef int int_fast8_t; typedef unsigned int uint_fast8_t; typedef int int_fast16_t; typedef unsigned int uint_fast16_t;\n\
         typedef int int_fast32_t; typedef unsigned int uint_fast32_t; typedef long long int_fast64_t; typedef unsigned long long uint_fast64_t;\n\
         #define INT8_MIN (-128)\n#define INT8_MAX 127\n#define UINT8_MAX 255\n#define INT16_MIN (-32768)\n#define INT16_MAX 32767\n#define UINT16_MAX 65535\n\
         #define INT32_MIN (-2147483647-1)\n#define INT32_MAX 2147483647\n#define UINT32_MAX 4294967295U\n\
         #define INT64_MIN (-9223372036854775807LL-1)\n#define INT64_MAX 9223372036854775807LL\n#define UINT64_MAX 18446744073709551615ULL\n\
         #define INTPTR_MIN INT32_MIN\n#define INTPTR_MAX INT32_MAX\n#define UINTPTR_MAX UINT32_MAX\n#define SIZE_MAX UINT32_MAX\n\
         #define INTMAX_MAX INT64_MAX\n#define INTMAX_MIN INT64_MIN\n#define UINTMAX_MAX UINT64_MAX\n\
         #define INT8_C(x) x\n#define UINT8_C(x) x\n#define INT16_C(x) x\n#define UINT16_C(x) x\n#define INT32_C(x) x\n#define UINT32_C(x) x##U\n\
         #define INT64_C(x) x##LL\n#define UINT64_C(x) x##ULL\n",
    ),
    (
        "stddef.h",
        "typedef unsigned int size_t; typedef int ptrdiff_t; typedef unsigned int wchar_t;\n\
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
         #define atomic_is_lock_free(p) (sizeof(*(p)) <= 4)\n\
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
#define __INT32_TYPE__ int\n#define __UINT32_TYPE__ unsigned int\n#define __cverif__ 1\n";

/// cverif's own model of keywords and built-ins as macros (`__inline__`, `__const__`,
/// `__builtin_add_overflow(a, b, r)`...): the compilers have these as keywords or built-ins,
/// not as macros, so a query (`__has_builtin(__builtin_add_overflow)`,
/// `__has_attribute(__const__)`) asks of the name itself, not of what these macros expand to
/// (see `Preprocessor::model`).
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
_Static_assert(sizeof(__cv_a) <= 4 && sizeof(__cv_b) <= 4 && sizeof(*__cv_r) <= 4, \"64-bit overflow built-ins are not modelled\"); \
wide __cv_t = (wide)(long long)__cv_a op (wide)(long long)__cv_b; *__cv_r = (typeof(*__cv_r))__cv_t; \
(wide)(long long)*__cv_r != __cv_t; })\n";

impl Preprocessor {
    /// `defines` holds `-D` and `-U` options in command-line order; a `None` value undefines.
    /// `target` is preprocessor text with the predefined macros of the compiler and target.
    pub fn new(include_dirs: Vec<PathBuf>, target: &str, defines: &[(String, Option<String>)]) -> Res<Preprocessor> {
        let mut pp = Preprocessor {
            files: Vec::new(),
            macros: HashMap::new(),
            include_dirs,
            once: Vec::new(),
            fp_contract_off: false,
            depth: 0,
            counter: 0,
            base_file: None,
            file_name_macro: true,
            work_dir: None,
            quote_dirs: Vec::new(),
            names: FileNames::default(),
            line_named: Vec::new(),
            queries: super::target::Target::default(),
            settled: Default::default(),
            include_paths_complete: false,
            undecided: HashMap::new(),
            model: HashMap::new(),
            reading: Vec::new(),
            split: Vec::new(),
            split_if: false,
            regions: Vec::new(),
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
        pp.settled.clear();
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

    /// Answer `__has_builtin(x)`, `__has_attribute(x)`, `defined(__has_feature)` and the
    /// like as the compiler of `target` does (see `c::has`); by default as an unidentified
    /// compiler, which has none of them and whose queries are refused.
    ///
    /// Also take the target's [`undecided`](super::target::Target::undecided) macros, those
    /// whose definition the image does not tell (the build's options not recorded): `target`
    /// is the one whose `predefines` this preprocessor was made with.
    pub fn set_target_queries(&mut self, target: &super::target::Target) {
        self.queries = target.clone();
        self.undecided = target.undecided().into_iter().collect();
    }

    /// Read the unit with these answers to queries whose answer cverif does not know, as
    /// (operator, name, answer): one of the readings of the unit (see `query_token`).
    pub(crate) fn set_reading(&mut self, reading: Vec<(String, String, super::has::Answer)>) {
        self.reading = reading;
    }

    /// The queries whose answer cverif does not know that an `#if` of the unit depended on
    /// and that the reading does not answer (read as 0), as (operator, name).
    pub(crate) fn split_queries(&self) -> &[(String, String)] {
        &self.split
    }

    /// The `#if` groups whose branch depended on a query whose answer cverif does not know,
    /// as (file, first line, last line): see `regions`.
    pub(crate) fn split_regions(&self) -> &[(u16, u32, u32)] {
        &self.regions
    }

    /// The include directories are all the compiler searched (its own system directories
    /// among them): `__has_include(<x>)` of a header not found in them is 0.  By default it
    /// is not known (a build's include path holds directories nobody told cverif of), and an
    /// `#if` whose value depends on such a query is refused.
    pub fn set_include_paths_complete(&mut self, on: bool) {
        self.include_paths_complete = on;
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
        out.extend(self.run(toks.into(), true, Some(path.to_path_buf()))?);
        let loc = out.last().map(|t| t.loc).unwrap_or_default();
        out.push(Token {
            tok: Tok::Eof,
            loc,
            bol: true,
            space: false,
            hide: None,
        });
        Ok(out)
    }

    /// Like [`Preprocessor::preprocess_file`], for text that is not in a file (`name` is what
    /// messages call it).
    pub fn preprocess_text(&mut self, name: &Path, src: &str) -> Res<Vec<Token>> {
        self.base_file = Some(name.display().to_string());
        let toks = self.load_text(name.to_path_buf(), src)?;
        let mut out = self.run(toks.into(), true, Some(name.to_path_buf()))?;
        let loc = out.last().map(|t| t.loc).unwrap_or_default();
        out.push(Token {
            tok: Tok::Eof,
            loc,
            bol: true,
            space: false,
            hide: None,
        });
        Ok(out)
    }

    fn load(&mut self, path: &Path, loc: Loc) -> Res<Vec<Token>> {
        let src = match std::fs::read(self.real(path)) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) => return err(loc, format!("cannot read {}: {e}", path.display())),
        };
        self.load_text(path.to_path_buf(), &src)
    }

    fn load_text(&mut self, path: PathBuf, src: &str) -> Res<Vec<Token>> {
        let id = self.files.len() as u16;
        self.files.push(path);
        // A UTF-8 byte-order mark at the very start of a file (and only there) is not part of
        // its text: GCC, clang and the usual preprocessors skip it.
        let src = src.strip_prefix('\u{feff}').unwrap_or(src);
        tokenize(src, id)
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

    fn has_include(&self, name: &str, angled: bool, next: bool, cur: Option<&Path>) -> bool {
        self.include_candidates(name, angled, next, cur)
            .iter()
            .any(|c| self.real(c).is_file())
            || BUILTIN_HEADERS.iter().any(|(n, _)| *n == name)
    }

    fn include(&mut self, name: &str, angled: bool, next: bool, cur: Option<&Path>, loc: Loc) -> Res<Vec<Token>> {
        for c in self.include_candidates(name, angled, next, cur) {
            if self.real(&c).is_file() {
                if self.once.contains(&c) {
                    return Ok(Vec::new());
                }
                let toks = self.load(&c, loc)?;
                return self.sub_run(toks, Some(c), loc);
            }
        }
        if let Some((_, text)) = BUILTIN_HEADERS.iter().find(|(n, _)| *n == name) {
            let p = PathBuf::from(format!("<builtin>/{name}"));
            if self.once.contains(&p) {
                return Ok(Vec::new());
            }
            self.once.push(p.clone());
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

    /// Expand macros in `input`; with `directives`, also process preprocessor directives.
    fn run(&mut self, mut input: VecDeque<Token>, directives: bool, cur: Option<PathBuf>) -> Res<Vec<Token>> {
        let mut out = Vec::new();
        let mut conds: Vec<Cond> = Vec::new();
        while let Some(t) = input.pop_front() {
            let active = conds.last().is_none_or(|c| c.active);
            if directives && t.bol && t.is_punct("#") && t.hide.is_none() {
                let mut line = Vec::new();
                while input.front().is_some_and(|n| !n.bol) {
                    line.push(input.pop_front().unwrap());
                }
                self.directive(t.loc, line, &mut conds, &mut input, &mut out, cur.as_deref())?;
                continue;
            }
            if !active {
                continue;
            }
            if let Tok::Ident(name) = &t.tok {
                if &**name == "__LINE__" {
                    out.push(Token {
                        tok: Tok::Num(t.loc.line.to_string().into()),
                        ..t
                    });
                    continue;
                }
                if &**name == "__COUNTER__" {
                    self.counter += 1;
                    out.push(Token {
                        tok: Tok::Num((self.counter - 1).to_string().into()),
                        ..t
                    });
                    continue;
                }
                if &**name == "_Pragma" && input.front().is_some_and(|n| n.is_punct("(")) {
                    // `_Pragma("...")`: like the directive, nothing here depends on it.
                    while let Some(n) = input.pop_front() {
                        if n.is_punct(")") {
                            break;
                        }
                    }
                    continue;
                }
                // The file names: of the file the token is in (as `#line` names it), its last
                // component, and of the main source file.
                let file = match &**name {
                    "__FILE__" => Some(self.spelled(t.loc.file)),
                    "__FILE_NAME__" if self.file_name_macro && !self.macros.contains_key(name) => {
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
                    out.push(Token {
                        tok: Tok::Str(f.as_bytes().into()),
                        ..t
                    });
                    continue;
                }
                if &**name == "__INCLUDE_LEVEL__" && !self.macros.contains_key(name) {
                    out.push(Token {
                        tok: Tok::Num(self.depth.to_string().into()),
                        ..t
                    });
                    continue;
                }
                if !t.hidden(name)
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
            }
            out.push(t);
        }
        if !conds.is_empty() {
            return err(out.last().map(|t| t.loc).unwrap_or_default(), "unterminated #if");
        }
        Ok(out)
    }

    /// Returns false if `t` names a function-like macro not followed by `(`.  `conds`: the
    /// conditional directives open where the call is (None where directives are not
    /// processed), which those between its arguments continue.
    fn expand_macro(
        &mut self,
        t: &Token,
        name: Rc<str>,
        m: &Macro,
        input: &mut VecDeque<Token>,
        conds: Option<&mut Vec<Cond>>,
        cur: Option<&Path>,
    ) -> Res<bool> {
        let mut hide: Vec<Rc<str>> = t.hide.as_ref().map(|h| (**h).clone()).unwrap_or_default();
        hide.push(name.clone());
        let mut body: Vec<Token>;
        if !m.func {
            body = m.body.clone();
        } else {
            if !input.front().is_some_and(|n| n.is_punct("(")) {
                return Ok(false);
            }
            input.pop_front();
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
                let Some(a) = input.pop_front() else {
                    return err(t.loc, format!("unterminated call to macro {name}"));
                };
                if a.bol && a.is_punct("#") && a.hide.is_none() {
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
            if m.params.is_empty() && !m.variadic && args.len() == 1 && args[0].is_empty() {
                args.clear();
            }
            let nparams = m.params.len() + m.variadic as usize;
            if args.len() < nparams {
                args.resize(nparams, Vec::new());
            }
            if args.len() != nparams {
                return err(
                    t.loc,
                    format!("macro {name} expects {nparams} arguments, got {}", args.len()),
                );
            }
            let param_index = |tk: &Token| -> Option<usize> {
                let id = tk.ident()?;
                if m.variadic && (&**id == "__VA_ARGS__" || m.va_name.as_ref() == Some(id)) {
                    return Some(m.params.len());
                }
                m.params.iter().position(|p| p == id)
            };
            // `__VA_OPT__(tokens)` stands for its tokens when variable arguments are present.
            let mut mb = std::borrow::Cow::Borrowed(&m.body);
            if m.variadic && m.body.iter().any(|b| b.ident().is_some_and(|i| &**i == "__VA_OPT__")) {
                let present = !args[m.params.len()].is_empty();
                let mut nb = Vec::new();
                let mut k = 0;
                while k < m.body.len() {
                    let b = &m.body[k];
                    if b.ident().is_some_and(|i| &**i == "__VA_OPT__")
                        && m.body.get(k + 1).is_some_and(|n| n.is_punct("("))
                    {
                        let mut depth = 0;
                        let mut j = k + 2;
                        let n0 = nb.len();
                        while j < m.body.len() {
                            let c = &m.body[j];
                            if c.is_punct("(") {
                                depth += 1;
                            } else if c.is_punct(")") {
                                if depth == 0 {
                                    break;
                                }
                                depth -= 1;
                            }
                            if present {
                                nb.push(c.clone());
                            }
                            j += 1;
                        }
                        if nb.len() == n0 {
                            nb.push(Token {
                                tok: Tok::Ident("".into()),
                                loc: t.loc,
                                bol: false,
                                space: false,
                                hide: None,
                            });
                        }
                        k = j + 1;
                    } else {
                        nb.push(b.clone());
                        k += 1;
                    }
                }
                mb = std::borrow::Cow::Owned(nb);
            }
            let mbody: &[Token] = &mb;
            body = Vec::new();
            let mut i = 0;
            while i < mbody.len() {
                let bt = &mbody[i];
                // GNU `, ## __VA_ARGS__`: the comma disappears along with empty variable arguments.
                if m.variadic
                    && bt.is_punct(",")
                    && mbody.get(i + 1).is_some_and(|n| n.is_punct("##"))
                    && mbody.get(i + 2).and_then(&param_index) == Some(m.params.len())
                {
                    if !args[m.params.len()].is_empty() {
                        body.push(bt.clone());
                        body.extend(self.run(args[m.params.len()].clone().into(), false, None)?);
                    }
                    i += 3;
                    continue;
                }
                if bt.is_punct("#")
                    && let Some(pi) = mbody.get(i + 1).and_then(&param_index)
                {
                    let mut s = String::new();
                    for (k, a) in args[pi].iter().enumerate() {
                        if k > 0 && a.space {
                            s.push(' ');
                        }
                        s.push_str(&a.text());
                    }
                    body.push(Token {
                        tok: Tok::Str(s.as_bytes().into()),
                        loc: t.loc,
                        bol: false,
                        space: bt.space,
                        hide: None,
                    });
                    i += 2;
                    continue;
                }
                let pasting =
                    mbody.get(i + 1).is_some_and(|n| n.is_punct("##")) || (i > 0 && mbody[i - 1].is_punct("##"));
                if let Some(pi) = param_index(bt) {
                    let mut arg = if pasting {
                        args[pi].clone()
                    } else {
                        self.run(args[pi].clone().into(), false, None)?
                    };
                    if let Some(f) = arg.first_mut() {
                        f.space = bt.space;
                        f.bol = false;
                    } else if pasting {
                        // Empty argument next to ##: use a placemarker (empty identifier).
                        arg.push(Token {
                            tok: Tok::Ident("".into()),
                            loc: t.loc,
                            bol: false,
                            space: false,
                            hide: None,
                        });
                    }
                    body.extend(arg);
                } else {
                    body.push(bt.clone());
                }
                i += 1;
            }
        }
        // Token pasting.
        if body.iter().any(|b| b.is_punct("##")) {
            let mut pasted: Vec<Token> = Vec::new();
            let mut i = 0;
            while i < body.len() {
                if body[i].is_punct("##") && !pasted.is_empty() && i + 1 < body.len() {
                    let l = pasted.pop().unwrap();
                    let r = &body[i + 1];
                    let text = format!("{}{}", l.text(), r.text());
                    if text.is_empty() {
                        pasted.push(l);
                    } else {
                        let mut toks = tokenize(&text, t.loc.file)?;
                        for (k, tk) in toks.iter_mut().enumerate() {
                            tk.loc = t.loc;
                            tk.bol = false;
                            tk.space = k == 0 && l.space;
                        }
                        pasted.extend(toks);
                    }
                    i += 2;
                } else {
                    pasted.push(body[i].clone());
                    i += 1;
                }
            }
            body = pasted;
        }
        body.retain(|b| !matches!(&b.tok, Tok::Ident(s) if s.is_empty()));
        let hide = Rc::new(hide);
        for (k, b) in body.iter_mut().enumerate().rev() {
            let mut h = (*hide).clone();
            if let Some(old) = &b.hide {
                for o in old.iter() {
                    if !h.contains(o) {
                        h.push(o.clone());
                    }
                }
            }
            b.hide = Some(Rc::new(h));
            b.loc = t.loc;
            b.bol = false;
            if k == 0 {
                b.space = t.space;
            }
        }
        for b in body.into_iter().rev() {
            input.push_front(b);
        }
        Ok(true)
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
        match &*name {
            "if" | "ifdef" | "ifndef" => {
                let v = if !active {
                    false
                } else if &*name == "if" {
                    self.eval_if(loc, rest, cur)?
                } else {
                    let Some(id) = rest.first().and_then(|t| t.ident()) else {
                        return err(loc, "macro name expected");
                    };
                    let Some(d) = self.is_defined(id) else {
                        return err(loc, format!("cverif does not know whether {}", self.why_undecided(id)));
                    };
                    d == (&*name == "ifdef")
                };
                let split = std::mem::take(&mut self.split_if).then_some(loc);
                conds.push(Cond {
                    taken: v,
                    active: v,
                    parent: active,
                    split,
                });
            }
            "elif" => {
                let Some(c) = conds.last() else {
                    return err(loc, "#elif without #if");
                };
                let (taken, parent) = (c.taken, c.parent);
                let v = parent && !taken && self.eval_if(loc, rest, cur)?;
                let split = std::mem::take(&mut self.split_if);
                let c = conds.last_mut().unwrap();
                c.active = v;
                c.taken |= v;
                if split && c.split.is_none() {
                    c.split = Some(loc);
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
                let Some(c) = conds.pop() else {
                    return err(loc, "#endif without #if");
                };
                if let Some(at) = c.split {
                    let end = if at.file == loc.file { loc.line } else { u32::MAX };
                    self.regions.push((at.file, at.line, end));
                }
            }
            _ if !active => {}
            "define" => {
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
                self.settled.insert(id.clone());
                self.macros.insert(id, Rc::new(m));
            }
            "undef" => {
                if let Some(id) = rest.first().and_then(|t| t.ident()) {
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
                let toks = self.include(&fname, angled, &*name == "include_next", cur, loc)?;
                out.extend(toks);
                let _ = input;
            }
            "pragma" => {
                if rest.first().and_then(|t| t.ident()).is_some_and(|i| &**i == "once")
                    && let Some(c) = cur
                {
                    self.once.push(c.to_path_buf());
                }
                let words: Vec<&str> = rest.iter().filter_map(|t| t.ident()).map(|i| &**i).collect();
                if words == ["STDC", "FP_CONTRACT", "OFF"] {
                    self.fp_contract_off = true;
                }
            }
            "error" => {
                let msg: Vec<String> = rest.iter().map(|t| t.text()).collect();
                return err(loc, format!("#error {}", msg.join(" ")));
            }
            "line" => {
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

    /// Whether `id` is defined: None for a query operator of which cverif does not know
    /// whether the compiler has it.
    fn is_defined(&self, id: &str) -> Option<bool> {
        if self.macros.contains_key(id) {
            return Some(true);
        }
        if super::has::is_query(id) {
            return self.queries.has_defined(id);
        }
        if self.compiler_dependent(id) {
            return None;
        }
        Some(
            matches!(
                id,
                "__COUNTER__" | "__FILE__" | "__LINE__" | "__BASE_FILE__" | "__INCLUDE_LEVEL__"
            ) || (id == "__FILE_NAME__" && self.file_name_macro),
        )
    }

    /// `id` is not defined here, but whether the compiler would define it is not known: it
    /// is one of the [`COMPILER_MACROS`], the compiler is not identified, and nothing decided
    /// the name.
    /// Also one of the target's [`undecided`](super::target::Target::undecided) macros, which
    /// the build's options or its core decide where nothing records them.
    fn compiler_dependent(&self, id: &str) -> bool {
        ((self.queries.compiler == super::target::Compiler::Unknown && COMPILER_MACROS.contains(&id))
            || self.undecided.contains_key(id))
            && !self.macros.contains_key(id)
            && !self.settled.contains(id)
    }

    /// Why whether `id` is defined is not known (to complete "cverif does not know whether").
    fn why_undecided(&self, id: &str) -> String {
        if self.queries.compiler == super::target::Compiler::Unknown
            && (super::has::is_query(id) || (COMPILER_MACROS.contains(&id) && self.compiler_dependent(id)))
        {
            return format!(
                "the compiler defines {id}: the image does not identify the compiler (name it with \
                 --compiler gcc-X.Y.Z or clang-X.Y.Z, or decide {id} with -D or -U)"
            );
        }
        if let Some(why) = self.undecided.get(id).filter(|_| self.compiler_dependent(id)) {
            return format!("the compiler defines {id} (or with which value): {why}; or decide {id} with -D or -U");
        }
        format!("the compiler defines {id}")
    }

    /// Could a macro expansion have made the identifier `a` out of another one?  Some
    /// macro's replacement list has it other than as the operand of `which` (in
    /// `#define HAS_X __has_builtin(__builtin_x)` it was written so).
    fn may_expand_to(&self, a: &str, which: &str) -> bool {
        self.macros.values().any(|m| {
            m.body.iter().enumerate().any(|(k, t)| {
                t.ident().is_some_and(|s| &**s == a)
                    && !(k >= 2
                        && m.body[k - 1].is_punct("(")
                        && m.body[k - 2].ident().is_some_and(|s| &**s == which)
                        && m.body.get(k + 1).is_some_and(|p| p.is_punct(")")))
            })
        })
    }

    /// Whether the operand `a` of a query (`__has_builtin(a)`) is a macro the compiler
    /// would expand there.  Not one of cverif's own [`MODEL`] macros, which stand for the
    /// compiler's keywords and built-ins (the compiler has no such macro), and not a
    /// function-like macro: the operand is followed by `)`, not `(`, so neither GCC (which
    /// expands the operand) nor clang (which does not) expands it, and the query asks of
    /// the name itself.
    fn operand_is_macro(&self, a: &str) -> bool {
        self.macros
            .get(a)
            .is_some_and(|m| !m.func && !self.model.get(a).is_some_and(|own| Rc::ptr_eq(m, own)))
    }

    /// The token that stands for the query `which(inner)` (`__has_builtin(x)`...) at `t`:
    /// a number, or a marker for a nonzero value (`NONZERO`) or for one cverif does not know
    /// (`UNKNOWN`, the reason pushed on `whys`; the `#if` is refused if its value depends
    /// on it).  `expanded`: the query came out of a macro expansion, so its operand has been
    /// macro-expanded, as GCC expands it and clang does not (but for `__has_attribute`).
    ///
    /// A query whose answer alone is not known (a name the tables do not have, a release not
    /// checked, an option not recorded: see `Target::has_query_or_split`) is not guessed
    /// either: the unit is read under each answer (absent, 0; present), and a function is
    /// proved only where it is proved under every reading (see `verify::readings`).  Here it
    /// gives the answer of the reading, or (one the reading does not answer) the marker
    /// `ASSUMED0`, read as 0 where the value of the `#if` depends on it; either is pushed
    /// on `split`.
    fn query_token(
        &self,
        which: &str,
        inner: &[Token],
        expanded: bool,
        t: &Token,
        whys: &mut Vec<String>,
        split: &mut Vec<(String, String, bool)>,
    ) -> Token {
        let arg = match inner {
            [a] => a.ident().map(|s| &**s),
            _ => None,
        };
        let mut assumable = false;
        let answer = if arg.is_some_and(|a| self.operand_is_macro(a)) {
            // GCC expands the operand, clang (but for `__has_attribute`) does not.
            super::has::Answer::Unknown(format!("{which}({}): the operand is a macro", arg.unwrap_or_default()))
        } else if expanded
            && which != "__has_attribute"
            && !matches!(self.queries.compiler, super::target::Compiler::Gcc(..))
            && arg.is_none_or(|a| self.may_expand_to(a, which))
        {
            super::has::Answer::Unknown(format!(
                "{which}({}) from a macro expansion, whose operand may be one clang does not expand",
                arg.unwrap_or("...")
            ))
        } else {
            let (answer, may) = self.queries.has_query_or_split(which, arg);
            assumable = may;
            answer
        };
        let name = arg.unwrap_or_default();
        let given = (self.reading.iter())
            .find(|g| g.0 == which && g.1 == name)
            .map(|g| g.2.clone());
        let tok = match (answer, given) {
            (super::has::Answer::Unknown(_), Some(given)) if assumable => {
                split.push((which.to_string(), name.to_string(), true));
                match given {
                    super::has::Answer::Value(v) => Tok::Num(v.to_string().into()),
                    super::has::Answer::NonZero => Tok::Ident(NONZERO.into()),
                    super::has::Answer::Unknown(_) => Tok::Ident(UNKNOWN.into()),
                }
            }
            (super::has::Answer::Value(v), _) => Tok::Num(v.to_string().into()),
            (super::has::Answer::NonZero, _) => Tok::Ident(NONZERO.into()),
            (super::has::Answer::Unknown(_), None) if assumable => {
                split.push((which.to_string(), name.to_string(), false));
                Tok::Ident(ASSUMED0.into())
            }
            (super::has::Answer::Unknown(why), _) => {
                whys.push(why);
                Tok::Ident(UNKNOWN.into())
            }
        };
        Token { tok, ..t.clone() }
    }

    fn eval_if(&mut self, loc: Loc, toks: &[Token], cur: Option<&Path>) -> Res<bool> {
        // Replace defined(X) before expansion.
        let mut pre = Vec::new();
        let mut whys = Vec::new();
        let mut split = Vec::new();
        let mut i = 0;
        let num = |v: bool, t: &Token| Token {
            tok: Tok::Num(if v { "1" } else { "0" }.into()),
            ..t.clone()
        };
        let unknown = |t: &Token| Token {
            tok: Tok::Ident(UNKNOWN.into()),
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
                let Some(id) = id else {
                    return err(loc, "bad defined()");
                };
                pre.push(match self.is_defined(id) {
                    Some(d) => num(d, t),
                    None => {
                        whys.push(format!(
                            "defined({id}): cverif does not know whether {}",
                            self.why_undecided(id)
                        ));
                        unknown(t)
                    }
                });
                i += n;
            } else if let Some(which) = t
                .ident()
                .filter(|s| matches!(&***s, "__has_include" | "__has_include_next"))
                && !self.macros.contains_key(&**which)
                && toks.get(i + 1).is_some_and(|p| p.is_punct("("))
            {
                let end = toks[i..]
                    .iter()
                    .position(|p| p.is_punct(")"))
                    .map_or(toks.len(), |e| i + e);
                let inner = &toks[i + 2..end];
                let (fname, angled) = match inner.first().map(|t| &t.tok) {
                    Some(Tok::Str(s)) => (String::from_utf8_lossy(s).into_owned(), false),
                    Some(Tok::Punct("<")) => (
                        inner[1..]
                            .iter()
                            .take_while(|t| !t.is_punct(">"))
                            .map(|t| t.text())
                            .collect::<String>(),
                        true,
                    ),
                    _ => return err(loc, "bad __has_include"),
                };
                // A header found is one the compiler finds too (it is read from there when
                // included).  One not found may be in a directory of the compiler's that
                // cverif was not given (the toolchain's own, a -I of the build): that it does
                // not exist is known only where the include paths are declared complete, and
                // otherwise the #if is refused unless its value does not depend on it.
                if self.has_include(&fname, angled, &**which == "__has_include_next", cur) {
                    pre.push(num(true, t));
                } else if self.include_paths_complete {
                    pre.push(num(false, t));
                } else {
                    let (o, c) = if angled { ('<', '>') } else { ('"', '"') };
                    whys.push(format!(
                        "{which}({o}{fname}{c}): not found in cverif's include directories, which may not be all \
                         the compiler's: add the directory that holds it (-I), or give --include-paths-complete \
                         if they are all the compiler's and it has no such header"
                    ));
                    pre.push(unknown(t));
                }
                i = (end + 1).min(toks.len());
            } else if let Some(which) = t
                .ident()
                .filter(|s| super::has::is_query(s) && !self.macros.contains_key(&***s))
                && toks.get(i + 1).is_some_and(|p| p.is_punct("("))
            {
                // `__has_builtin(x)`, `__has_attribute(x)`...: as the compiler answers.
                let end = close(toks, i + 1);
                let inner = toks.get(i + 2..end).unwrap_or(&[]);
                pre.push(self.query_token(which, inner, false, t, &mut whys, &mut split));
                i = (end + 1).min(toks.len());
            } else {
                pre.push(t.clone());
                i += 1;
            }
        }
        let exp = self.run(pre.into(), false, None)?;
        // Queries a macro expansion produced (`#define HAS_X __has_builtin(x)`).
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
                let inner = exp.get(i + 2..end).unwrap_or(&[]);
                let q = if matches!(&**which, "__has_include" | "__has_include_next") {
                    whys.push(format!("{which} from a macro expansion"));
                    unknown(t)
                } else {
                    self.query_token(which, inner, true, t, &mut whys, &mut split)
                };
                post.push(q);
                i = (end + 1).min(exp.len());
            } else if let Some(id) = t.ident().filter(|s| self.compiler_dependent(s)) {
                // (An identifier left after expansion is 0 if it is not a macro: whether
                // `__GNUC__` is one is not known.)
                whys.push(format!("{id}: cverif does not know whether {}", self.why_undecided(id)));
                post.push(unknown(t));
                i += 1;
            } else {
                post.push(t.clone());
                i += 1;
            }
        }
        let signed_char = self.queries.flags.as_ref().is_some_and(|f| f.signed_char);
        let eval = |assume0: bool| -> Res<(i64, Known)> {
            let mut e = IfEval {
                toks: &post,
                pos: 0,
                loc,
                uns: false,
                kind: Known::Value,
                signed_char,
                assume0,
            };
            let v = e.ternary()?;
            if e.pos != post.len() {
                return err(loc, "junk at end of #if expression");
            }
            Ok((v, e.kind))
        };
        let (mut v, mut kind) = eval(false)?;
        // A query whose answer alone is not known and that this reading does not answer is
        // read as 0 where the value depends on it (and only there: `X || 1` does not); the
        // unit is read again with the other answer.  The group is one whose branch may
        // differ between the readings, as it may where the reading answered such a query.
        self.split_if = split.iter().any(|q| q.2);
        if kind == Known::Unknown && split.iter().any(|q| !q.2) {
            let (v0, k0) = eval(true)?;
            if k0 != Known::Unknown {
                (v, kind) = (v0, k0);
                self.split_if = true;
                for (op, name, _) in split.into_iter().filter(|q| !q.2) {
                    if !self.split.iter().any(|q| q.0 == op && q.1 == name) {
                        self.split.push((op, name));
                    }
                }
            }
        }
        match kind {
            Known::Value => Ok(v != 0),
            Known::NonZero => Ok(true),
            Known::Unknown => err(
                loc,
                format!(
                    "the value of this #if depends on what cverif does not know of the compiler: {}",
                    whys.join("; ")
                ),
            ),
        }
    }
}

/// Markers for the value of a query (see `Preprocessor::query_token`): not identifiers a
/// source can spell.
const NONZERO: &str = "#nonzero";
const UNKNOWN: &str = "#unknown";
/// A query whose answer is not known, which may be read as 0 under a named assumption.
const ASSUMED0: &str = "#assumed0";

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
    /// `ASSUMED0` is 0 (else unknown, as `UNKNOWN`).
    assume0: bool,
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

    fn ternary(&mut self) -> Res<i64> {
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
            Tok::PlainChar(c) => {
                self.uns = false;
                Ok(if self.signed_char { *c as i8 as i64 } else { *c as i64 })
            }
            Tok::Ident(s) => {
                self.uns = false;
                if &**s == NONZERO {
                    self.kind = Known::NonZero;
                    Ok(1)
                } else if &**s == UNKNOWN || (&**s == ASSUMED0 && !self.assume0) {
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
