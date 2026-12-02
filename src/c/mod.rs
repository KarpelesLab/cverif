//! C front end: preprocessor, parser, type checker and CFG lowering.

pub mod ast;
pub mod exec;
pub mod lex;
pub mod lower;
pub mod parse;

use std::path::{Path, PathBuf};

/// Front-end options.
#[derive(Default, Clone, Debug)]
pub struct Options {
    pub include_dirs: Vec<PathBuf>,
    pub defines: Vec<(String, String)>,
}

/// Parse a set of C translation units into one program.
pub fn parse_files(paths: &[PathBuf], opts: &Options) -> Result<ast::Program, String> {
    let mut prog = ast::Program::new();
    let mut externs = parse::Externs::default();
    for path in paths {
        let mut pp = lex::Preprocessor::new(opts.include_dirs.clone(), &opts.defines).map_err(|e| fmt_err(&[], &e))?;
        // File ids are per translation unit; rebase them onto the program-wide table.
        let base = prog.files.len() as u16;
        let toks = pp.preprocess_file(path).map_err(|e| fmt_err(&pp.files, &e))?;
        let files: Vec<PathBuf> = pp.files.clone();
        let toks = toks
            .into_iter()
            .map(|mut t| {
                t.loc.file += base;
                t
            })
            .collect();
        prog.files.extend(files.iter().map(|f| f.display().to_string()));
        parse::parse_unit(&mut prog, &mut externs, toks).map_err(|mut e| {
            e.loc.file -= base;
            fmt_err(&files, &e)
        })?;
        // Everything created while parsing this file belongs to its translation unit.
        let unit = prog.units.len() as u16;
        prog.units.push(path.display().to_string());
        prog.func_unit.resize(prog.funcs.len(), unit);
        prog.global_unit.resize(prog.globals.len(), unit);
    }
    Ok(prog)
}

fn fmt_err(files: &[PathBuf], e: &lex::CError) -> String {
    let f = files
        .get(e.loc.file as usize)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<input>".into());
    format!("{f}:{}: {}", e.loc.line, e.msg)
}

/// Collect the C source files under a path (a file or a directory tree).
pub fn collect_sources(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    if root.is_file() {
        out.push(root.to_path_buf());
        return Ok(out);
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for ent in std::fs::read_dir(&dir)? {
            let p = ent?.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|e| e == "c") {
                out.push(p);
            }
        }
    }
    out.sort();
    Ok(out)
}
