//! C front end: preprocessor, parser, type checker and CFG lowering.

pub mod ast;
pub mod borrow;
pub mod callers;
pub mod ccdb;
pub mod exec;
pub mod has;
pub mod idioms;
pub mod lex;
pub mod lower;
pub mod parse;
pub mod results;
pub mod target;

use std::path::{Path, PathBuf};

/// Front-end options.
#[derive(Default, Clone, Debug)]
#[non_exhaustive]
pub struct Options {
    pub include_dirs: Vec<PathBuf>,
    pub defines: Vec<(String, String)>,
    /// Macros undefined with `-U` (applied after `defines`).
    pub undefines: Vec<String>,
    /// Files included before each source file (`-include`).
    pub forced_includes: Vec<PathBuf>,
    /// Size of enumerated types: `Some(true)` the smallest type that fits (`-fshort-enums`),
    /// `Some(false)` at least `int`.  `None` means GCC's bare-metal ARM default, short enums.
    pub short_enums: Option<bool>,
    /// The compiler and architecture whose predefined macros the preprocessor provides.
    pub target: target::Target,
    /// `-std=` given to cverif, as a `__STDC_VERSION__` value: for every unit, in place of
    /// what the image records (a unit's own options in `per_file` still come first).
    pub std: Option<u32>,
    /// `-ffreestanding` (`Some(false)`) or `-fhosted` given to cverif, likewise.
    pub hosted: Option<bool>,
    /// The compile units the image's debug information describes, with their producers:
    /// a source file whose unit is found there is read with that unit's options (its
    /// `-std=`, `-O`, `-ffreestanding`) rather than the image-wide ones.
    pub units: Vec<crate::lines::CompUnit>,
    /// Options of single source files (from a compilation database), by path: these come
    /// before the ones above, which apply to every file.
    pub per_file: Vec<(PathBuf, UnitOptions)>,
    /// `-ffile-prefix-map=OLD=NEW` / `-fmacro-prefix-map=OLD=NEW` given to cverif, in order:
    /// `__FILE__` in a file cverif reads under OLD names it under NEW instead, whatever the
    /// build recorded.
    pub prefix_maps: Vec<(String, String)>,
    /// `-ftrivial-auto-var-init=` given to cverif: for every unit, in place of what the
    /// image records (a unit's own options in `per_file` still come first).
    pub auto_var_init: Option<AutoVarInit>,
    /// `-ffp-contract=` given to cverif: for every unit, in place of what the image records
    /// (a unit's own options in `per_file` still come first).
    pub fp_contract: Option<FpContract>,
    /// The compiler that built the image, as the user names it (`--compiler`): in place of
    /// the one the image records, or of none where it records none (whose predefined macros,
    /// `__GNUC__` among them, are then not known, see `lex::COMPILER_MACROS`).  An
    /// assumption the results name.
    pub compiler: Option<target::Compiler>,
    /// The include directories (`include_dirs`, and a unit's own) are all the compiler
    /// searched: a header `__has_include` does not find there does not exist.  Otherwise an
    /// `#if` whose value depends on such a query is refused.  An assumption the results name.
    pub include_paths_complete: bool,
}

/// Whether the compiler may contract a floating-point expression, `a * b + c` into a fused
/// multiply-add rounded once (`-ffp-contract=`; C11 6.5p8 permits it within an expression).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FpContract {
    /// Never (`off`, GCC's default in the ISO modes, `#pragma STDC FP_CONTRACT OFF`).
    Off,
    /// Within an expression (`on`, clang's default).
    On,
    /// Also across statements (`fast`, GCC's default in the GNU modes).  cverif accepts
    /// contraction within an expression only, as for `On`.
    Fast,
}

impl FpContract {
    /// The value of `-ffp-contract=VALUE`.
    pub fn parse(value: &str) -> Option<FpContract> {
        match value {
            "off" => Some(FpContract::Off),
            "on" => Some(FpContract::On),
            "fast" | "fast-honor-pragmas" => Some(FpContract::Fast),
            _ => None,
        }
    }

    /// The option's spelling.
    pub fn flag(self) -> &'static str {
        match self {
            FpContract::Off => "-ffp-contract=off",
            FpContract::On => "-ffp-contract=on",
            FpContract::Fast => "-ffp-contract=fast",
        }
    }
}

/// What the compiler stores in an automatic variable the source declares without an
/// initialiser (`-ftrivial-auto-var-init=`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AutoVarInit {
    /// Nothing (`uninitialized`, the default): the variable's value is indeterminate.
    Uninitialized,
    /// Zero bytes (`zero`).
    Zero,
    /// The compiler's pattern bytes (`pattern`): 0xFE for GCC, 0xFF for clang.
    Pattern,
}

impl AutoVarInit {
    /// The value of `-ftrivial-auto-var-init=VALUE`.
    pub fn parse(value: &str) -> Option<AutoVarInit> {
        match value {
            "uninitialized" => Some(AutoVarInit::Uninitialized),
            "zero" => Some(AutoVarInit::Zero),
            "pattern" => Some(AutoVarInit::Pattern),
            _ => None,
        }
    }
}

/// How one translation unit was compiled: what its command line says to the preprocessor.
#[derive(Default, Clone, Debug)]
#[non_exhaustive]
pub struct UnitOptions {
    /// The compiler's working directory: relative names are taken from it.
    pub directory: Option<PathBuf>,
    /// The source file as the compiler was given it (what `__FILE__` says).
    pub file: Option<PathBuf>,
    /// `-I`, then `-isystem`, then `-idirafter` directories, as given.
    pub include_dirs: Vec<PathBuf>,
    /// `-iquote` directories.
    pub quote_dirs: Vec<PathBuf>,
    /// `-D` and `-U` in command-line order; `None` undefines.
    pub defines: Vec<(String, Option<String>)>,
    /// `-include` files.
    pub forced_includes: Vec<PathBuf>,
    /// `-imacros` files.
    pub macro_includes: Vec<PathBuf>,
    /// `-std=`: `Some(None)` for a standard without `__STDC_VERSION__` (C89/C90).
    pub std: Option<Option<u32>>,
    /// `-std=c..` or `-ansi` rather than `-std=gnu..`.
    pub strict_ansi: Option<bool>,
    /// `-ffreestanding` / `-fhosted`.
    pub hosted: Option<bool>,
    /// `-ffile-prefix-map=OLD=NEW` / `-fmacro-prefix-map=OLD=NEW`, in order.
    pub prefix_maps: Vec<(String, String)>,
    /// `-ftrivial-auto-var-init=`.
    pub auto_var_init: Option<AutoVarInit>,
    /// `-ffp-contract=` (or `-ffast-math`, which implies `fast`).
    pub fp_contract: Option<FpContract>,
}

impl Options {
    /// Options matching the ABI variant the binary records in its build attributes, with the
    /// macros the compiler predefines for that target (see [`target::Target`]).
    pub fn for_image(image: &crate::image::Image) -> Options {
        Options {
            short_enums: image.short_enums,
            target: target::Target::for_image(image),
            units: image.units.clone(),
            ..Default::default()
        }
    }

    /// What the results rest on that these options assume of the build, as (name, meaning):
    /// the compiler `--compiler` names, include directories declared complete.
    pub fn assumptions(&self, image: &crate::image::Image) -> Vec<(String, String)> {
        let mut v = Vec::new();
        if let Some(c) = self.compiler {
            let recorded = target::Target::for_image(image).compiler;
            v.push((
                "compiler".to_string(),
                format!(
                    "the image was built by {} (--compiler; {})",
                    c.name(),
                    match recorded {
                        target::Compiler::Unknown => "the image does not say".to_string(),
                        r if r == c => "as the image records".to_string(),
                        r => format!("the image records {}", r.name()),
                    }
                ),
            ));
        }
        if self.include_paths_complete {
            v.push((
                "include-paths-complete".to_string(),
                "the include directories given are all the compiler searched: a header __has_include does not find there does not exist".to_string(),
            ));
        }
        v
    }

    /// These options for the target `image` was built for: its predefined macros (CMSIS
    /// headers select their intrinsics with the `__ARM_ARCH_*` ones) and ABI variant; what
    /// the options already say about enumerations takes precedence.
    pub fn with_target(&self, image: &crate::image::Image) -> Options {
        let mut o = self.clone();
        o.target = target::Target::for_image(image);
        if let Some(c) = self.compiler {
            o.target.compiler = c;
        }
        o.units = image.units.clone();
        if o.short_enums.is_none() {
            o.short_enums = image.short_enums;
        }
        o
    }
}

/// Parse a set of C translation units into one program.
pub fn parse_files(paths: &[PathBuf], opts: &Options) -> Result<ast::Program, String> {
    parse_units(paths, opts).map_err(|(_, e)| e)
}

/// Like [`parse_files`], but a translation unit the front end cannot parse is left out
/// instead of failing the whole run: its functions simply have no source.  Returns the
/// program and every file left out with its error.  Nothing of a failed unit is kept (the
/// remaining files are parsed afresh), so no half-read declaration can influence a proof.
pub fn parse_files_lenient(
    paths: &[PathBuf],
    opts: &Options,
) -> Result<(ast::Program, Vec<(PathBuf, String)>), String> {
    let mut paths = paths.to_vec();
    let mut skipped = Vec::new();
    loop {
        match parse_units(&paths, opts) {
            Ok(prog) => return Ok((prog, skipped)),
            Err((Some(i), e)) => skipped.push((paths.remove(i), e)),
            Err((None, e)) => return Err(e),
        }
    }
}

/// Parse one translation unit given as text (`name` is what messages call it).
pub fn parse_text(name: &str, src: &str, opts: &Options) -> Result<ast::Program, String> {
    let mut prog = ast::Program::new();
    prog.int_enums = opts.short_enums == Some(false);
    prog.per_value_enum_consts = matches!(opts.target.compiler, target::Compiler::Gcc(a, ..) if a < 13);
    prog.signbit_is_one = matches!(opts.target.compiler, target::Compiler::Clang(..));
    let mut externs = parse::Externs::default();
    let mut pp = lex::Preprocessor::new(Vec::new(), &opts.target.predefines(), &[]).map_err(|e| fmt_err(&[], &e))?;
    pp.set_file_name_macro(opts.target.has_file_name_macro());
    pp.set_target_queries(&opts.target);
    pp.set_include_paths_complete(opts.include_paths_complete);
    let toks = pp
        .preprocess_text(Path::new(name), src)
        .map_err(|e| fmt_err(&pp.files, &e))?;
    prog.files = pp.files.iter().map(|f| f.display().to_string()).collect();
    parse::parse_unit(&mut prog, &mut externs, toks).map_err(|e| fmt_err(&pp.files, &e))?;
    prog.units.push(name.to_string());
    let contract = if pp.fp_contract_off {
        FpContract::Off
    } else {
        opts.fp_contract.unwrap_or_else(|| opts.target.fp_contract())
    };
    prog.unit_fp_contract.push(contract);
    prog.func_unit.resize(prog.funcs.len(), 0);
    prog.global_unit.resize(prog.globals.len(), 0);
    Ok(prog)
}

/// On failure, the index of the file at fault (none when the options themselves are wrong).
fn parse_units(paths: &[PathBuf], opts: &Options) -> Result<ast::Program, (Option<usize>, String)> {
    let mut prog = ast::Program::new();
    prog.int_enums = opts.short_enums == Some(false);
    prog.distinct_long = opts.target.compiler != target::Compiler::Unknown;
    prog.per_value_enum_consts = matches!(opts.target.compiler, target::Compiler::Gcc(a, ..) if a < 13);
    prog.signbit_is_one = matches!(opts.target.compiler, target::Compiler::Clang(..));
    prog.hosted = opts.hosted;
    let mut externs = parse::Externs::default();
    let global_defs: Vec<(String, Option<String>)> = opts
        .defines
        .iter()
        .map(|(k, v)| (k.clone(), Some(v.clone())))
        .chain(opts.undefines.iter().map(|k| (k.clone(), None)))
        .collect();
    let none = UnitOptions::default();
    // Preprocessing a unit depends on nothing but the unit: all of them at once.  Parsing
    // then goes file by file in the order given, as the units share one program.
    type Pre = Result<(Vec<lex::Token>, Vec<PathBuf>, Option<(u8, bool)>, FpContract), (Option<usize>, String)>;
    let preprocess = |index: usize| -> Pre {
        let path = &paths[index];
        let unit = (opts.per_file.iter())
            .find(|(p, _)| p == path)
            .map_or(&none, |(_, u)| u);
        // The predefined macros of the unit's target: what the image says as a whole, what
        // the unit's own compile unit records, what cverif was told, what the unit's own
        // command line says; later ones win.
        let mut target = opts.target.clone();
        // How `__FILE__` names files: as the build named them.  A compilation database
        // gives the name itself (the file is read under it, from the unit's directory);
        // otherwise the unit's compile unit does (`DW_AT_name`), and headers under the same
        // tree are named from its root as the build would.  Prefix maps the build used
        // apply to those names; cverif's own ones to the names as read, and they win.
        let mut names = lex::FileNames {
            own_maps: opts.prefix_maps.clone(),
            ..Default::default()
        };
        if let Some(producer) = target::unit_producer(&opts.units, path) {
            target = target.for_unit(producer);
            names.build_maps = target::producer_prefix_maps(producer);
        }
        names.build_maps.extend(unit.prefix_maps.iter().cloned());
        if unit.file.is_none()
            && let Some(given) = target::unit_name(&opts.units, path)
        {
            names.main = Some((path.clone(), given.to_string()));
        }
        if opts.std.is_some() {
            target.stdc_version = opts.std;
        }
        if opts.hosted.is_some() {
            target.hosted = opts.hosted;
        }
        let mut defs: Vec<(String, Option<String>)> = Vec::new();
        match unit.std {
            Some(Some(v)) => target.stdc_version = Some(v),
            Some(None) => {
                target.stdc_version = None;
                defs.push(("__STDC_VERSION__".into(), None))
            }
            None => {}
        }
        if let Some(s) = unit.strict_ansi {
            target.strict_ansi = s;
        }
        if unit.hosted.is_some() {
            target.hosted = unit.hosted;
        }
        // What the compiler stores in locals declared without an initialiser: the unit's
        // own command line, else cverif's option, else the unit's records.
        let auto_init = (unit.auto_var_init.as_ref())
            .or(opts.auto_var_init.as_ref())
            .or(target.auto_var_init.as_ref());
        let auto_fill = auto_init.and_then(|i| target.auto_fill(i));
        // Whether the compiler may contract floating-point expressions: likewise, else the
        // compiler's default for the unit's language (see `Target::fp_contract`).
        let contract = (unit.fp_contract)
            .or(opts.fp_contract)
            .unwrap_or_else(|| target.fp_contract());
        defs.extend(unit.defines.iter().cloned());
        // (cverif's own -D and -U override everything.)
        defs.extend(global_defs.iter().cloned());
        // Names relative to the unit's working directory stay relative (they are what
        // `__FILE__` says); cverif's own are relative to the current directory.
        let here = |p: &PathBuf| match (&unit.directory, std::env::current_dir()) {
            (Some(_), Ok(cwd)) if p.is_relative() => cwd.join(p),
            _ => p.clone(),
        };
        let dirs: Vec<PathBuf> = (unit.include_dirs.iter().cloned())
            .chain(opts.include_dirs.iter().map(here))
            .collect();
        let forced: Vec<PathBuf> = (unit.forced_includes.iter().cloned())
            .chain(opts.forced_includes.iter().map(here))
            .collect();
        // (Bad options of cverif's own are no unit's fault.)
        let at = (!std::ptr::eq(unit, &none)).then_some(index);
        let mut pp = lex::Preprocessor::new(dirs, &target.predefines(), &defs).map_err(|e| (at, fmt_err(&[], &e)))?;
        pp.set_file_name_macro(target.has_file_name_macro());
        pp.set_target_queries(&target);
        pp.set_include_paths_complete(opts.include_paths_complete);
        pp.set_file_names(names);
        pp.set_quote_dirs(unit.quote_dirs.clone());
        if let Some(d) = &unit.directory {
            pp.set_work_dir(d.clone());
        }
        pp.macro_files(&unit.macro_includes)
            .map_err(|e| (Some(index), fmt_err(&pp.files, &e)))?;
        let toks = pp
            .preprocess_file(unit.file.as_ref().unwrap_or(path), &forced)
            .map_err(|e| (Some(index), fmt_err(&pp.files, &e)))?;
        // (`#pragma STDC FP_CONTRACT OFF` anywhere in the unit turns contraction off for all
        // of it: more than the pragma's scope, which only makes proofs harder.)
        let contract = if pp.fp_contract_off { FpContract::Off } else { contract };
        Ok((toks, pp.files.clone(), auto_fill, contract))
    };
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8)
        .min(paths.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done: Vec<std::sync::Mutex<Option<Pre>>> = paths.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= paths.len() {
                        break;
                    }
                    *done[i].lock().unwrap() = Some(preprocess(i));
                }
            });
        }
    });
    let mut file_ids: std::collections::HashMap<String, u16> = std::collections::HashMap::new();
    for (index, path) in paths.iter().enumerate() {
        let at = Some(index);
        let (toks, files, auto_fill, contract) = done[index]
            .lock()
            .unwrap()
            .take()
            .expect("every unit was preprocessed")?;
        // File ids are per translation unit; map them onto the program-wide table, in which a
        // file has one id however many units include it.
        let mut ids: Vec<u16> = Vec::with_capacity(files.len());
        for f in &files {
            let name = f.display().to_string();
            let id = match file_ids.get(&name) {
                Some(id) => *id,
                None => {
                    let id = u16::try_from(prog.files.len())
                        .ok()
                        .filter(|id| *id < u16::MAX)
                        .ok_or_else(|| (None, "more than 65534 source files (headers included)".to_string()))?;
                    prog.files.push(name.clone());
                    file_ids.insert(name, id);
                    id
                }
            };
            ids.push(id);
        }
        let toks = toks
            .into_iter()
            .map(|mut t| {
                t.loc.file = ids[t.loc.file as usize];
                t
            })
            .collect();
        parse::parse_unit_filling(&mut prog, &mut externs, toks, auto_fill).map_err(|mut e| {
            // (Back to the unit's own numbering, for its file table.)
            e.loc.file = ids.iter().position(|i| *i == e.loc.file).unwrap_or(0) as u16;
            (at, fmt_err(&files, &e))
        })?;
        // Everything created while parsing this file belongs to its translation unit.
        let unit = prog.units.len() as u16;
        prog.units.push(path.display().to_string());
        prog.unit_fp_contract.push(contract);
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
