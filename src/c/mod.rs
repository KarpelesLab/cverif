//! C front end: preprocessor, parser, type checker and CFG lowering.

pub mod ast;
pub mod borrow;
pub mod callers;
pub mod ccdb;
pub(crate) mod exact;
pub mod exec;
pub mod has;
pub mod idioms;
pub mod lex;
pub mod lower;
pub mod parse;
mod readings;
pub mod results;
pub mod target;
pub(crate) mod writes;

use std::path::{Path, PathBuf};

/// Front-end options.
#[derive(Default, Clone, Debug)]
#[non_exhaustive]
pub struct Options {
    /// Rust crate name and conditional compilation inputs.
    pub rust: crate::rust::Options,
    /// Per-crate configuration from Cargo's JSON build messages.
    pub rust_targets: Vec<crate::rust::project::Target>,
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
    /// The compiler that built the units that have no record of their own, as the user names
    /// it (`--compiler`): a unit whose own debug record names its compiler is read by that
    /// (see `unit_compiler`).  Without it, such a unit is read as built by the one compiler
    /// the image names, where it names one (an assumption its results name), else by none
    /// (its predefined macros, `__GNUC__` among them, are then not known, see
    /// `lex::COMPILER_MACROS`).  An assumption the results name.
    pub compiler: Option<target::Compiler>,
    /// Formerly: the include directories are all the compiler searched, so that a header
    /// `__has_include` does not find there does not exist.  No longer read: that is a belief
    /// about the build, and a header not found is not_sure (the unit is read both ways).
    #[deprecated(
        since = "0.1.11",
        note = "has no effect: `__has_include` of a header not found is not_sure, read both ways"
    )]
    pub include_paths_complete: bool,
    /// The options the units were compiled with, as the user gives them (`--options "-Os
    /// -std=gnu11"`), for every unit whose options the image does not record (a unit's own
    /// records come first, and so do its options in `per_file`).  They decide the predefined
    /// macros that depend on the options (`__OPTIMIZE__`, `__STDC_VERSION__`,
    /// `__STRICT_ANSI__`...), which are otherwise not known there: how the source is read,
    /// as `-D` does, which the results name.  It is the build's whole command line, a fact
    /// about the build as the image's records are (issue #132), and also decides what the
    /// source means where it says: signed overflow is undefined unless `-fwrapv` is named,
    /// unsuffixed floating constants are `double` unless `-fsingle-precision-constant` is
    /// (taken for GCC only); strict aliasing where `-fstrict-aliasing` or
    /// `-fno-strict-aliasing` is named, or for a unit GCC built at `-O2`, `-O3` or `-Os`
    /// (see `GccFacts`). Contraction follows `-ffp-contract=`, `-ffast-math` or the default
    /// for a known GCC version and C dialect.
    /// What it does not settle is verified both ways.  (Not the stack protector, which only
    /// the records decide.)
    pub command_line: Option<Vec<String>>,
    /// `-std=c..` / `-std=gnu..` given to cverif (with `std`): `__STRICT_ANSI__`.
    pub strict_ansi: Option<bool>,
    /// What the image's symbol table shows of the names it defines and refers to (set by
    /// `for_image` and `with_target`): evidence against readings of the source no build of
    /// the image could have made (see `readings`).
    pub(crate) image_names: Option<std::sync::Arc<ImageNames>>,
}

/// The names an image defines, and those it refers to without defining them: see
/// `readings::refuted`.
#[derive(Debug, Default)]
pub(crate) struct ImageNames {
    /// Every symbol it has (functions, objects, local or global).
    pub defined: std::collections::HashSet<String>,
    /// Its global function symbols.
    pub global_funcs: std::collections::HashSet<String>,
    /// The names it refers to without defining them: undefined symbols of a relocatable
    /// object (its relocations), external functions of a linked image.
    pub referenced: std::collections::HashSet<String>,
}

impl ImageNames {
    fn of(image: &crate::image::Image) -> Option<std::sync::Arc<ImageNames>> {
        // (An image without symbols says nothing of what it does not define.)
        if image.symbols.is_empty() {
            return None;
        }
        let mut n = ImageNames::default();
        for s in &image.symbols {
            n.defined.insert(s.name.clone());
            if s.global && s.kind == crate::image::SymKind::Func {
                n.global_funcs.insert(s.name.clone());
            }
        }
        n.referenced.extend(image.externals.values().cloned());
        n.referenced.extend(image.undef_relocs.names());
        Some(std::sync::Arc::new(n))
    }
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
    /// Also across statements (`fast`, GCC's default in the GNU modes): any product that
    /// flows into a sum or difference, through a variable or an inlined function.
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
    /// Whether the compiler driver in the database identifies GCC or clang.
    /// Keep the executable name out of the list of options.
    pub(crate) gcc_driver: Option<bool>,
    /// The whole command line, when known (a compilation database's entry): what it says
    /// decides the predefined macros that depend on the options (see
    /// [`target::Target::with_command_line`]).
    pub command_line: Option<Vec<String>>,
}

impl Options {
    /// The same Cargo settings select files and interpret their contents.
    /// Index the targets once per pass, preserving the first match if a
    /// caller supplied several configurations for the same crate root.
    pub(crate) fn rust_options<'a>(&'a self) -> impl Fn(&Path) -> &'a crate::rust::Options {
        let mut targets = std::collections::HashMap::with_capacity(self.rust_targets.len());
        for target in &self.rust_targets {
            targets.entry(target.path.as_path()).or_insert(&target.options);
        }
        move |path| targets.get(path).copied().unwrap_or(&self.rust)
    }

    /// Options matching the ABI variant the binary records in its build attributes, with the
    /// macros the compiler predefines for that target (see [`target::Target`]).
    pub fn for_image(image: &crate::image::Image) -> Options {
        Options {
            short_enums: image.short_enums,
            target: target::Target::for_image(image),
            units: image.units.clone(),
            image_names: ImageNames::of(image),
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
                    "the units that have no record of their compiler were built by {} (--compiler; {}); a unit \
                     whose own debug record names its compiler is read by that",
                    c.name(),
                    match recorded {
                        target::Compiler::Unknown => "the image names no one compiler".to_string(),
                        r if r == c => "as the image names".to_string(),
                        r => format!("the image names {}", r.name()),
                    }
                ),
            ));
        }
        // (Where GCC is known to have built a unit: its own records, or `--compiler` where
        // it has none.  See `GccFacts::gcc`.)
        let answered =
            |c: target::Compiler| matches!(c, target::Compiler::Gcc(major, ..) if major <= lex::GCC_SANITIZERS_KNOWN);
        let recorded = (image.units.iter()).any(|u| answered(target::producer_compiler(&u.producer)));
        if recorded || self.compiler.is_some_and(answered) {
            let mut by = Vec::new();
            if recorded {
                by.push("their own debug records".to_string());
            }
            if let Some(c) = self.compiler.filter(|c| answered(*c)) {
                by.push(format!("--compiler, where a unit has none ({})", c.name()));
            }
            v.push((
                "sanitizers GCC lacks".to_string(),
                format!(
                    "feature queries of a sanitizer GCC does not have (__has_feature(memory_sanitizer) and the like) \
                     are answered 0 in the units GCC 16 or earlier built, whatever their options, as say {}",
                    by.join(" and ")
                ),
            ));
        }
        if target::Target::for_image(image).sanitize == Some(false) {
            v.push((
                "sanitizers".to_string(),
                "sanitizer feature queries (__has_feature(memory_sanitizer) and the like) are answered 0, \
                 and __SANITIZE_ADDRESS__ and the like not defined, from the recorded options: no -fsanitize"
                    .to_string(),
            ));
        }
        if let Some(cl) = &self.command_line {
            v.push((
                "options".to_string(),
                format!(
                    "every unit whose options the image does not record is read as compiled with {} (--options), which decides __OPTIMIZE__, __STDC_VERSION__ and the like (how the source is read, as -D does), and what it means where it says: no -fwrapv, the type of unsuffixed floating constants, -ffp-contract= where named or from a known GCC dialect, strict aliasing where named or, in units GCC built, at -O2, -O3 or -Os (see source read as), and, where it names a strict ISO mode (-std=c99, not -std=gnu99), that a call of a name the standard leaves to the program is made as a call: a reading of an answer only the compiler knows under which a function the image has would call, first thing, a function the image lacks is not the build, in any unit the same compiler built with the same options",
                    cl.join(" ")
                ),
            ));
        }
        v
    }

    /// These options for the target `image` was built for: its predefined macros (CMSIS
    /// headers select their intrinsics with the `__ARM_ARCH_*` ones) and ABI variant; what
    /// the options already say about enumerations takes precedence.
    pub fn with_target(&self, image: &crate::image::Image) -> Options {
        let mut o = self.clone();
        // (`--compiler` is not the image's: it is taken unit by unit, see `unit_compiler`.)
        o.target = target::Target::for_image(image);
        o.units = image.units.clone();
        o.image_names = ImageNames::of(image);
        if o.short_enums.is_none() {
            o.short_enums = image.short_enums;
        }
        o
    }
}

fn prepare_files(paths: &[PathBuf], opts: &Options) -> (Vec<PathBuf>, crate::rust::files::Inputs) {
    crate::rust::files::prepare(paths, opts, |roots, inputs| {
        // Only needed for directories overlapping a Cargo build. Populate
        // its frozen module files. The normal reading reports any errors
        // with their original unit indices and respects lenient mode.
        let _ = parse_units_collect(roots, opts, false, inputs);
    })
}

/// Parse C translation units and Rust source files (.rs) into one program.
pub fn parse_files(paths: &[PathBuf], opts: &Options) -> Result<ast::Program, String> {
    crate::rust::project::check_expanded_inputs(&opts.rust_targets, paths)?;
    let (paths, rust) = prepare_files(paths, opts);
    parse_units_collect(&paths, opts, false, &rust).map_err(|mut v| v.swap_remove(0).1)
}

/// Like [`parse_files`], but a translation unit the front end cannot parse is left out
/// instead of failing the whole run: its functions simply have no source.  Returns the
/// program and every file left out with its error.  Nothing of a failed unit is kept (the
/// remaining files are parsed afresh), so no half-read declaration can influence a proof.
pub fn parse_files_lenient(
    paths: &[PathBuf],
    opts: &Options,
) -> Result<(ast::Program, Vec<(PathBuf, String)>), String> {
    crate::rust::project::check_expanded_inputs(&opts.rust_targets, paths)?;
    let (mut paths, rust) = prepare_files(paths, opts);
    let rust_options = opts.rust_options();
    let mut skipped = Vec::new();
    loop {
        match parse_units_collect(&paths, opts, true, &rust) {
            Ok(prog) => return Ok((prog, skipped)),
            Err(fails) => {
                // (Every unit that failed on its own, at once: each is preprocessed alone.)
                let mut gone = Vec::new();
                for (i, e) in fails {
                    let Some(i) = i else { return Err(e) };
                    if rust_options(&paths[i]).expanded_from.is_some() {
                        return Err(format!(
                            "cannot read requested expanded source {}: {e}",
                            paths[i].display()
                        ));
                    }
                    gone.push((i, e));
                }
                gone.sort_by_key(|g| g.0);
                for (k, (i, e)) in gone.into_iter().enumerate() {
                    skipped.push((paths.remove(i - k), e));
                }
            }
        }
    }
}

impl Options {
    /// The image-wide target as the sources are read: what the image records, with what
    /// cverif was told of every unit's options (for the report).
    pub fn target_read_as(&self) -> target::Target {
        let mut t = self.target.clone();
        (t.compiler, t.compiler_by) = unit_compiler(None, self);
        self.told(&t)
    }

    /// What the reading `target_read_as` describes was taken from, for the report: the
    /// records of `image` where they say anything of it (the compiler it names, its build
    /// attributes, the options its units record), and the options of cverif's command line
    /// that say more, or otherwise (`told`, `unit_compiler`, `Target::for_image`).  Empty
    /// where neither says anything: a raw image nothing was said of.
    ///
    /// The report said "taken from the image's records" of every reading, also of a raw
    /// image's, which has none (issue #250).
    pub fn read_as_origin(&self, image: &crate::image::Image) -> String {
        let t = target::Target::for_image(image);
        let mut told: Vec<&str> = image.profile.told().to_vec();
        if self.compiler.is_some() {
            told.push("--compiler");
        }
        if self.command_line.is_some() && t.flags.is_none() {
            told.push("--options");
        }
        if self.std.is_some() || self.strict_ansi.is_some() {
            told.push("-std=");
        }
        match self.hosted {
            Some(true) => told.push("-fhosted"),
            Some(false) => told.push("-ffreestanding"),
            None => {}
        }
        let recorded = (self.compiler.is_none() && t.compiler != target::Compiler::Unknown)
            || image.profile.source.starts_with("build attributes")
            || image.hard_float
            || t.c_units.0 > 0
            || t.flags.is_some()
            || t.optimize.is_some()
            || t.std_known
            || t.hosted.is_some();
        match (recorded, told.is_empty()) {
            (true, true) => "from the image's records".to_string(),
            (true, false) => format!(
                "from the image's records, and from cverif's command line: {}",
                told.join(", ")
            ),
            (false, false) => format!("from cverif's command line: {}", told.join(", ")),
            (false, true) => String::new(),
        }
    }

    /// Keep the fallback separate from a direct override. The image
    /// can be supplied to verify after the program has been parsed.
    fn set_library_mode(&self, prog: &mut ast::Program) {
        prog.hosted = self.hosted;
        prog.fallback_hosted = self
            .command_line
            .as_ref()
            .map(|cl| target::hosted_library(cl.iter().map(String::as_str)));
    }

    /// `target` (what the image says of a unit) with what cverif was told of every unit's
    /// options: `--options`, then `-std=`, `-ffreestanding` / `-fhosted`.
    fn told(&self, target: &target::Target) -> target::Target {
        // (`--options` fills in what nothing records: a unit's own records come first.)
        let mut t = match &self.command_line {
            Some(cl) if target.flags.is_none() => {
                let mut t = target.with_command_line(cl);
                // Recorded units can disagree on other flags while the
                // image-wide library decision is still known.
                t.hosted = target.hosted.or(t.hosted);
                given_facts(&mut t, cl);
                // (The language GCC names, where it records no options, unless they say.)
                let std_given = cl
                    .iter()
                    .any(|a| a.starts_with("-std=") || a.starts_with("--std=") || a == "-ansi");
                if target.std_known && !std_given {
                    (t.stdc_version, t.std_known) = (target.stdc_version, true);
                }
                t
            }
            _ => target.clone(),
        };
        if self.std.is_some() {
            (t.stdc_version, t.std_known) = (self.std, true);
        }
        if let Some(s) = self.strict_ansi {
            (t.strict_ansi, t.strict_ansi_known) = (s, true);
        }
        if self.hosted.is_some() {
            (t.hosted, t.stdc_hosted) = (self.hosted, self.hosted);
        }
        t
    }
}

/// What a command line cverif was given for a unit (`--options`, or the unit's entry in a
/// compilation database) says of the build beyond the predefined macros and the flags
/// `Target::with_command_line` reads, as the image's records would (issue #132): the type
/// of unsuffixed floating constants (`-fsingle-precision-constant`) and floating-point
/// contraction (`-ffp-contract=`, `-ffast-math`, `-Ofast`).  Without
/// `-fsingle-precision-constant` a constant has the standard's type (C11 6.4.4.2p4), the
/// language's own meaning, whatever the compiler; with it, GCC's documented meaning is
/// taken only where the compiler is GCC, as for records (`Target::apply_records`).
/// The GCC default for a known dialect is handled separately in `gcc_facts`.
fn given_facts(t: &mut target::Target, cl: &[String]) {
    let single = (cl.iter().rev())
        .find_map(|a| match a.as_str() {
            "-fsingle-precision-constant" => Some(true),
            "-fno-single-precision-constant" => Some(false),
            _ => None,
        })
        .unwrap_or(false);
    // (GCC where the unit's record or `--compiler` says so: not where it is only what the
    // image names elsewhere.)
    let gcc = matches!(t.compiler, target::Compiler::Gcc(..)) && t.compiler_by != target::CompilerBy::Image;
    t.single_constant = (!single || gcc).then_some(single);
    for a in cl {
        if let Some(v) = a.strip_prefix("-ffp-contract=") {
            t.fp_contract_flag = FpContract::parse(v).or(t.fp_contract_flag);
        } else if a == "-ffast-math" || a == "-Ofast" {
            t.fp_contract_flag = Some(FpContract::Fast);
        }
    }
}

/// What a unit is read as built with where nothing says whether its expressions may be
/// contracted (a proof that fused a product there is verified again with contraction off):
/// any product fused with any sum it flows into (`fast`, GCC's default in the GNU modes),
/// but in a unit clang built within one expression only (`on`, clang's default, which never
/// fuses a product computed in another statement or in an inlined function: such a fusion
/// stays a difference there).
fn guessed_contract(facts: &GccFacts) -> FpContract {
    if facts.clang { FpContract::On } else { FpContract::Fast }
}

/// Explicit floating-point contraction settings, in order of precedence.
/// Otherwise try the unit's GCC default after checking for function-specific
/// options. If that is unknown, a proof relying on contraction is checked
/// again with contraction off (see `verify::verify_function`).
fn given_contract(unit: Option<FpContract>, opts: &Options, target: &target::Target) -> Option<FpContract> {
    unit.or(opts.fp_contract).or(target.fp_contract_flag)
}

/// The `__STDC_VERSION__` (0 for C90) of a unit whose records `t` say it was built in a
/// strict ISO mode.
fn iso_recorded(t: &target::Target) -> Option<u32> {
    (t.std_known && t.strict_ansi_known && t.strict_ansi).then_some(t.stdc_version.unwrap_or(0))
}

/// The `__STDC_VERSION__` (0 for C90) of a unit built in a strict ISO mode, with where that
/// was read: the unit's own records (`recorded`), else what cverif was told of it (`told`:
/// `--options`, its compilation database entry, `-std=` given to cverif), which is a fact
/// about the build as the records are.  What cverif was told is taken only where the records
/// say nothing against it: neither another standard nor a GNU mode.
fn iso_known(recorded: &target::Target, told: &target::Target) -> Option<(u32, FactSource)> {
    if recorded.std_known && recorded.strict_ansi_known {
        return iso_recorded(recorded).map(|v| (v, FactSource::Recorded));
    }
    let v = iso_recorded(told)?;
    if recorded.std_known && recorded.stdc_version.unwrap_or(0) != v {
        return None;
    }
    if recorded.strict_ansi_known && !recorded.strict_ansi {
        return None;
    }
    Some((v, FactSource::CommandLine))
}

/// What a unit's options say about the meaning of its source beyond the predefined macros:
/// whether signed overflow wraps (`-fwrapv`), and whether the compiler relies on type-based
/// aliasing, where the unit's own records say (`recorded`: its debug information, or its
/// command line in a compilation database); None / not known where they do not.  What
/// cverif was told of every unit (`--options`, in `told`) decides the predefined macros
/// (how the source is read, as `-D` does), but of these only what asks more of the binary
/// (`-fwrapv`, `-fno-strict-aliasing`): they are facts about the build that a proof would
/// rest on, and where nothing in the build's records says, the function is verified under
/// each (see `verify::verify_following`).
#[derive(Clone, Copy, Debug)]
struct Semantics {
    wrapv: Option<bool>,
    strict_aliasing: bool,
    /// Whether `strict_aliasing` is recorded (else it is true, as a first reading).
    aliasing_known: bool,
    /// Plain `char` is signed (`-fsigned-char`); where the options are not known, it is the
    /// ABI's, unsigned.
    signed_char: bool,
    /// `wchar_t` has 2 bytes (`target::Target::short_wchar`).
    short_wchar: bool,
    /// The stack protector the options ask for (`target::Flags::stack_protector`); None
    /// where they are not known.
    ssp: Option<u8>,
    /// GCC's strict aliasing, its rule beyond ISO C's effective types included, holds in
    /// the unit (see `GccFacts::aliasing`), and nothing turns strict aliasing off.
    gcc_aliasing: bool,
    /// The output functions of the C library that are not the compiler's built-ins in the
    /// unit (`ast::output_builtin` bits; all of them under `-ffreestanding` or
    /// `-fno-builtin`); None where its options are not known.
    output_off: Option<ast::BuiltinMask>,
}

/// Where a fact about a unit's build was read: its own records in the image, or what cverif
/// was told on its command line (`--compiler`, `--options`, a compilation database).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FactSource {
    Recorded,
    CommandLine,
}

/// Replacing `a / b` by `a * (1 / b)` needs reciprocal math. Exchanging
/// the order of the factors in `(x * y) * (1 / b)` also needs associative math.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ReciprocalMath {
    #[default]
    Off,
    On,
    Reassociate,
}

impl ReciprocalMath {
    fn from_args<'a>(args: impl Iterator<Item = &'a str>) -> Self {
        // -Ofast supplies defaults when it is the final optimisation level.
        // An explicit math option overrides it even when given before it.
        let (mut reciprocal, mut associative, mut fast) = (None, None, false);
        for arg in args {
            match arg {
                "-ffast-math" | "-funsafe-math-optimizations" => (reciprocal, associative) = (Some(true), Some(true)),
                "-fno-fast-math" | "-fno-unsafe-math-optimizations" => {
                    (reciprocal, associative) = (Some(false), Some(false))
                }
                "-freciprocal-math" => reciprocal = Some(true),
                "-fno-reciprocal-math" => reciprocal = Some(false),
                "-fassociative-math" => associative = Some(true),
                "-fno-associative-math" | "-fsigned-zeros" | "-ftrapping-math" => associative = Some(false),
                _ if arg.starts_with("-O") => fast = arg == "-Ofast",
                _ => {}
            }
        }
        match (reciprocal.unwrap_or(fast), associative.unwrap_or(fast)) {
            (false, _) => Self::Off,
            (true, false) => Self::On,
            (true, true) => Self::Reassociate,
        }
    }
}

/// GCC facts established by the unit's `DW_AT_producer` or `--compiler`.
/// For strict aliasing a GCC driver in the unit's compilation command
/// also suffices. A sole GCC in the image can supply a named assumption
/// about the compiler when the user supplies the build options (#224).
#[derive(Clone, Debug, Default)]
pub(crate) struct GccFacts {
    /// GCC's strict aliasing holds, its rule beyond ISO C's effective types included (two
    /// accesses through incompatible types, one of them a store, never touch the same
    /// memory; see `exec::Aliasing::Compiler`): GCC turns it on at `-O2`, `-O3` and `-Os`,
    /// and `-fstrict-aliasing` / `-fno-strict-aliasing` decide where given (see
    /// `target::gcc_strict_aliasing`).
    pub aliasing: Option<FactSource>,
    /// Default contraction mode when the compiler and dialect are known (#154).
    pub default_contract: Option<FpContract>,
    /// Explicit math options, used only to explain a difference (#232).
    pub reciprocal_math: ReciprocalMath,
    /// The unit's compiler is clang, which contracts within an expression unless told
    /// otherwise (see `guessed_contract`).
    pub clang: bool,
    /// GCC 12 and later define `__FILE_NAME__` (the base name of the file being
    /// preprocessed, as a string literal): `defined(__FILE_NAME__)` is 1 unless the source
    /// or `-U` undefines it, rather than not_sure.
    pub file_name: Option<FactSource>,
    /// ARM GCC's test-and-set value, as used in its stdatomic.h (#136).
    pub atomic_trueval: Option<FactSource>,
    /// Whether the unit's GCC gives a structure or union that holds an array of `char` the
    /// alias set of a character type (14.3 and later do, see
    /// `target::gcc_char_array_typeless`); None where the unit is not GCC's or its version
    /// does not tell.  Read only where `aliasing` holds.
    pub char_array_typeless: Option<bool>,
    /// GCC built the unit: its major version.  (What is said of GCC's `optimize` pragma and
    /// attribute rests on it, see `verify::protector`.)
    pub gcc: Option<(u32, FactSource)>,
    /// The unit has a `#pragma GCC optimize` whose operands do not tell whether it turns
    /// strict aliasing off (`lex::Preprocessor::aliasing_unread`): whether its functions
    /// were built with the rule is not known (`Semantics::aliasing_known`).
    pub optimize_unread: bool,
    /// Where cverif's command line says otherwise than the unit's records (which are taken).
    pub notes: Vec<String>,
    /// The compiler the unit is read as built by, and what says so (see `unit_compiler`).
    pub compiler: target::Compiler,
    pub compiler_by: target::CompilerBy,
    /// The unit's reading rests on a compiler that is only assumed (`compiler_by` is
    /// `CompilerBy::Image`): its source (the headers it includes too) names a macro that
    /// compiler predefines otherwise than another would, names something whose meaning
    /// is the compiler's (see `ASSUMED_BY_NAME`), or is read with that compiler's alias
    /// rules. The results of its functions say so.
    pub compiler_assumed: bool,
}

/// The compiler the unit whose own compile unit records `own` (None: no unit found for it)
/// is read as built by, and what says so.  Only the unit's own evidence establishes it: its
/// `DW_AT_producer`, where that names GCC's C front end or clang; else `--compiler`, which
/// names the compiler of the units that have no record.  Where neither does, the unit is
/// read as built by the one compiler the image names (`Target::for_image`), which is an
/// assumption (the image's other records are other units': an object clang built with `-Qn`
/// and without `-g` leaves no trace among GCC's), named by the results of the unit's
/// functions where its reading rests on it; and where the image names none or several, by
/// none: the macros that name the compiler are not_sure, read both ways.
///
/// (Reading such a unit under every possibility instead was measured: a unit that includes
/// the toolchain's `<stdint.h>` or newlib's `<string.h>` then has 8 to 12 not_sure answers,
/// more than are enumerated, and a reading without `__GNUC__` that cannot be parsed, so
/// every function of an image GCC built without `-g` was UNSUPPORTED.)
pub(crate) fn unit_compiler(own: Option<&str>, opts: &Options) -> (target::Compiler, target::CompilerBy) {
    use target::{Compiler, CompilerBy};
    match own.map_or(Compiler::Unknown, target::producer_compiler) {
        Compiler::Unknown => match opts.compiler {
            Some(c) => (c, CompilerBy::CommandLine),
            None => (opts.target.compiler, opts.target.compiler_by),
        },
        c => (c, CompilerBy::Record),
    }
}

/// Names whose meaning in a unit is its compiler's choice beyond the predefined macros
/// (`compiler_names`): `__builtin_signbit` (the nonzero value), a vector type (how a call
/// passes it).  A unit read by an assumed compiler that names one rests on the assumption.
const ASSUMED_BY_NAME: &[&str] = &[
    "__builtin_signbit",
    "__builtin_signbitf",
    "__builtin_signbitl",
    "vector_size",
    "__vector_size__",
];

/// The macros whose predefined definition rests on which compiler built the unit: those
/// that name the compiler (`lex::COMPILER_MACROS`), and those `assumed` (the unit's target)
/// defines otherwise than `unknown` (the same with no compiler identified) does or leaves
/// not known where the other knows: the types behind `int32_t` and the like, the default
/// `__STDC_VERSION__`...  With `__FILE_NAME__`, which only some versions have.
fn compiler_names(facts: &GccFacts, assumed: &target::Target, unknown: &target::Target) -> Vec<String> {
    fn defs(text: &str) -> std::collections::HashMap<&str, Option<&str>> {
        let mut m = std::collections::HashMap::new();
        for line in text.lines() {
            let (rest, defined) = match (line.strip_prefix("#define "), line.strip_prefix("#undef ")) {
                (Some(r), _) => (r, true),
                (_, Some(r)) => (r, false),
                _ => continue,
            };
            let name = rest.split([' ', '(']).next().unwrap_or("");
            m.insert(name, defined.then_some(&rest[name.len()..]));
        }
        m
    }
    let (ta, tu) = (facts.predefines(assumed), facts.predefines(unknown));
    let (a, u) = (defs(&ta), defs(&tu));
    let mut names: Vec<String> = (lex::COMPILER_MACROS.iter().copied())
        .chain([
            "__FILE_NAME__",
            "__has_builtin",
            "__has_feature",
            "__has_extension",
            "__has_include",
            "__has_include_next",
        ])
        .chain(target::compiler_type_macros())
        .map(str::to_string)
        .collect();
    for (name, d) in &a {
        if u.get(name) != Some(d) {
            names.push(name.to_string());
        }
    }
    names.extend(u.keys().filter(|n| !a.contains_key(*n)).map(|n| n.to_string()));
    let (ua, uu) = (assumed.undecided(), unknown.undecided());
    for (n, _) in ua.iter().chain(&uu) {
        if ua.iter().any(|x| x.0 == *n) != uu.iter().any(|x| x.0 == *n) {
            names.push(n.to_string());
        }
    }
    names
}

/// Whether the unit read by `pp` into `toks`, with the compiler `facts` names, rests on a
/// compiler that is only assumed (see `GccFacts::compiler_assumed`).
fn rests_on_assumed(facts: &GccFacts, pp: &lex::Preprocessor, toks: &[lex::Token], auto_fill: bool) -> bool {
    facts.compiler_by == target::CompilerBy::Image
        && facts.compiler != target::Compiler::Unknown
        && (pp.compiler_consulted()
            || facts.aliasing.is_some()
            || auto_fill
            || (toks.iter()).any(|t| t.ident().is_some_and(|s| ASSUMED_BY_NAME.contains(&&**s))))
}

impl GccFacts {
    /// The major version of the GCC that built the unit, for what GCC answers about a
    /// sanitizer it lacks (`lex::NOT_GCC_SANITIZERS`): the unit's own, or the one the image
    /// names alone, which is the assumption every other reading of such a unit rests on and
    /// that its results name (the two query names are among `compiler_names`).
    fn sanitizer_gcc(&self) -> Option<u32> {
        self.gcc.map(|g| g.0).or(match (self.compiler_by, self.compiler) {
            (target::CompilerBy::Image, target::Compiler::Gcc(major, ..)) => Some(major),
            _ => None,
        })
    }

    /// Add the unit's compiler constants to the target macros before the
    /// compilation database and cverif's own -D and -U take effect.
    fn predefines(&self, target: &target::Target) -> String {
        let mut text = target.predefines();
        if self.atomic_trueval.is_some() {
            text.push_str("#define __GCC_ATOMIC_TEST_AND_SET_TRUEVAL 1\n");
        }
        text
    }
}

/// The GCC facts of the unit `path`, whose own compile unit records `own` (None: no unit
/// found for it), with its compilation database entry `unit`.
fn gcc_facts(path: &Path, own: Option<&str>, unit: Option<&UnitOptions>, opts: &Options) -> GccFacts {
    let unit_cl = unit.and_then(|u| u.command_line.as_deref());
    let mut facts = GccFacts::default();
    (facts.compiler, facts.compiler_by) = unit_compiler(own, opts);
    // Only the defining unit's options count, never options shared by other units
    // in the image. A recorded command takes precedence over supplied options.
    if let Some(record) = own.filter(|p| p.contains(" -")) {
        facts.reciprocal_math = ReciprocalMath::from_args(record.split_whitespace());
    } else if let Some(args) = unit_cl.or(opts.command_line.as_deref()) {
        facts.reciprocal_math = ReciprocalMath::from_args(args.iter().map(String::as_str));
    }
    let file = path.display();
    // The compiler: the unit's own record, else `--compiler`.
    let recorded = own.map_or(target::Compiler::Unknown, target::producer_compiler);
    let (compiler, csrc) = match (recorded, opts.compiler) {
        // (A producer that names neither GCC's C front end nor clang, GCC's LTO one for
        // instance, records a build that is not one of those: nothing is taken of it.)
        (target::Compiler::Unknown, _) if own.is_some() => return facts,
        (target::Compiler::Unknown, Some(c)) => (c, FactSource::CommandLine),
        (target::Compiler::Unknown, None) => {
            // No unit producer or --compiler. Its own GCC command still
            // establishes the alias rule, even without a version. Otherwise
            // a sole GCC in the image is the same named assumption as for
            // the predefined macros. Never import another unit's options
            // or use this inference to settle other GCC defaults (#224).
            let driver = unit
                .and_then(|u| u.gcc_driver)
                .or_else(|| unit_cl.and_then(ccdb::gcc_driver));
            let image_gcc = matches!(facts.compiler, target::Compiler::Gcc(..));
            if facts.compiler_by == target::CompilerBy::Image && driver.is_some_and(|gcc| gcc != image_gcc) {
                // A different driver contradicts the image-wide guess.
                facts.compiler = target::Compiler::Unknown;
            }
            if driver.unwrap_or(image_gcc && facts.compiler_by == target::CompilerBy::Image)
                && unit_cl
                    .or(opts.command_line.as_deref())
                    .is_some_and(target::gcc_strict_aliasing)
            {
                facts.aliasing = Some(FactSource::CommandLine);
                facts.char_array_typeless = target::gcc_char_array_typeless(facts.compiler, None);
            }
            return facts;
        }
        (r, given) => {
            if let Some(c) = given.filter(|c| *c != r) {
                facts.notes.push(format!(
                    "{file}: the image records {} for it, --compiler names {}: the record is taken",
                    r.name(),
                    c.name()
                ));
            }
            (r, FactSource::Recorded)
        }
    };
    facts.clang = matches!(compiler, target::Compiler::Clang(..));
    let target::Compiler::Gcc(major, ..) = compiler else {
        return facts;
    };
    facts.gcc = Some((major, csrc));
    facts.char_array_typeless = target::gcc_char_array_typeless(compiler, own.filter(|_| csrc == FactSource::Recorded));
    // GCC's c-cppbuiltin.cc defines this from targetm.atomic_test_and_set_trueval.
    // ARM uses the default value 1 from target.def in these releases.
    if (12..=16).contains(&major) {
        facts.atomic_trueval = Some(csrc);
    }
    if major >= 12 {
        facts.file_name = Some(csrc);
    }
    // The options: the unit's own records, else its compilation database entry, else
    // `--options`.
    let own_args: Option<Vec<&str>> = own
        .filter(|p| p.contains(" -"))
        .map(|p| p.split_whitespace().filter(|a| a.starts_with('-')).collect());
    let given: Vec<(&str, &[String])> = (unit_cl.map(|c| ("its compilation database entry", c)))
        .into_iter()
        .chain(opts.command_line.as_deref().map(|c| ("--options", c)))
        .collect();
    let (on, osrc) = match &own_args {
        Some(args) => {
            let on = target::gcc_strict_aliasing(args);
            for (what, cl) in &given {
                if target::gcc_strict_aliasing(cl) != on {
                    facts.notes.push(format!(
                        "{file}: its recorded options {} GCC's strict aliasing, {what} {}: the record is taken",
                        if on { "turn on" } else { "do not turn on" },
                        if on { "does not" } else { "does" }
                    ));
                }
            }
            facts.default_contract = target::gcc_default_contract(compiler, args);
            (on, FactSource::Recorded)
        }
        None => match given.first() {
            Some((_, cl)) => {
                facts.default_contract = target::gcc_default_contract(compiler, cl);
                (target::gcc_strict_aliasing(cl), FactSource::CommandLine)
            }
            None => return facts,
        },
    };
    if on {
        facts.aliasing = Some(if csrc == FactSource::CommandLine {
            FactSource::CommandLine
        } else {
            osrc
        });
    }
    facts
}

/// Drop the defaults for aliasing and contraction where functions may have options of
/// their own: an `optimize` attribute (`__attribute__((optimize("O1")))` builds that function
/// at `-O1`, without strict aliasing, whatever the unit's options; not one that names the
/// stack protector only, see `optimize_attribute`), or a pragma that sets
/// them (see `lex::Preprocessor::function_options`).  Then what the unit's options say is not
/// known to be what each function was built with.
fn own_options_only(mut facts: GccFacts, pp: &lex::Preprocessor, toks: &[lex::Token]) -> GccFacts {
    if optimize_attribute(toks) || pp.function_options {
        facts.aliasing = None;
        facts.default_contract = None;
        facts.reciprocal_math = ReciprocalMath::Off;
    }
    facts.optimize_unread = pp.aliasing_unread;
    facts
}

/// Whether the preprocessed tokens `toks` name `optimize` (`__optimize__`) inside an
/// attribute: in the parenthesised arguments of `__attribute__` (or `__attribute`), or
/// between `[[` and its `]]`.  Only there can the name be GCC's `optimize` attribute: an
/// attribute is written only in those two forms (GCC's manual, "Attribute Syntax"; C23
/// 6.7.13), and the tokens are those after preprocessing, so a macro that expands to one is
/// seen in its expansion.  Elsewhere the name is an ordinary identifier (a variable called
/// `optimize`, as MicroPython's compile.c has) and gives no function options of its own.
/// Nor does an `optimize` attribute whose operands name the stack protector only
/// (`__attribute__((optimize("no-stack-protector")))`): GCC changes what the operands name
/// and nothing else, as for the pragma, and clang ignores the attribute altogether.
/// The regions are taken generously: `[[` begins one wherever it stands (in C no
/// expression or declarator begins with `[`, so two in a row begin only an attribute), and
/// an unbalanced one runs to the end; a wider region only keeps strict aliasing out of more
/// units, which is the cautious side.
fn optimize_attribute(toks: &[lex::Token]) -> bool {
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        let gnu = t
            .ident()
            .is_some_and(|s| matches!(&**s, "__attribute__" | "__attribute"));
        let std = t.is_punct("[") && toks.get(i + 1).is_some_and(|n| n.is_punct("["));
        if !gnu && !std {
            i += 1;
            continue;
        }
        // The region: from the opening `(` (or the first `[`) to the token that balances it.
        let (open, close, mut j) = if gnu { ("(", ")", i + 1) } else { ("[", "]", i) };
        if !toks.get(j).is_some_and(|n| n.is_punct(open)) {
            // (`__attribute__` not followed by its arguments: no region, and the parser
            // refuses it.)
            i += 1;
            continue;
        }
        let mut depth = 0usize;
        while j < toks.len() {
            let u = &toks[j];
            if u.is_punct(open) {
                depth += 1;
            } else if u.is_punct(close) {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            } else if u.ident().is_some_and(|s| matches!(&**s, "optimize" | "__optimize__")) {
                // The operands: the parenthesised tokens that follow, as text.  Those
                // that name the stack protector only leave strict aliasing and
                // contraction the unit's (`target::gcc_optimize_keeps_unit_options`).
                let from = j + 1;
                let mut k = from;
                let mut inner = 0usize;
                while let Some(v) = toks.get(k) {
                    if v.is_punct("(") {
                        inner += 1;
                    } else if v.is_punct(")") {
                        inner = inner.saturating_sub(1);
                    }
                    if inner == 0 {
                        break;
                    }
                    k += 1;
                }
                let closed = toks.get(k).is_some_and(|v| v.is_punct(")")) && k > from;
                let operands: Vec<String> = toks[from..toks.len().min(k + 1)].iter().map(lex::Token::text).collect();
                if !closed || !target::gcc_optimize_keeps_unit_options(&operands.join(" ")) {
                    return true;
                }
                // (Past the operands: their closing parenthesis is not the region's.)
                j = k;
            }
            j += 1;
        }
        i = j + 1;
    }
    false
}

fn semantics(t: &target::Target, recorded: &target::Target, facts: &GccFacts) -> Semantics {
    // (Plain char's signedness changes how the source reads, as the predefined macros do:
    // from every option cverif knows of.)
    let signed_char = t.flags.as_ref().is_some_and(|f| f.signed_char);
    // What cverif was told that asks more of the binary than any build (`-fwrapv`,
    // `-fno-strict-aliasing`: every path is then held to one meaning) is taken: a proof
    // under it holds whatever the build did.  What would ask less is not.
    let given_wrapv = t.flags.as_ref().is_some_and(|f| f.wrapv);
    // Only an explicit -fno-strict-aliasing takes the effective-type rules (C11 6.5p7) out
    // of the language.  At -O1 or -Og GCC does not exploit them, but a program that breaks
    // them still has undefined behaviour there: excluding such paths is sound whatever the
    // binary does on them, as for any undefined behaviour.
    let off = |t: &target::Target| t.flags.as_ref().is_some_and(|f| f.strict_aliasing == Some(false));
    let strict_aliasing = !off(t) && !off(recorded);
    // (GCC's strict aliasing known to hold, from the command line where the image records
    // no options: then whether the unit was built with -fno-strict-aliasing is known too.)
    let gcc_aliasing = strict_aliasing && facts.aliasing.is_some();
    // `--options` (in `t`, where the unit records no options of its own) is the build's
    // whole command line, a fact about the build as records are (issue #132).  Without
    // `-fwrapv` signed overflow is undefined, whatever the compiler (it is the language's
    // own meaning, no compiler's default).  Strict aliasing is known where the command line
    // names it explicitly (`-fstrict-aliasing` last), whatever the compiler; GCC's default at
    // `-O2`, `-O3` and `-Os` only where the compiler is GCC (`facts`).  Neither is taken from
    // a command line that merely does not name `-fno-strict-aliasing`.
    // Whether a call of `printf` is a call of the compiler's built-in: of a unit whose
    // options are known (its own records, `--options`), what they say, each option being the
    // build's; of one cverif was only told is hosted or freestanding, that.
    let output_off = match (t.stdc_hosted, &t.flags) {
        (Some(false), _) => Some(ast::BuiltinMask::MAX),
        (_, Some(f)) if f.no_builtin => Some(ast::BuiltinMask::MAX),
        (_, Some(f)) => Some((f.no_builtins.iter()).fold(0, |m, n| {
            m | ast::output_builtin(n) | ast::string_builtin(n) | ast::alloc_builtin(n) | ast::memory_builtin(n)
        })),
        (Some(true), None) => Some(0),
        (None, None) => None,
    };
    let given = recorded.flags.is_none() && t.flags.is_some();
    let explicit_strict = given && t.flags.as_ref().is_some_and(|f| f.strict_aliasing == Some(true));
    match &recorded.flags {
        None => Semantics {
            wrapv: if given {
                Some(given_wrapv)
            } else {
                given_wrapv.then_some(true)
            },
            strict_aliasing,
            aliasing_known: !strict_aliasing || ((gcc_aliasing || explicit_strict) && !facts.optimize_unread),
            signed_char,
            short_wchar: t.short_wchar,
            ssp: None,
            gcc_aliasing,
            output_off,
        },
        Some(f) => Semantics {
            wrapv: Some(f.wrapv || given_wrapv),
            signed_char,
            short_wchar: t.short_wchar,
            // (The stack protector is what the unit's own records say: what --options says
            // of it is a claim about the build, not taken.)
            ssp: Some(f.stack_protector),
            strict_aliasing,
            // (But for a pragma that may have turned the rule off for some functions.)
            aliasing_known: !strict_aliasing || !facts.optimize_unread,
            gcc_aliasing,
            output_off,
        },
    }
}

/// A unit built with options that change the meaning of its source in a way cverif does
/// not model: refused.
fn unsupported_options(t: &target::Target) -> Result<(), String> {
    let Some(f) = &t.flags else { return Ok(()) };
    let what = if f.trapv {
        "-ftrapv (signed overflow traps), which cverif does not model"
    } else if f.wrapv_pointer {
        // (Pointer arithmetic that wraps around the address space is defined: what cverif
        // assumes of pointers formed by arithmetic, that they stay above the pointer they
        // were formed from and are not null, is not true of it.)
        "-fwrapv-pointer or -fno-strict-overflow (pointer arithmetic wraps around), which cverif does not model"
    } else if f.pack_struct_unread {
        // (GCC keeps `-fpack-struct` and `-fpack-struct=N` apart and obeys both, clang
        // takes the last; clang takes a value GCC rejects.)
        "more than one option of the -fpack-struct family, or -fpack-struct=N with N other than 1, 2, 4, 8 or 16, which cverif does not model"
    } else if f.keep_null_pointer_checks {
        // (An object may lie at address 0: what cverif assumes of a pointer that is
        // dereferenced, that it is not null, is not true of it.)
        "-fno-delete-null-pointer-checks (a null pointer may be dereferenced), which cverif does not model"
    } else {
        return Ok(());
    };
    Err(format!("the unit was built with {what}"))
}

/// How the unit's `-fpack-struct` (among its options `t`: recorded, or given to cverif) lays
/// out its structures: GCC and clang differ (see `parse::PackStruct`), so the compiler that
/// built the unit must be known, by its own records or `--compiler` (`facts`); otherwise
/// the unit is refused.  Without the option, or where the unit's options are not known,
/// structures are laid out as the ABI says, as for `-fshort-wchar`.
fn pack_struct(t: &target::Target, facts: &GccFacts) -> Result<parse::PackStruct, String> {
    let Some(n) = t.flags.as_ref().and_then(|f| f.pack_struct) else {
        return Ok(parse::PackStruct::No);
    };
    Ok(match (facts.gcc.is_some(), facts.clang, n) {
        (true, _, 0) => parse::PackStruct::GccAll,
        (true, _, n) => parse::PackStruct::Gcc(n),
        (_, true, n) => parse::PackStruct::Clang(n.max(1)),
        _ => {
            return Err(
                "the unit was built with -fpack-struct, which GCC and clang read differently, and the \
                        compiler that built it is not known: name it with --compiler"
                    .to_string(),
            );
        }
    })
}

/// Whether the constants of an enumeration keep type `int` one by one (see
/// `ast::Program::per_value_enum_consts`), in a unit `compiler` built: GCC before 13 does;
/// not known of a compiler not identified.
fn per_value_enum_consts(compiler: target::Compiler) -> Option<bool> {
    match compiler {
        target::Compiler::Gcc(a, ..) => Some(a < 13),
        target::Compiler::Clang(..) => Some(false),
        target::Compiler::Unknown => None,
    }
}

/// The compiler whose convention GNU vectors follow in calls (`ast::VectorCalls`), in a
/// program whose C units `compilers` built: the one family where every unit's is of it (a
/// call crosses units), else not known.
fn vector_calls(mut compilers: impl Iterator<Item = target::Compiler>) -> ast::VectorCalls {
    let family = |c: target::Compiler| match c {
        target::Compiler::Gcc(..) => ast::VectorCalls::Gcc,
        target::Compiler::Clang(..) => ast::VectorCalls::Clang,
        target::Compiler::Unknown => ast::VectorCalls::Unknown,
    };
    let first = compilers.next().map_or(ast::VectorCalls::Unknown, family);
    if compilers.all(|c| family(c) == first) {
        first
    } else {
        ast::VectorCalls::Unknown
    }
}

/// Parse one translation unit given as text (`name` is what messages call it).
pub fn parse_text(name: &str, src: &str, opts: &Options) -> Result<ast::Program, String> {
    if Path::new(name).extension().is_some_and(|e| e == "rs") {
        return rust_text(name, src, opts);
    }
    // (No compile unit is known to be this text's: only what cverif was told.)
    let facts = gcc_facts(Path::new(name), None, None, opts);
    let by = |compiler: target::Compiler| {
        let mut t = opts.target.clone();
        (t.compiler, t.compiler_by) = (compiler, facts.compiler_by);
        opts.told(&t)
    };
    let target = by(facts.compiler);
    let assumed = facts.compiler_by == target::CompilerBy::Image && facts.compiler != target::Compiler::Unknown;
    let unidentified = assumed.then(|| by(target::Compiler::Unknown));
    unsupported_options(&target)?;
    let packing = pack_struct(&target, &facts)?;
    let pool = lex::TokPool::default();
    let preprocess = |_: usize, atoms: &lex::Atoms, flips: lex::Dep| -> Result<Pre, Fail> {
        let mut pp = lex::Preprocessor::new(Vec::new(), &facts.predefines(&target), &[]).map_err(|e| Fail {
            at: None,
            msg: fmt_err(&[], &e),
            infeasible: None,
        })?;
        pp.set_file_name_macro(target.has_file_name_macro() || facts.file_name.is_some());
        pp.set_file_name_known(facts.file_name.is_some());
        pp.set_unit_gcc(facts.sanitizer_gcc());
        pp.set_target_queries(&target);
        if let Some(u) = &unidentified {
            pp.set_compiler_names(compiler_names(&facts, &target, u));
        }
        pp.set_reading(atoms.clone(), flips);
        let toks = pp.preprocess_text(Path::new(name), src).map_err(|e| Fail {
            at: Some(0),
            msg: fmt_err(&pp.files, &e),
            infeasible: pp.infeasible(),
        })?;
        let mut facts = own_options_only(facts.clone(), &pp, &toks);
        facts.compiler_assumed = rests_on_assumed(&facts, &pp, &toks, false);
        let contract = if pp.fp_contract_off {
            Some(FpContract::Off)
        } else {
            given_contract(None, opts, &target).or(facts.default_contract)
        };
        Ok(Pre {
            rust: None,
            sem: semantics(&target, &opts.target, &facts),
            facts,
            toks: pool.store(toks),
            files: pp.files.clone(),
            auto_fill: None,
            pack_struct: packing,
            contract,
            atoms: pp.atoms().clone(),
            name_dep: pp.name_deps().clone(),
            unit_dep: pp.unit_dep(),
            derived: pp.derived().clone(),
            weak_names: pp.weak_names().clone(),
            hints: pp.hints().to_vec(),
            iso: iso_recorded(&opts.target).map(|v| (v, FactSource::Recorded)),
        })
    };
    let (name_owned, opts_owned) = (name.to_string(), opts.clone());
    let assemble = move |pres: &[&Pre], keep: Option<&lex::TokPool>| -> Assembled {
        let (name, opts) = (&name_owned, &opts_owned);
        let pre = pres[0];
        let mut prog = ast::Program::new();
        opts.set_library_mode(&mut prog);
        prog.int_enums = opts.short_enums == Some(false);
        pre.set_decl_options(&mut prog);
        prog.vector_calls = vector_calls([pre.facts.compiler].into_iter());
        let mut externs = parse::Externs::default();
        prog.files = pre.files.iter().map(|f| f.display().to_string()).collect();
        let decls = parse::parse_unit_decls(&mut prog, &mut externs, pre.toks.to_vec(), None)
            .map_err(|e| vec![(Some(0), fmt_err(&pre.files, &e))])?;
        pre.weak_names.iter().for_each(|n| prog.weak_pragma(n));
        let mut facts = pre.facts.clone();
        facts.compiler_assumed |= std::mem::take(&mut prog.enum_rule_used) && assumed;
        prog.units.push(name.to_string());
        prog.unit_fp_contract
            .push(pre.contract.unwrap_or(guessed_contract(&pre.facts)));
        prog.unit_fp_contract_guessed.push(pre.contract.is_none());
        prog.unit_wrapv.push(pre.sem.wrapv);
        prog.unit_ssp.push(pre.sem.ssp);
        prog.unit_output_off.push(pre.sem.output_off);
        prog.unit_untyped
            .push((!pre.sem.strict_aliasing).then_some(ast::Untyped::Options));
        // (A function an `optimize` attribute or pragma has GCC build without the rule, in a
        // unit that is not known to be GCC's: clang ignores both, so whether the unit's
        // code is under the rule is not known.  See `Program::optimize_untyped`.)
        let asked = facts.gcc.is_none() && prog.unit_optimizes_untyped(prog.unit_untyped.len() as u16 - 1);
        prog.unit_aliasing_guessed
            .push(!pre.sem.aliasing_known || (pre.sem.strict_aliasing && asked));
        prog.unit_gcc_aliasing.push(pre.sem.gcc_aliasing);
        prog.unit_gcc_facts.push(facts);
        prog.func_unit.resize(prog.funcs.len(), 0);
        prog.global_unit.resize(prog.globals.len(), 0);
        Ok((prog, keep.map(|pool| kept_decls(decls, pool)).into_iter().collect()))
    };
    let names = opts.image_names.clone();
    with_readings(
        1,
        &preprocess,
        &pool,
        std::sync::Arc::new(assemble),
        &[None],
        names.as_deref(),
    )
    .map_err(|mut e| e.swap_remove(0).1)
}

/// Parse the units, failing with the first error, or (`all`) with every unit's failure to
/// preprocess at once.
fn parse_units_collect(
    paths: &[PathBuf],
    opts: &Options,
    all: bool,
    rust: &crate::rust::files::Inputs,
) -> Result<ast::Program, Vec<(Option<usize>, String)>> {
    // (The parser asks how much of the stack is left: see `parse::Parser::nested`.)
    let _stack = crate::verify::main_stack();
    let global_defs: Vec<(String, Option<String>)> = opts
        .defines
        .iter()
        .map(|(k, v)| (k.clone(), Some(v.clone())))
        .chain(opts.undefines.iter().map(|k| (k.clone(), None)))
        .collect();
    let none = UnitOptions::default();
    // Preprocessing a unit depends on nothing but the unit: all of them at once.  Parsing
    // then goes file by file in the order given, as the units share one program.
    let pool = lex::TokPool::default();
    let preprocess = |index: usize, atoms: &lex::Atoms, flips: lex::Dep| -> Result<Pre, Fail> {
        let path = &paths[index];
        if let Some(sources) = rust.get(path) {
            return sources.clone().map(Pre::rust).map_err(|msg| Fail {
                at: Some(index),
                msg,
                infeasible: None,
            });
        }
        let unit = (opts.per_file.iter())
            .find(|(p, _)| p == path)
            .map_or(&none, |(_, u)| u);
        // How `__FILE__` names files: as the build named them.  A compilation database
        // gives the name itself (the file is read under it, from the unit's directory);
        // otherwise the unit's compile unit does (`DW_AT_name`), and headers under the same
        // tree are named from its root as the build would.  Prefix maps the build used
        // apply to those names; cverif's own ones to the names as read, and they win.
        let mut names = lex::FileNames {
            own_maps: opts.prefix_maps.clone(),
            ..Default::default()
        };
        let own = target::unit_producer(&opts.units, path);
        let facts = gcc_facts(path, own, Some(unit), opts);
        if let Some(producer) = own {
            names.build_maps = target::producer_prefix_maps(producer);
        }
        names.build_maps.extend(unit.prefix_maps.iter().cloned());
        if unit.file.is_none()
            && let Some(given) = target::unit_name(&opts.units, path)
        {
            names.main = Some((path.clone(), given.to_string()));
        }
        // The predefined macros of the unit's target, as built by `compiler`: what the image
        // says as a whole, what the unit's own compile unit records, what cverif was told,
        // what the unit's own command line says; later ones win.  With (first) what the
        // unit's own records say, before what cverif was told of every unit.
        let targets = |compiler: target::Compiler| -> (target::Target, target::Target) {
            let mut target = opts.target.clone();
            (target.compiler, target.compiler_by) = (compiler, facts.compiler_by);
            target = match own {
                Some(producer) => target.for_unit(producer),
                // A file whose compile unit is not found (built without -g, or one the link
                // left out): what the image's other units record is not known to be its
                // options.  (Not even where they all agree: what a unit declares is shared
                // with the others, so a unit read otherwise than it was compiled could change
                // how they are read, an asm label or a type, even if its own code is not in
                // the image.)
                None => target.without_records(),
            };
            let recorded = match &unit.command_line {
                Some(cl) => {
                    let mut t = target.with_command_line(cl);
                    given_facts(&mut t, cl);
                    t
                }
                None => target.clone(),
            };
            let mut target = opts.told(&target);
            if let Some(cl) = &unit.command_line {
                target = target.with_command_line(cl);
                given_facts(&mut target, cl);
            }
            if let Some(v) = unit.std {
                (target.stdc_version, target.std_known) = (v, true);
            }
            if let Some(s) = unit.strict_ansi {
                (target.strict_ansi, target.strict_ansi_known) = (s, true);
            }
            if unit.hosted.is_some() {
                (target.hosted, target.stdc_hosted) = (unit.hosted, unit.hosted);
            }
            (recorded, target)
        };
        let (recorded, target) = targets(facts.compiler);
        let assumed = facts.compiler_by == target::CompilerBy::Image && facts.compiler != target::Compiler::Unknown;
        let mut defs: Vec<(String, Option<String>)> = Vec::new();
        // (Bad options of cverif's own are no unit's fault.)
        let at = (!std::ptr::eq(unit, &none)).then_some(index);
        let fail = |at: Option<usize>, msg: String| Fail {
            at,
            msg,
            infeasible: None,
        };
        unsupported_options(&target).map_err(|e| fail(Some(index), e))?;
        let packing = pack_struct(&target, &facts).map_err(|e| fail(Some(index), e))?;
        // What the compiler stores in locals declared without an initialiser: the unit's
        // own command line, else cverif's option, else the unit's records.
        let auto_init = (unit.auto_var_init.as_ref())
            .or(opts.auto_var_init.as_ref())
            .or(target.auto_var_init.as_ref());
        if auto_init == Some(&AutoVarInit::Pattern) && target.compiler == target::Compiler::Unknown {
            return Err(fail(
                Some(index),
                "the unit was built with -ftrivial-auto-var-init=pattern, whose bytes are the compiler's choice \
                 (GCC's 0xFE, clang's 0xFF), and the compiler that built it is not known: name it with --compiler"
                    .to_string(),
            ));
        }
        let auto_fill = auto_init.and_then(|i| target.auto_fill(i));
        // Whether the compiler may contract floating-point expressions: likewise, else not
        // known (see `given_contract`).
        let contract = given_contract(unit.fp_contract, opts, &target);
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
        let mut pp =
            lex::Preprocessor::new(dirs, &facts.predefines(&target), &defs).map_err(|e| fail(at, fmt_err(&[], &e)))?;
        pp.set_file_name_macro(target.has_file_name_macro() || facts.file_name.is_some());
        pp.set_file_name_known(facts.file_name.is_some());
        pp.set_unit_gcc(facts.sanitizer_gcc());
        pp.set_target_queries(&target);
        if assumed {
            pp.set_compiler_names(compiler_names(&facts, &target, &targets(target::Compiler::Unknown).1));
        }
        pp.set_reading(atoms.clone(), flips);
        pp.set_file_names(names);
        pp.set_quote_dirs(unit.quote_dirs.clone());
        if let Some(d) = &unit.directory {
            pp.set_work_dir(d.clone());
        }
        let pfail = |pp: &lex::Preprocessor, e: &lex::CError| Fail {
            at: Some(index),
            msg: fmt_err(&pp.files, e),
            infeasible: pp.infeasible(),
        };
        pp.macro_files(&unit.macro_includes).map_err(|e| pfail(&pp, &e))?;
        let toks = pp
            .preprocess_file(unit.file.as_ref().unwrap_or(path), &forced)
            .map_err(|e| pfail(&pp, &e))?;
        // (`#pragma STDC FP_CONTRACT OFF` anywhere in the unit turns contraction off for all
        // of it: more than the pragma's scope, which only makes proofs harder.)
        let mut facts = own_options_only(facts, &pp, &toks);
        facts.compiler_assumed = rests_on_assumed(&facts, &pp, &toks, auto_fill.is_some());
        let contract = if pp.fp_contract_off {
            Some(FpContract::Off)
        } else {
            contract.or(facts.default_contract)
        };
        Ok(Pre {
            rust: None,
            toks: pool.store(toks),
            files: pp.files.clone(),
            auto_fill,
            pack_struct: packing,
            contract,
            sem: semantics(&target, &recorded, &facts),
            atoms: pp.atoms().clone(),
            name_dep: pp.name_deps().clone(),
            unit_dep: pp.unit_dep(),
            derived: pp.derived().clone(),
            weak_names: pp.weak_names().clone(),
            hints: pp.hints().to_vec(),
            iso: iso_known(&recorded, &target),
            facts,
        })
    };
    // (Units whose producer records their options, the same: the same compiler with the same
    // options answered the queries of each alike.  A unit whose producer records the
    // compiler but not its options, with the command line cverif was told it was built with
    // (its compilation database entry, else `--options`, with what else cverif was told of
    // its language), is grouped by those: a command line given to cverif is a fact about
    // the build, as the records are.)
    let groups: Vec<Option<String>> = (paths.iter())
        .map(|p| {
            let producer = target::unit_producer(&opts.units, p)?;
            if producer.contains(" -") {
                return Some(producer.to_string());
            }
            let unit = (opts.per_file.iter()).find(|(q, _)| q == p).map_or(&none, |(_, u)| u);
            let cl = unit.command_line.as_ref().or(opts.command_line.as_ref())?;
            Some(format!(
                "{producer}\n{cl:?}\n{:?}",
                (
                    opts.std,
                    opts.strict_ansi,
                    opts.hosted,
                    unit.std,
                    unit.strict_ansi,
                    unit.hosted
                )
            ))
        })
        .collect();
    let names = opts.image_names.clone();
    let (paths_owned, opts_owned) = (paths.to_vec(), opts.clone());
    let assemble = move |pres: &[&Pre], keep: Option<&lex::TokPool>| assemble(&paths_owned, &opts_owned, pres, keep);
    let mut prog = with_readings(
        paths.len(),
        &preprocess,
        &pool,
        std::sync::Arc::new(assemble),
        &groups,
        names.as_deref(),
    )
    .map_err(|e| if all { e } else { vec![e[0].clone()] })?;
    if let Some(why) = recorded_types_differ(&prog, &opts.units) {
        for (f, func) in prog.funcs.iter().enumerate() {
            if func.body.is_some() {
                prog.not_sure.push((f as u32, why.clone()));
            }
        }
    }
    Ok(prog)
}

/// Runs `read` on `workers` threads at once and returns when all of them have: each takes
/// the next unit until none is left, so any number of them reads every unit.
///
/// The system may refuse a thread (a limit on the threads or on the memory of the
/// process).  That is no defect of the front end: the units are read by the threads that
/// started, and by the calling thread where none did.  (For tests:
/// `CVERIF_TEST_NO_READER_THREAD` refuses every one of them, as the system does.)
fn on_readers(workers: usize, read: impl Fn() + Sync) {
    let refused = std::env::var_os("CVERIF_TEST_NO_READER_THREAD").is_some();
    std::thread::scope(|scope| {
        // (Each says what stack it has, for what asks how much of it is left: the conditions
        // of `#if`, see `lex`.  It has the stack a thread has when none is asked for.)
        let started = (0..workers)
            .take_while(|&i| !refused && crate::verify::reader_thread(i).spawn_scoped(scope, &read).is_ok())
            .count();
        if started == 0 {
            read();
        }
    });
}

/// Where the image's debug information records a file-scope type name (`int32_t`,
/// `mp_int_t`...) as an integer type that the source, as read, gives another type (`long`
/// where it reads `int`, another size or signedness), and every unit that records the name
/// agrees: the source was not read as the compiler read it (its type macros, a header):
/// what says so.  Then no function is proved (each is UNSUPPORTED): the types decide which
/// accesses may meet, the conversions, the arithmetic.
///
/// Where the program reads `long` as `int` (`Program::distinct_long`: the compiler of some
/// unit is not identified) the two are one type of the model, by cverif's choice and not
/// by a misreading of the source: a name recorded as `long` and read as `int` is then no
/// difference.  (A unit whose own compiler is identified is read so too, which is a wider
/// reading than its compiler's: see `Program::long_as_int_though_told` for what that makes
/// of its results.)
fn recorded_types_differ(prog: &ast::Program, units: &[crate::lines::CompUnit]) -> Option<String> {
    use std::collections::BTreeMap;
    // name -> (size, unsigned, a 4-byte long), where every unit that records it agrees.
    let mut rec: BTreeMap<&str, Option<(u32, bool, bool)>> = BTreeMap::new();
    for u in units {
        for (name, base, size, enc) in &u.typedefs {
            let t = target::c_integer_type(base, *size, *enc).map(|s| {
                (
                    u32::from(*size),
                    s.contains("unsigned") || s == "char",
                    *size == 4 && s.starts_with("long"),
                )
            });
            let e = rec.entry(name.as_str()).or_insert(t);
            if *e != t {
                *e = None;
            }
        }
    }
    for (name, want) in rec {
        let Some((size, unsigned, long)) = want else { continue };
        let Some(types) = prog.typedefs.get(name) else { continue };
        // (One type for the name in every unit: a name units define otherwise is not
        // compared.)
        let [t] = types.iter().copied().collect::<Vec<_>>()[..] else {
            continue;
        };
        let got = match prog.ty(prog.unqual(t)) {
            ast::Type::Int {
                size: s,
                signed,
                long: l,
            } => (u32::from(*s), !*signed, *s == 4 && *l),
            _ => continue,
        };
        if got != (size, unsigned, long) {
            if !prog.distinct_long && (got.0, got.1) == (size, unsigned) {
                continue;
            }
            let say = |(s, u, l): (u32, bool, bool)| {
                format!(
                    "{}{}",
                    if u { "an unsigned " } else { "a signed " },
                    match (s, l) {
                        (4, true) => "long".to_string(),
                        (4, false) => "int".to_string(),
                        _ => format!("{}-byte integer", s),
                    }
                )
            };
            return Some(format!(
                "the image's debug information says `{name}` is {}, the source as read says {}: it was not read as the compiler read it",
                say((size, unsigned, long)),
                say(got)
            ));
        }
    }
    None
}

/// What [`assemble`] gives: the program, and each unit's external declarations.
type Assembled = Result<(ast::Program, Vec<Decls>), Vec<(Option<usize>, String)>>;

/// The external declarations of a unit as parsed (see `parse::UnitDecls`), its tokens apart:
/// held in runs shared with the other units' (see `lex::Toks`).
type Decls = (parse::UnitDecls, lex::Toks);

fn kept_decls(mut decls: parse::UnitDecls, pool: &lex::TokPool) -> Decls {
    let toks = pool.store(std::mem::take(&mut decls.toks));
    (decls, toks)
}

/// The type of [`assemble`].
/// (With a pool, also each unit's declarations, their tokens stored there: what the readings
/// of the unit are compared with.)
type Assemble = dyn Fn(&[&Pre], Option<&lex::TokPool>) -> Assembled
    + Send
    + Sync
    + std::panic::RefUnwindSafe
    + std::panic::UnwindSafe;

/// The program of `n` units: each read first as `preprocess` reads it with no not_sure
/// answer flipped (or, where that stops at `#error`, the first reading that does not), then
/// under every other reading its functions need (see `readings`).  `assemble` makes the
/// program of the units read so.
fn with_readings(
    n: usize,
    preprocess: &(dyn Fn(usize, &lex::Atoms, lex::Dep) -> Result<Pre, Fail> + Sync),
    pool: &lex::TokPool,
    assemble: std::sync::Arc<Assemble>,
    groups: &[Option<String>],
    image_names: Option<&ImageNames>,
) -> Result<ast::Program, Vec<(Option<usize>, String)>> {
    // The first reading of a unit: no atom flipped, or (where that stops at `#error`) the
    // first of the readings that flip those the `#error` depended on that does not.
    let first = |index: usize| -> Result<(Pre, lex::Dep), (Option<usize>, String)> {
        let atoms = lex::Atoms::default();
        let e = match preprocess(index, &atoms, 0) {
            Ok(p) => return Ok((p, 0)),
            Err(e) => e,
        };
        let Some(d) = e.infeasible else {
            return Err((e.at, e.msg));
        };
        let mut d = d & !lex::DEP_MANY;
        let mut tried = 0;
        loop {
            let mut s = d;
            let mut grew = false;
            while s != 0 && tried < 64 {
                tried += 1;
                match preprocess(index, &atoms, s) {
                    Ok(p) => return Ok((p, s)),
                    Err(f) => {
                        if let Some(more) = f.infeasible
                            && more & !lex::DEP_MANY & !d != 0
                        {
                            d |= more & !lex::DEP_MANY;
                            grew = true;
                        }
                    }
                }
                s = (s - 1) & d;
            }
            if !grew || tried >= 64 {
                return Err((e.at, e.msg));
            }
        }
    };
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8)
        .min(n.max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    type Read = Result<(Pre, lex::Dep), (Option<usize>, String)>;
    let done: Vec<std::sync::Mutex<Option<Read>>> = (0..n).map(|_| std::sync::Mutex::new(None)).collect();
    on_readers(workers, || {
        loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if i >= n {
                break;
            }
            // (Under a limit on memory, fewer units at once: see `mem::admit_reading`.)
            let _reading = crate::mem::admit_reading();
            *done[i].lock().unwrap() = Some(first(i));
        }
    });
    let done: Vec<Read> = (done.into_iter())
        .map(|d| d.into_inner().unwrap().expect("every unit was preprocessed"))
        .collect();
    let fails: Vec<(Option<usize>, String)> = done.iter().filter_map(|d| d.as_ref().err().cloned()).collect();
    if !fails.is_empty() {
        return Err(fails);
    }
    let firsts: Vec<(std::sync::Arc<Pre>, lex::Dep)> = (done.into_iter())
        .filter_map(Result::ok)
        .map(|(p, d)| (std::sync::Arc::new(p), d))
        .collect();
    let pres: Vec<&Pre> = firsts.iter().map(|p| &*p.0).collect();
    // (A unit whose first reading cannot be read: what would decide its not_sure answers,
    // which the reading may be wrong about.  Words only.)
    let (mut prog, decls) = assemble(&pres, Some(pool)).map_err(|fails| {
        (fails.into_iter())
            .map(|(at, msg)| match at.and_then(|i| firsts.get(i)) {
                Some((p, _)) if !p.hints.is_empty() => (
                    at,
                    format!(
                        "{msg}, as cverif first reads what only the compiler knows, which is not_sure here{}",
                        readings::hint_of(&p.hints, !0)
                    ),
                ),
                _ => (at, msg),
            })
            .collect::<Vec<_>>()
    })?;
    if std::env::var_os("CVERIF_DEBUG_READINGS").is_some() {
        for (i, (p, b)) in firsts.iter().enumerate() {
            eprintln!(
                "readings: unit {i}: first reading flips {b:x}: {} atoms",
                p.atoms.keys.len()
            );
        }
    }
    if firsts.iter().all(|(p, _)| p.atoms.keys.is_empty()) {
        return Ok(prog);
    }
    // The readings each unit's functions and objects need, all units at once.
    let parse = move |_: usize, pre: &Pre| -> Result<(parse::UnitDecls, ast::Program), String> {
        let mut p = ast::Program::new();
        let mut externs = parse::Externs::default();
        p.int_enums = prog.int_enums;
        p.distinct_long = prog.distinct_long;
        p.vector_calls = prog.vector_calls;
        pre.set_decl_options(&mut p);
        let d = parse::parse_unit_decls(&mut p, &mut externs, pre.toks.to_vec(), pre.auto_fill)
            .map_err(|e| fmt_err(&pre.files, &e))?;
        pre.weak_names.iter().for_each(|n| p.weak_pragma(n));
        Ok((d, p))
    };
    type Names = Vec<std::sync::Arc<str>>;
    let names = |u: usize| -> (Names, Names, Names) {
        let unit = Some(u as u16);
        let funcs = (prog.funcs.iter().enumerate())
            .filter(|(f, func)| func.body.is_some() && prog.func_def_unit.get(*f).copied().flatten() == unit)
            .map(|(_, func)| func.name.clone());
        let objects = (prog.globals.iter().enumerate())
            .filter(|(g, glob)| glob.defined && prog.global_unit.get(*g).copied() == unit)
            .map(|(_, glob)| glob.name.clone());
        let statics = (prog.globals.iter().enumerate())
            .filter(|(g, glob)| glob.is_static && prog.global_unit.get(*g).copied() == unit)
            .map(|(_, glob)| glob.name.clone())
            .collect();
        (funcs.collect(), objects.collect(), statics)
    };
    let refutations = readings::Refutations::default();
    // Each reader takes ownership of the declarations for its unit.
    // Once compared, they need not live until the last unit finishes.
    let units = std::sync::Mutex::new(decls.into_iter().enumerate());
    let explored: Vec<std::sync::Mutex<Option<readings::Explored>>> =
        (0..n).map(|_| std::sync::Mutex::new(None)).collect();
    on_readers(workers, || {
        loop {
            let Some((i, decls)) = units.lock().unwrap().next() else {
                break;
            };
            let _reading = crate::mem::admit_reading();
            let (pre, base) = &firsts[i];
            let e = if pre.atoms.keys.is_empty() {
                readings::Explored {
                    base: *base,
                    atoms: pre.atoms.clone(),
                    others: Vec::new(),
                    unsupported: Vec::new(),
                    failures: Vec::new(),
                    refuted: Vec::new(),
                    deps: Default::default(),
                    hints: Vec::new(),
                }
            } else {
                let (funcs, objects, statics) = names(i);
                readings::explore(
                    i,
                    pre,
                    *base,
                    decls,
                    &funcs,
                    &objects,
                    &statics,
                    preprocess,
                    &parse,
                    image_names,
                    &refutations,
                    groups.get(i).and_then(Option::as_ref),
                )
            };
            *explored[i].lock().unwrap() = Some(e);
        }
    });
    drop(units);
    pool.clear();
    crate::timing::mark("explore source readings");
    let mut explored: Vec<readings::Explored> = (explored.into_iter())
        .map(|e| e.into_inner().unwrap().expect("every unit was explored"))
        .collect();
    readings::finish(&mut explored, groups);
    let base: Vec<std::sync::Arc<Pre>> = firsts.iter().map(|p| p.0.clone()).collect();
    let assemble_with = move |others: &[(usize, std::sync::Arc<Pre>)]| -> Result<ast::Program, String> {
        let mut these: Vec<&Pre> = base.iter().map(|p| &**p).collect();
        for (u, p) in others {
            these[*u] = p;
        }
        assemble(&these, None)
            .map(|(p, _)| p)
            .map_err(|e| e.into_iter().map(|f| f.1).collect::<Vec<_>>().join("; "))
    };
    let (readings, not_sure) = readings::plan(&prog, &explored, std::sync::Arc::new(assemble_with));
    prog.readings = readings.into();
    prog.not_sure = not_sure;
    for (i, g) in prog.globals.iter().enumerate() {
        if g.defined
            && let Some(e) = prog.global_unit.get(i).and_then(|&u| explored.get(u as usize))
            && let Some((_, why)) = e.unsupported.iter().find(|(name, _)| *name == g.name)
        {
            prog.not_sure_data.push((i, why.clone()));
        }
    }
    // (A function the first reading cannot read, whose source depends on not_sure answers:
    // the results say which reading that is, and what would decide them.  Words only.)
    for (f, func) in prog.funcs.iter_mut().enumerate() {
        let Some(e) = (prog.func_def_unit.get(f).copied().flatten()).and_then(|u| explored.get(usize::from(u))) else {
            continue;
        };
        let d = e.deps.get(&func.name).copied().unwrap_or(0) & !lex::DEP_MANY;
        if let Some(why) = &mut func.unsupported
            && d != 0
            && !func.opaque
            && !why.starts_with("not_sure")
        {
            *why = format!(
                "not_sure: where {}, cverif cannot read the source: {why}{}",
                e.atoms.describe(d, e.base),
                readings::hint_of(&e.hints, d)
            );
        }
    }
    Ok(prog)
}

/// Why a unit could not be read: the file at fault (none where cverif's own options are),
/// the message, and whether it stopped at an `#error` that depends on these not_sure answers
/// (no compiler read it so).
struct Fail {
    at: Option<usize>,
    msg: String,
    infeasible: Option<lex::Dep>,
}

/// One preprocessed unit: its tokens and what the reading found.
struct Pre {
    // Rust units have no C tokens or alternative preprocessor readings.
    // Keep the source for reassembly when a C unit has another reading.
    rust: Option<std::sync::Arc<crate::rust::files::CrateFiles>>,
    toks: lex::Toks,
    files: Vec<PathBuf>,
    auto_fill: Option<(u8, bool)>,
    /// What `-fpack-struct` among the unit's options makes of its structures.
    pack_struct: parse::PackStruct,
    /// Whether the unit's floating-point expressions may be contracted, where something
    /// says (see `given_contract`).
    contract: Option<FpContract>,
    sem: Semantics,
    /// The not_sure answers of the unit met so far (see `lex::Atoms`), what names depend on
    /// beyond their tokens, and what the whole unit depends on.
    atoms: lex::Atoms,
    name_dep: std::collections::HashMap<std::sync::Arc<str>, lex::Dep>,
    unit_dep: lex::Dep,
    /// See `lex::Preprocessor::derived` and `weak_names`.
    derived: std::collections::HashMap<usize, (String, lex::Dep)>,
    weak_names: std::collections::HashSet<String>,
    /// What would decide some of the not_sure answers (see `lex::Preprocessor::hints`).
    hints: Vec<(String, lex::Dep)>,
    /// The unit's `__STDC_VERSION__` (0 for C90) where its own records, or what cverif was
    /// told of it, say it was built in a strict ISO mode (`-std=c99`, not `-std=gnu99`), with
    /// which of the two said so: see `readings::missing_call`.
    iso: Option<(u32, FactSource)>,
    /// What is known of the unit's compiler beyond its records (see `GccFacts`).
    facts: GccFacts,
}

impl Pre {
    /// Declaration parsing needs the same unit-specific rules in every
    /// reading, including the separate programs used to explore alternatives.
    fn set_decl_options(&self, prog: &mut ast::Program) {
        prog.signed_char = self.sem.signed_char;
        prog.short_wchar = self.sem.short_wchar;
        prog.pack_struct = self.pack_struct;
        prog.per_value_enum_consts = per_value_enum_consts(self.facts.compiler);
        prog.parsed_by = self.facts.compiler;
    }

    fn rust(src: std::sync::Arc<crate::rust::files::CrateFiles>) -> Self {
        Self {
            // Rust paths belong to the complete module set at assembly.
            files: Vec::new(),
            rust: Some(src),
            toks: lex::Toks::default(),
            auto_fill: None,
            pack_struct: parse::PackStruct::No,
            contract: Some(FpContract::Off),
            sem: Semantics {
                wrapv: Some(true),
                strict_aliasing: true,
                aliasing_known: true,
                signed_char: false,
                short_wchar: false,
                ssp: None,
                gcc_aliasing: false,
                output_off: None,
            },
            atoms: Default::default(),
            name_dep: Default::default(),
            unit_dep: 0,
            derived: Default::default(),
            weak_names: Default::default(),
            hints: Vec::new(),
            iso: None,
            facts: GccFacts::default(),
        }
    }
}

/// Assemble a single Rust unit using the same file and unit numbering as for mixed programs.
pub(crate) fn rust_text(name: &str, src: &str, opts: &Options) -> Result<ast::Program, String> {
    let path = Path::new(name);
    let source = crate::rust::files::Source::root(path, src);
    let sources = crate::rust::files::CrateFiles::new(vec![source], false);
    assemble(&[path.into()], opts, &[&Pre::rust(std::sync::Arc::new(sources))], None)
        .map(|(prog, _)| prog)
        .map_err(|mut errors| errors.swap_remove(0).1)
}

/// The program of the units `pres` (preprocessed, in the order of `paths`).
fn assemble(paths: &[PathBuf], opts: &Options, pres: &[&Pre], keep: Option<&lex::TokPool>) -> Assembled {
    if !opts.rust.layouts.is_empty() {
        if opts.rust_targets.is_empty() {
            if pres.iter().filter(|p| p.rust.is_some()).count() != 1 {
                return Err(vec![(None, "--rust-layout requires one standalone Rust crate".into())]);
            }
        } else {
            opts.rust
                .check_cargo_layouts(&opts.rust_targets, |path| {
                    paths.iter().zip(pres).any(|(p, pre)| p == path && pre.rust.is_some())
                })
                .map_err(|why| vec![(None, why)])?;
        }
    }
    let mut decls = Vec::with_capacity(pres.len());
    let mut prog = ast::Program::new();
    prog.rust_char_empty = opts.rust.char_empty;
    // Option<[u8; N]> is a standard type shared across all Cargo crates.
    // Install facts once, including those added after the targets were read.
    prog.rust_option_arrays.clone_from(&opts.rust.option_arrays);
    for target in &opts.rust_targets {
        prog.rust_option_arrays.extend(&target.options.option_arrays);
    }
    prog.int_enums = opts.short_enums == Some(false);
    // What holds of the program as a whole only where it holds of every C unit: `long` is a
    // type of its own for GCC and for clang (types are shared between the units), and the
    // convention of vectors in calls is one compiler family's.  (Without C units, as the
    // image's records say.)
    let c_units = || pres.iter().filter(|p| p.rust.is_none()).map(|p| p.facts.compiler);
    prog.distinct_long = match c_units().next() {
        Some(_) => c_units().all(|c| c != target::Compiler::Unknown),
        None => unit_compiler(None, opts).0 != target::Compiler::Unknown,
    };
    prog.vector_calls = vector_calls(c_units());
    opts.set_library_mode(&mut prog);
    let mut externs = parse::Externs::default();
    let mut libraries = crate::rust::Libraries::default();
    let mut instances = crate::rust::Instances::default();
    let rust_options = opts.rust_options();
    let mut file_ids: std::collections::HashMap<String, u16> = std::collections::HashMap::new();
    for (index, path) in paths.iter().enumerate() {
        let at = Some(index);
        let pre = pres[index];
        let sources = pre
            .rust
            .as_ref()
            .map(|src| src.complete(rust_options(path), &libraries))
            .transpose()
            .map_err(|e| vec![(at, format!("{}: {e}", path.display()))])?;
        let (files, auto_fill, contract, sem) = (&pre.files, pre.auto_fill, pre.contract, &pre.sem);
        let rust_files = sources.unwrap_or_default().iter().map(|source| &source.path);
        // File ids are per translation unit; map them onto the program-wide table, in which a
        // file has one id however many units include it.
        let mut ids: Vec<u16> = Vec::with_capacity(files.len() + rust_files.len());
        for f in files.iter().chain(rust_files) {
            let name = f.display().to_string();
            let id = match file_ids.get(&name) {
                Some(id) => *id,
                None => {
                    let id = u16::try_from(prog.files.len())
                        .ok()
                        .filter(|id| *id < u16::MAX)
                        .ok_or_else(|| vec![(None, "more than 65534 source files (headers included)".to_string())])?;
                    prog.files.push(name.clone());
                    file_ids.insert(name, id);
                    id
                }
            };
            ids.push(id);
        }
        let d = if let Some(src) = sources {
            // Library callers may set build facts after loading Cargo.
            let mut rust = std::borrow::Cow::Borrowed(rust_options(path));
            if rust.rust_src.is_none() && opts.rust.rust_src.is_some() {
                rust.to_mut().rust_src.clone_from(&opts.rust.rust_src);
            }
            if !opts.rust.enum_empty.is_empty() && rust.enum_empty != opts.rust.enum_empty {
                rust.to_mut().enum_empty.clone_from(&opts.rust.enum_empty);
            }
            if !opts.rust.result_niches.is_empty() && rust.result_niches != opts.rust.result_niches {
                rust.to_mut().result_niches.clone_from(&opts.rust.result_niches);
            }
            if !opts.rust.layouts.is_empty() && rust.layouts != opts.rust.layouts {
                rust.to_mut().layouts.clone_from(&opts.rust.layouts);
            }
            crate::rust::parse_unit(
                &mut prog,
                &mut externs,
                &ids,
                src,
                &rust,
                &mut libraries,
                &mut instances,
            )
            // A requested layout must resolve. Lenient mode cannot skip
            // the crate and continue as if the option had not been given.
            .map_err(|e| {
                // A layout for one Cargo library must not
                // prevent skipping unrelated, unsupported crates.
                let name = rust.instance.as_ref().or(rust.crate_name.as_ref());
                let required =
                    rust.result_niches.keys().chain(rust.layouts.keys()).any(|full| {
                        name.is_none_or(|name| full.split_once("::").is_some_and(|(root, _)| root == name))
                    });
                vec![(
                    at.filter(|_| rust.enum_empty.is_empty() && !required),
                    format!("{}: {e}", path.display()),
                )]
            })?;
            // A Rust unit has no pragma, and no declaration this front end reads makes a
            // symbol weak: it stops at an attribute it does not know (`#[linkage]` is
            // one), in an `extern` block and on an item.  The address of a static or of a
            // function is never null in Rust.  So the unit's weak symbols are read: none
            // (see `Program::weak_read`; a C unit of the program may still make one weak).
            prog.weak_read = true;
            parse::UnitDecls::default()
        } else {
            let mut toks = Vec::with_capacity(pre.toks.len());
            toks.extend(pre.toks.iter().map(|mut t| {
                t.loc.file = ids[t.loc.file as usize];
                t
            }));
            pre.set_decl_options(&mut prog);
            parse::parse_unit_decls(&mut prog, &mut externs, toks, auto_fill).map_err(|mut e| {
                // (Back to the unit's own numbering, for its file table.)
                e.loc.file = ids.iter().position(|i| *i == e.loc.file).unwrap_or(0) as u16;
                vec![(at, fmt_err(files, &e))]
            })?
        };
        if let Some(pool) = keep {
            // Only units with another possible reading need their parsed
            // declarations in `with_readings`. Keep the unit indices stable.
            decls.push(if pre.atoms.keys.is_empty() {
                Decls::default()
            } else {
                kept_decls(d, pool)
            });
        }
        // (What a `#pragma weak` of the unit names, also where this reading skips it and
        // another reads it: see `Program::weak_syms`.)
        pre.weak_names.iter().for_each(|n| prog.weak_pragma(n));
        // Everything created while parsing this file belongs to its translation unit.
        let unit = prog.units.len() as u16;
        prog.units.push(path.display().to_string());
        prog.unit_fp_contract
            .push(contract.unwrap_or(guessed_contract(&pre.facts)));
        prog.unit_fp_contract_guessed.push(contract.is_none());
        prog.unit_wrapv.push(sem.wrapv);
        prog.unit_ssp.push(sem.ssp);
        prog.unit_output_off.push(sem.output_off);
        prog.unit_untyped.push(if pre.rust.is_some() {
            // (Settled below, once every Rust unit was read.)
            None
        } else {
            (!sem.strict_aliasing).then_some(ast::Untyped::Options)
        });
        // (A function an `optimize` attribute or pragma has GCC build without the rule, in a
        // unit that is not known to be GCC's: clang ignores both, so whether the unit's
        // code is under the rule is not known.  See `Program::optimize_untyped`.)
        let asked = pre.facts.gcc.is_none() && pre.rust.is_none() && prog.unit_optimizes_untyped(unit);
        prog.unit_aliasing_guessed
            .push(!sem.aliasing_known || (sem.strict_aliasing && asked));
        prog.unit_gcc_aliasing.push(sem.gcc_aliasing);
        let mut facts = pre.facts.clone();
        facts.compiler_assumed |= std::mem::take(&mut prog.enum_rule_used)
            && facts.compiler_by == target::CompilerBy::Image
            && facts.compiler != target::Compiler::Unknown;
        prog.unit_gcc_facts.push(facts);
        prog.func_unit.resize(prog.funcs.len(), unit);
        prog.global_unit.resize(prog.globals.len(), unit);
    }
    externs
        .check_rust_imports(&mut prog)
        .map_err(|(unit, why)| vec![(Some(unit), why)])?;
    // Rust has no effective-type rule: where some Rust code of the program accesses memory
    // with no type of its own (`Program::strict_aliasing_off`, which a unit read later may
    // set, and whose body a function of another Rust unit may follow), the code of every
    // Rust unit is held to no type-based rule.  The C units keep what their options say.
    if prog.strict_aliasing_off {
        // (One unit per path, in order: see above.)
        for (unit, pre) in pres.iter().enumerate() {
            if pre.rust.is_some() {
                prog.unit_untyped[unit] = Some(ast::Untyped::Rust);
            }
        }
    }
    for full in opts.rust.result_niches.keys() {
        if !prog.rust_result_niches.values().any(|(_, name)| name == full) {
            return Err(vec![(None, format!("unknown Rust Result layout for '{full}'"))]);
        }
    }
    for full in opts.rust.enum_empty.keys() {
        if !prog.rust_enum_empty.values().any(|(_, name)| name == full) {
            return Err(vec![(None, format!("unknown Rust enum layout '{full}'"))]);
        }
    }
    crate::rust::Options::check_option_arrays(&prog).map_err(|why| vec![(None, why)])?;
    opts.rust.apply_returns(&mut prog).map_err(|why| vec![(None, why)])?;
    Ok((prog, decls))
}

fn fmt_err(files: &[PathBuf], e: &lex::CError) -> String {
    let f = files
        .get(e.loc.file as usize)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<input>".into());
    format!("{f}:{}: {}", e.loc.line, e.msg)
}

/// Collect the C and Rust source files under a path (a file or a directory tree).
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
            } else if p.extension().is_some_and(|e| e == "c" || e == "rs") {
                out.push(p);
            }
        }
    }
    out.sort();
    Ok(out)
}
