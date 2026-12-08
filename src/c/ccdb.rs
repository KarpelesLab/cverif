//! Compilation databases (`compile_commands.json`, as CMake, Bear, Meson and others write
//! them): each source file with the command line that compiled it, so every translation
//! unit is read with its own include directories, macros and standard.

use super::UnitOptions;
use std::path::{Path, PathBuf};

/// One entry of a compilation database.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Entry {
    /// The source file, made absolute with the entry's directory.
    pub path: PathBuf,
    /// What its command line says to the preprocessor.
    pub unit: UnitOptions,
}

/// A JSON value (only what a compilation database holds is kept apart).
enum Json {
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
    Other,
}

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

impl Reader<'_> {
    fn ws(&mut self) {
        while self.p < self.b.len() && self.b[self.p].is_ascii_whitespace() {
            self.p += 1;
        }
    }

    fn fail<T>(&self, what: &str) -> Result<T, String> {
        let line = 1 + self.b[..self.p.min(self.b.len())]
            .iter()
            .filter(|&&c| c == b'\n')
            .count();
        Err(format!("line {line}: {what}"))
    }

    fn eat(&mut self, c: u8) -> bool {
        self.ws();
        if self.b.get(self.p) == Some(&c) {
            self.p += 1;
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: u32) -> Result<Json, String> {
        if depth > 64 {
            return self.fail("nested too deeply");
        }
        self.ws();
        match self.b.get(self.p) {
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b'[') => {
                self.p += 1;
                let mut v = Vec::new();
                if self.eat(b']') {
                    return Ok(Json::Arr(v));
                }
                loop {
                    v.push(self.value(depth + 1)?);
                    if self.eat(b']') {
                        return Ok(Json::Arr(v));
                    }
                    if !self.eat(b',') {
                        return self.fail("',' or ']' expected");
                    }
                }
            }
            Some(b'{') => {
                self.p += 1;
                let mut v = Vec::new();
                if self.eat(b'}') {
                    return Ok(Json::Obj(v));
                }
                loop {
                    self.ws();
                    if self.b.get(self.p) != Some(&b'"') {
                        return self.fail("member name expected");
                    }
                    let k = self.string()?;
                    if !self.eat(b':') {
                        return self.fail("':' expected");
                    }
                    v.push((k, self.value(depth + 1)?));
                    if self.eat(b'}') {
                        return Ok(Json::Obj(v));
                    }
                    if !self.eat(b',') {
                        return self.fail("',' or '}' expected");
                    }
                }
            }
            Some(c) if c.is_ascii_alphanumeric() || *c == b'-' => {
                while self
                    .b
                    .get(self.p)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b'.'))
                {
                    self.p += 1;
                }
                Ok(Json::Other)
            }
            _ => self.fail("value expected"),
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.b.get(self.p..self.p + 4).and_then(|h| std::str::from_utf8(h).ok());
        let Some(v) = h.and_then(|h| u32::from_str_radix(h, 16).ok()) else {
            return self.fail("bad \\u escape");
        };
        self.p += 4;
        Ok(v)
    }

    fn string(&mut self) -> Result<String, String> {
        self.p += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(&c) = self.b.get(self.p) else {
                return self.fail("unterminated string");
            };
            self.p += 1;
            match c {
                b'"' => return String::from_utf8(out).or_else(|_| self.fail("string is not UTF-8")),
                b'\\' => {
                    let Some(&e) = self.b.get(self.p) else {
                        return self.fail("unterminated string");
                    };
                    self.p += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let mut v = self.hex4()?;
                            if (0xd800..0xdc00).contains(&v) && self.b.get(self.p..self.p + 2) == Some(b"\\u") {
                                self.p += 2;
                                let lo = self.hex4()?;
                                v = 0x10000 + ((v - 0xd800) << 10) + (lo.wrapping_sub(0xdc00) & 0x3ff);
                            }
                            char::from_u32(v).unwrap_or('\u{fffd}')
                        }
                        _ => return self.fail("bad escape"),
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                _ => out.push(c),
            }
        }
    }
}

/// Split a command line as a POSIX shell does (quotes and backslashes; no expansions).
pub fn split_command(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut any = false;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\'' => {
                any = true;
                for d in it.by_ref() {
                    if d == '\'' {
                        break;
                    }
                    cur.push(d);
                }
            }
            '"' => {
                any = true;
                while let Some(d) = it.next() {
                    match d {
                        '"' => break,
                        '\\' if matches!(it.peek(), Some('"' | '\\' | '$' | '`' | '\n')) => {
                            cur.push(it.next().unwrap());
                        }
                        _ => cur.push(d),
                    }
                }
            }
            '\\' => {
                any = true;
                if let Some(d) = it.next()
                    && d != '\n'
                {
                    cur.push(d);
                }
            }
            c if c.is_whitespace() => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                any = true;
                cur.push(c);
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// What a compiler command line (`args[0]` is the compiler) says to the preprocessor.
/// Response files (`@file`) are read relative to `dir`.
pub fn unit_options(args: &[String], dir: &Path) -> Result<UnitOptions, String> {
    let mut u = UnitOptions {
        directory: Some(dir.to_path_buf()),
        ..Default::default()
    };
    let mut args: Vec<String> = args.iter().skip(1).cloned().collect();
    // Response files, expanded in place (a bounded number of times).
    let mut expansions = 0;
    while let Some(i) = args.iter().position(|a| a.starts_with('@') && a.len() > 1) {
        expansions += 1;
        if expansions > 100 {
            return Err("too many response files".into());
        }
        let f = dir.join(&args[i][1..]);
        let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        args.splice(i..=i, split_command(&text));
    }
    // The whole command line decides the predefined macros that depend on the options.
    u.command_line = Some(args.iter().filter(|a| a.starts_with('-')).cloned().collect());
    let (mut isystem, mut after) = (Vec::new(), Vec::new());
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        // An option and its value, joined (`-Idir`) or apart (`-I dir`).
        let mut val = |opt: &str| -> Option<Result<String, String>> {
            let rest = a.strip_prefix(opt)?;
            Some(if rest.is_empty() {
                it.next().ok_or_else(|| format!("{opt} needs a value"))
            } else {
                Ok(rest.to_string())
            })
        };
        if let Some(v) = val("-include") {
            u.forced_includes.push(v?.into());
        } else if let Some(v) = val("-imacros") {
            u.macro_includes.push(v?.into());
        } else if let Some(v) = val("-isystem") {
            isystem.push(PathBuf::from(v?));
        } else if let Some(v) = val("-idirafter") {
            after.push(PathBuf::from(v?));
        } else if let Some(v) = val("-iquote") {
            u.quote_dirs.push(v?.into());
        } else if let Some(v) = val("-I") {
            let v = v?;
            if v == "-" {
                return Err("-I- is not supported".into());
            }
            u.include_dirs.push(v.into());
        } else if let Some(v) = val("-D") {
            let v = v?;
            u.defines.push(match v.split_once('=') {
                Some((k, x)) => (k.to_string(), Some(x.to_string())),
                None => (v, Some("1".into())),
            });
        } else if let Some(v) = val("-U") {
            u.defines.push((v?, None));
        } else if let Some(s) = a.strip_prefix("-std=").or_else(|| a.strip_prefix("--std=")) {
            u.std = Some(super::target::std_value(s).ok_or_else(|| format!("unknown standard -std={s}"))?);
            u.strict_ansi = Some(!s.starts_with("gnu"));
        } else if a == "-ansi" {
            u.std = Some(None);
            u.strict_ansi = Some(true);
        } else if a == "-ffreestanding" || a == "-fno-hosted" {
            u.hosted = Some(false);
        } else if a == "-fhosted" {
            u.hosted = Some(true);
        } else if a == "-mcmse" {
            // What the compiler predefines with it (it refuses `-mcmse` on any core but an
            // ARMv8-M one), before every `-D` and `-U`, as a predefined macro is.
            u.defines.insert(0, ("__ARM_FEATURE_CMSE".into(), Some("3".into())));
        } else if let Some(v) = a.strip_prefix("-ftrivial-auto-var-init=") {
            u.auto_var_init =
                Some(super::AutoVarInit::parse(v).ok_or_else(|| format!("unknown -ftrivial-auto-var-init={v}"))?);
        } else if let Some(v) = a.strip_prefix("-ffp-contract=") {
            u.fp_contract = Some(super::FpContract::parse(v).ok_or_else(|| format!("unknown -ffp-contract={v}"))?);
        } else if a == "-ffast-math" || a == "-Ofast" {
            u.fp_contract = Some(super::FpContract::Fast);
        } else if let Some(m) = super::target::prefix_map(&a) {
            u.prefix_maps.push(m);
        } else if matches!(
            a.as_str(),
            "-o" | "-MF" | "-MT" | "-MQ" | "-x" | "-Xpreprocessor" | "-Xassembler" | "-Xlinker" | "-Xclang" | "-arch"
        ) {
            it.next();
        }
    }
    u.include_dirs.extend(isystem);
    u.include_dirs.extend(after);
    Ok(u)
}

/// Read a compilation database.  Each entry's `file` is made absolute with its `directory`
/// (itself taken relative to the database's directory when relative).
pub fn parse(text: &str, db_dir: &Path) -> Result<Vec<Entry>, String> {
    let mut r = Reader {
        b: text.as_bytes(),
        p: 0,
    };
    let v = r.value(0)?;
    r.ws();
    if r.p != r.b.len() {
        return r.fail("text after the database");
    }
    let Json::Arr(items) = v else {
        return Err("a compilation database is a JSON array".into());
    };
    let mut out = Vec::new();
    for (n, item) in items.into_iter().enumerate() {
        let Json::Obj(members) = item else {
            return Err(format!("entry {n}: an object expected"));
        };
        let get = |k: &str| members.iter().find(|(m, _)| m == k).map(|(_, v)| v);
        let text = |k: &str| match get(k) {
            Some(Json::Str(s)) => Some(s.clone()),
            _ => None,
        };
        let dir = text("directory").ok_or_else(|| format!("entry {n}: no \"directory\""))?;
        let file = text("file").ok_or_else(|| format!("entry {n}: no \"file\""))?;
        let args: Vec<String> = match (get("arguments"), text("command")) {
            (Some(Json::Arr(a)), _) => a
                .iter()
                .map(|x| match x {
                    Json::Str(s) => Ok(s.clone()),
                    _ => Err(format!("entry {n}: \"arguments\" holds strings")),
                })
                .collect::<Result<_, _>>()?,
            (_, Some(c)) => split_command(&c),
            _ => return Err(format!("entry {n}: no \"arguments\" or \"command\"")),
        };
        let dir = db_dir.join(dir);
        let mut unit = unit_options(&args, &dir).map_err(|e| format!("entry {n} ({file}): {e}"))?;
        unit.file = Some(file.clone().into());
        out.push(Entry {
            path: dir.join(&file),
            unit,
        });
    }
    Ok(out)
}
