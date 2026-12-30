//! SCRATCH (not to be committed): print the preprocessed tokens of texts.
//! Standard input: records separated by NUL, each `mode\n<text>`; mode is `tok` (tokenize
//! only), `gcc`, `clang` or `unknown` (preprocess as that compiler's unit).  One output line
//! a record.
use cverif::c::lex::{Preprocessor, Tok, tokenize};
use cverif::c::target::{Compiler, Target};
use std::io::Read;

fn line(toks: &[cverif::c::lex::Token]) -> String {
    let mut s = String::new();
    for t in toks {
        if matches!(t.tok, Tok::Eof) {
            continue;
        }
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(&t.text());
    }
    s
}

fn main() {
    let mut all = String::new();
    std::io::stdin().read_to_string(&mut all).unwrap();
    for rec in all.split('\0') {
        let Some((mode, src)) = rec.split_once('\n') else {
            continue;
        };
        let src = src.replace("\r\n", "\n");
        let out = if mode == "tok" {
            match tokenize(&src, 0) {
                Ok(t) => line(&t),
                Err(e) => format!("ERROR: {}", e.msg),
            }
        } else {
            let mut t = Target::default();
            t.compiler = match mode {
                "gcc" => Compiler::Gcc(16, 2, 1),
                "clang" => Compiler::Clang(22, 1, 8),
                _ => Compiler::Unknown,
            };
            // (cmp.py runs the compilers with -std=gnu23.)
            (t.strict_ansi_known, t.strict_ansi) = (mode != "unknown", false);
            if let Some(strict) = src.strip_prefix("//std=c") {
                let _ = strict;
                (t.strict_ansi_known, t.strict_ansi) = (true, true);
            }
            let mut pp = Preprocessor::new(Vec::new(), "", &[]).unwrap();
            pp.set_target_queries(&t);
            match pp.preprocess_text(std::path::Path::new("t.c"), &src) {
                Ok(t) => line(&t),
                Err(e) => format!("ERROR: {}: {}", e.loc.line, e.msg),
            }
        };
        println!("{out}");
    }
}
