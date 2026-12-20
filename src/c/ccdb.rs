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
    /// Whether the command runs the C preprocessor on the file: what its last `-x` before
    /// the file says (`assembler` or `assembler-with-cpp`), else what the compiler driver
    /// makes of the file's suffix (`.s` is assembly as it is, `.S` and `.sx` are
    /// preprocessed); an assembler run on its own preprocesses nothing.  `None` where the
    /// command does not say (another language or suffix).
    pub preprocessed: Option<bool>,
}

/// See [`Entry::preprocessed`].  `args[0]` is the program run.
fn preprocessed(args: &[String], dir: &Path, path: &Path) -> Option<bool> {
    let program = Path::new(args.first()?).file_name()?.to_str()?;
    let program = program.strip_suffix(".exe").unwrap_or(program);
    if program == "as" || program.ends_with("-as") {
        return Some(false);
    }
    // The language in force where the file is named (every `-x` when it is not found).
    let at = args.iter().position(|a| !a.starts_with('-') && dir.join(a) == path);
    let mut lang = None;
    let mut it = args[..at.unwrap_or(args.len())].iter().skip(1);
    while let Some(a) = it.next() {
        if a == "-x" {
            lang = it.next().map(|v| v.as_str());
        } else if let Some(v) = a.strip_prefix("-x") {
            lang = Some(v);
        } else if a.starts_with("--language") {
            return None;
        }
    }
    match lang {
        Some("assembler") => Some(false),
        Some("assembler-with-cpp") => Some(true),
        Some("none") | None => match path.extension()?.to_str()? {
            "s" => Some(false),
            "S" | "sx" => Some(true),
            _ => None,
        },
        Some(_) => None,
    }
}

use crate::json::Json;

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

/// The driver can establish the GCC family without telling the version.
/// An unqualified `cc`, or an unfamiliar wrapper, says neither way.
pub(crate) fn gcc_driver(args: &[String]) -> Option<bool> {
    let name = args
        .iter()
        .take_while(|arg| !arg.starts_with('-'))
        .map(|arg| {
            let name = arg.rsplit(['/', '\\']).next().unwrap_or_default();
            name.strip_suffix(".exe").unwrap_or(name)
        })
        .find(|name| !matches!(*name, "ccache" | "sccache" | "distcc"))?;
    let name = match name.rsplit_once('-') {
        Some((name, v)) if !v.is_empty() && v.split('.').all(|n| n.parse::<u32>().is_ok()) => name,
        _ => name,
    };
    match name.rsplit('-').next()? {
        "gcc" => Some(true),
        "clang" | "armclang" => Some(false),
        _ => None,
    }
}

/// What a compiler command line (`args[0]` is the compiler) says to the preprocessor.
/// Response files (`@file`) are read relative to `dir`.
pub fn unit_options(args: &[String], dir: &Path) -> Result<UnitOptions, String> {
    let mut u = UnitOptions {
        directory: Some(dir.to_path_buf()),
        gcc_driver: gcc_driver(args),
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
    let v = crate::json::parse(text)?;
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
        let path = dir.join(&file);
        out.push(Entry {
            preprocessed: preprocessed(&args, &dir, &path),
            path,
            unit,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a command preprocesses an assembly file is what the command says, not the
    /// file's suffix alone.
    #[test]
    fn preprocessed_or_not() {
        let dir = Path::new("/build");
        let ask = |file: &str, args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            preprocessed(&args, dir, &dir.join(file))
        };
        assert_eq!(ask("a.s", &["arm-none-eabi-gcc", "-c", "a.s"]), Some(false));
        assert_eq!(ask("a.S", &["arm-none-eabi-gcc", "-c", "a.S"]), Some(true));
        assert_eq!(ask("a.sx", &["cc", "-c", "a.sx"]), Some(true));
        assert_eq!(ask("a.s", &["cc", "-x", "assembler-with-cpp", "-c", "a.s"]), Some(true));
        assert_eq!(
            ask("a.s", &["clang", "-xassembler-with-cpp", "-c", "/build/a.s"]),
            Some(true)
        );
        assert_eq!(ask("a.S", &["cc", "-x", "assembler", "-c", "a.S"]), Some(false));
        // (The `-x` in force where the file is named.)
        assert_eq!(
            ask("a.s", &["cc", "-x", "assembler-with-cpp", "-x", "none", "a.s"]),
            Some(false)
        );
        assert_eq!(
            ask("a.s", &["cc", "-c", "a.s", "-x", "assembler-with-cpp", "b.s"]),
            Some(false)
        );
        assert_eq!(ask("a.S", &["arm-none-eabi-as", "-o", "a.o", "a.S"]), Some(false));
        assert_eq!(ask("a.s", &["cc", "-x", "c", "a.s"]), None);
        assert_eq!(ask("a.s", &["cc", "--language=assembler-with-cpp", "a.s"]), None);
        assert_eq!(ask("a.asm", &["cc", "-c", "a.asm"]), None);
    }
}
