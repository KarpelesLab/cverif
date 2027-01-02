//! cverif command-line interface.

use cverif::image::Image;
use cverif::verify::{Options, Report, Status};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

/// Printing that survives a closed pipe (`cverif ... | head`): the report is cut short, the
/// exit status still tells the verdict.
macro_rules! println {
    ($($t:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), $($t)*);
    }};
}
macro_rules! print {
    ($($t:tt)*) => {{
        use std::io::Write;
        let _ = write!(std::io::stdout(), $($t)*);
    }};
}

const UNALIGN_TRP_CLEAR: &str = "CCR.UNALIGN_TRP is clear on the declared Mainline CPU";

const USAGE: &str = "\
cverif - prove that compiled machine code matches its C or Rust source

USAGE:
    cverif [OPTIONS] <BINARY> <SOURCE>...
    cverif --discover [OPTIONS] <IMAGE> [<SOURCE>...]
    cverif --compare [OPTIONS] <OLD-BINARY> <NEW-BINARY> [<SOURCE>...]

ARGS:
    <BINARY>       ELF file with symbols (object or executable), or a raw binary, Intel HEX or
                   S-record image (with --symbols)
    <SOURCE>...    C, Rust or assembly files, or directories (searched for *.c and *.rs)

OPTIONS:
    -I <DIR>               Add an include directory
    -D <NAME>[=<VALUE>]    Define a preprocessor macro
    --old-source <PATH>, --new-source <PATH>
                           With --compare: a source of one image only (may be repeated)
    --old-root <DIR>, --new-root <DIR>
                           With --compare: the source tree of each image; relative <SOURCE>
                           and -I paths are taken from it.  With a source per image, a function
                           whose definition is the same in both and that is proved against it
                           in both is equivalent through the source; one that changed (or calls
                           one that did) is reported as changed in the source, with what each
                           image is against its own source, and compared as machine code
    --symbols <FILE>       Symbol table for a non-ELF image: `nm` output (any format) or a GNU ld
                           link map; may be repeated (a map also names the object files).
                           A line may mark its name after it, for an ELF image too:
                           `ct` / `ct=p,*q` (as --constant-time NAME[:p,*q]), `secret` (as
                           --secret NAME), `public` (as --public NAME), `caller-frame=N` (as
                           --caller-frame NAME:N); a marked name must be the image's
                           For non-ELF images, `00010001 A visit callback` supplies only
                           a Thumb function pointer for checking initializers
    --base <HEX>           Load address of a raw binary (default 0)
    --discover             The image has no symbol table, or an incomplete or wrong one: find its
                           functions from the vector table (and the symbols given, which are
                           audited), classify the rest, and with sources name the functions by
                           proof; then verify with the recovered table.  -v lists everything
    --vectors <HEX>        Address of the vector table for --discover (default: start of the image)
    --no-vectors           The image has no vector table: entry points come from --symbols only
    --emit-symbols <FILE>  Write the symbol table --discover recovers (nm format, the marks and
                           provenance after each name; readable back with --symbols)
    --data <HEX>-<HEX>     Declare an address range (end exclusive) of a raw image to be data.
                           Without a link map nothing says what the bytes outside the functions
                           are: they count as unproved unless a proved path reads them or they
                           match the source's data.  Declared ranges are listed, not counted
    --unknown <HEX>-<HEX>  Declare an address range (end exclusive) to be data whose contents may
                           change (a setting the firmware reprograms, a per-device value): code
                           is proved for any contents, not the image's.  Listed like --data
    --load <FILE>@<HEX>    A further memory image (raw at the address, HEX or S-record); may be repeated
    --lcov <FILE>          Write source coverage as an LCOV tracefile
    --drcov <FILE>         Write binary coverage in drcov format (for disassembler plugins)
    --json <FILE>          Write the full report, with coverage ranges, as JSON
    --progress <FILE>      Log symbol trials, function starts, completions and rounds as JSON lines with
                           elapsed_ms since the run started (- for standard error)
    --compiler <CC>        The compiler that built the units that have no record of their own
                           (no -g), gcc-X.Y.Z or clang-X.Y.Z (as --version prints it): its
                           version decides predefined macros (__GNUC__...) and some feature
                           queries, including __has_builtin for the generic add, subtract
                           and multiply overflow built-ins. Other queries can stay not_sure.
                           A unit built with -g is read by the compiler its own debug record
                           names.  Default for the others: the one compiler the image names
                           (.comment, the other units' records), an assumption the results
                           of a unit that depends on it name; where the image names none (a
                           raw image) or several, an #if that depends on the compiler is
                           not_sure: read both ways.  An assumption the results name
    --options <OPTIONS>    The options the units whose options the image does not record (no
                           -g, clang without -grecord-command-line) were compiled with, as one
                           argument (e.g. --options '-Os -std=gnu11'): they decide the macros
                           that depend on them (__OPTIMIZE__, __STDC_VERSION__,
                           __STRICT_ANSI__, __STDC_HOSTED__...), as -D does.  Without it, an
                           #if that depends on them is not_sure: read both ways.  How the
                           source is read is named in the results.  It is the build's whole
                           command line, a fact as the image's records are: it also says
                           whether signed overflow wraps (-fwrapv), and the type of
                           unsuffixed floating constants (-fsingle-precision-constant, GCC
                           only); strict aliasing where -f[no-]strict-aliasing is named, or
                           at -O2, -O3, -Os, -Oz or -Ofast for GCC (from records, --compiler,
                           a GCC driver in --compile-commands, or assumed from the image).
                           -ffp-contract only where named.  What it does not
                           settle is verified both ways
    -fshort-enums          Enumerated types take the smallest type that fits
    -fno-short-enums       Enumerated types are at least int (default: what the ELF records)
    --mmio <HEX>-<HEX>     Peripheral address range, where the binary may access memory only as the
                           source does (may be repeated; replaces the default 40000000-5fffffff
                           and e0000000-ffffffff)
    --static-base <HEX>    Value of r9 for linked code built with -frwpi (data base address)
    --cpu <NAME>           The core the binary runs on, as for gcc -mcpu or -march: cortex-m0,
                           cortex-m0plus, cortex-m3, cortex-m4, cortex-m7, cortex-m23,
                           cortex-m33, cortex-m35p (+nodsp, +nofp), armv6-m, armv7-m, armv7e-m,
                           armv8-m.base, armv8-m.main (+dsp).  Default: the ELF build
                           attributes; without them only ARMv6-M instructions are executed and
                           any other makes the function UNSUPPORTED
    --unalign-trp-clear    Assume CCR.UNALIGN_TRP is clear for a raw binary with a Mainline
                           --cpu. Instructions such as LDM and LDRD still require alignment.
    --fpu <NAME>           Its floating-point unit, as for gcc -mfpu: none, fpv4-sp-d16,
                           fpv5-sp-d16, fpv5-d16 (default: the build attributes)
    --only <FUNCTION>      Verify only this function (repeatable, every name must match)
    --cache <DIR>          Keep results in DIR and reuse those for which nothing a proof can
                           depend on has changed (tool, options, source, image); such lines
                           are marked (cached)
    --max-paths <N>        Maximum number of paths explored per function (default 2000)
    --max-depth <N>        Maximum number of undetermined branches per path (default 40)
    --max-steps <N>        Maximum source blocks and instructions per path (default 20000)
    --time-limit <SECS>    Wall-clock safety net per function (default 300)
    --function-limits <FUNC>:<KEY>=<N>[,<KEY>=<N>...]
                           Override max-paths, max-depth, max-steps, work-limit or time-limit
                           for one selected source definition (repeatable, e.g. draw:max-steps=120)
    --memory-limit <SIZE>  Keep the memory of the run under SIZE (bytes, or with K, M, G, T),
                           as far as it can: fewer functions verified at once as memory
                           runs short, and a function that needs more than is left given up
                           (BOUNDED, out of memory). Default 8 GiB, or a lower Linux
                           cgroup or ulimit -v / -d limit. Parallel proofs target at most
                           8 GiB and leave room below the limit. Set 0 to disable both.
    --no-modular           Follow every callee on both sides instead of comparing calls to
                           functions that are verified on their own as calls
    --no-merge             Never explore with small conditional regions merged into
                           if-then-else values (tried where path by path runs out of budget)
    --merge-only           Explore with merged regions only (for measurements)
    --no-joins             Never prove a function segment by segment, cut where its paths
                           join (tried where path by path runs out of budget)
    -fno-strict-aliasing   The code was built with -fno-strict-aliasing: assume nothing
                           about which types may share memory
    --standard-aliasing    Hold the source to ISO C's rules on effective types only, never to
                           GCC's further rule (accesses through incompatible types do not
                           overlap if one is a store).  By default that rule is relied on in
                           code GCC built with strict aliasing (its recorded options, or the
                           command line's, say -O2, -O3, -Os or -fstrict-aliasing, and no
                           -fno-strict-aliasing); elsewhere a proof that needs it is verified
                           again under ISO C's rules alone (a proof that needs it says so)
    --strict-stack         Report an access below the stack pointer as a mismatch (by default
                           it is a hazard noted next to the verdict: the code is right
                           unless an exception is taken at that instruction)
    --constant-time <FUNC>[:<PARAM>,...]
                           Prove that the machine code of FUNC runs in constant time with respect
                           to the parameters listed (p: its value, *p: the memory it points to;
                           names or positions from 0) and the secret objects: what the CT and
                           SECRET annotations of include/cverif.h say in the source; may be repeated
    --secret <OBJECT>      The contents of this object are secret (may be repeated)
    --public <NAME>        Memory that never holds a value that depends on the secrets, which a
                           constant-time claim may then rest on (an assumption the results
                           name): an object, TYPE.MEMBER (a member of a structure, by tag or
                           type name), TYPE (a structure or union as a whole), FUNC:*PARAM
                           (the memory a pointer parameter points to), *TYPE.MEMBER or
                           *OBJECT (the memory a pointer member or object points to): what the
                           PUBLIC annotation of include/cverif.h says in the source; may be
                           repeated
    --caller-frame <FUNC>:<SIZE>
                           FUNC runs in a frame its caller set up: the SIZE bytes (decimal, or
                           hex with 0x) at and above its entry stack pointer are its own while
                           it runs, and its caller does not read them back (a statement the
                           results name: `caller frame of SIZE bytes for FUNC`); may be repeated
    --no-ct-callees        Do not check the functions a constant-time function gives secrets
                           to as constant time for them: such a call is a violation unless
                           the callee is marked constant time
    --work-limit <UNITS>   Effort budget per function, in terms built plus thousands of
                           solver propagations: same result on any machine (default 500000)
    --library-work-limit <UNITS>
                           Override the work budget for each library contract attempt,
                           without changing the budgets of its callers
    --timeout <SECS>       Stop everything after this long; unfinished functions are BOUNDED
    --certify              Check every UNSAT answer of the SAT solver with an independent proof
                           checker (LRAT-style clausal proofs); a function whose proof fails to
                           check is INCONCLUSIVE.  Also on when CVERIF_CERTIFY=1 is set
    -j, --jobs <N>         Verify N functions in parallel (default: one per CPU)
    -v, --verbose          List unproved source lines (with their text), unproved machine code
                           (disassembled) and unmatched binary functions
    --explain[=FUNCTION]   Explain every function that is not PROVED (or the one named): what was
                           compared, the path, both symbolic values and where they differ, the
                           counterexample with the value of each side
    --dump <FUNCTION>      Verify only this function and print, for every path, what the source
                           and the machine code compute (may be repeated)
    --dump-all             The same for every function
    --dump-binary <WHAT>   Disassemble machine code and summarise it symbolically on its own;
                           WHAT is a symbol, an address or START-END (hex).  Needs no source.
    --full                 Do not shorten the symbolic values and lists of the three above
    --list-unsupported     Summarise why functions are unsupported, grouped by reason
    -U <NAME>              Undefine a preprocessor macro
    -include <FILE>        Process a file before each source file
    -std=<STD>             Read the sources as this C standard (c99, gnu11, ...), whatever
                           the image records (default: what each unit's debug information
                           records, else the image's, else C17)
    -ffreestanding, -fhosted
                           Read the sources as a freestanding / hosted compilation
                           (__STDC_HOSTED__ and library contracts). For contracts the
                           default is what the image records, then --options, else hosted
    -mcmse                 Read the sources as built with -mcmse (__ARM_FEATURE_CMSE is 3).
                           Default: what each unit's debug information records, else 1 on
                           an ARMv8-M core (not defined on an older one)
    -ffp-contract=<off|on|fast>
                           Whether the compiler may contract a floating-point expression,
                           a * b + c into a fused multiply-add (within an expression only,
                           with on or fast).  Default: what each unit's debug information
                           records; where nothing records it, not known: a function proved
                           where contraction is allowed is verified again where it is not,
                           and proved only if proved both ways.  Given here (or in
                           --options), it is what the build did, for every unit
    -ftrivial-auto-var-init=<uninitialized|zero|pattern>
                           What the compiler stored in each local declared without an
                           initialiser: nothing, zero bytes, or its pattern (0xFE for GCC,
                           0xFF for clang).  Default: what each unit's debug information
                           records, else nothing
    -ffile-prefix-map=<OLD>=<NEW>, -fmacro-prefix-map=<OLD>=<NEW>
                           __FILE__ in a source file cverif reads under OLD names it under
                           NEW, as GCC does (the last map that applies wins).  Default: the
                           name the build gave the compiler (a compilation database's file,
                           else the file's compile unit in the debug information, with the
                           prefix maps the build recorded), else the name given to cverif
    --cargo-messages <FILE> Rust crate roots, features, build-script flags and profiles from
                           cargo build --message-format=json
    --cargo-metadata <FILE> Resolve library dependencies and renames from a matching
                           cargo metadata --format-version=1 file
    --cargo-crate <NAME>   Select this crate and its resolved library dependencies
    --rust-expanded <CRATE=FILE>
                           Check a matching rustc -Zunpretty=expanded .rs file as the
                           source for a Cargo crate by name, instance or original .rs
                           path (repeatable, see docs/rust.md)
    --crate-name <NAME>    The crate name used by rustc for a Rust source
    --cfg <FLAG>           Add a known Rust configuration flag, e.g. --cfg 'feature=\"fast\"'
    --edition <YEAR>       The edition rustc compiled a standalone Rust file with (2015,
                           2018, 2021 or 2024). Cargo's messages give it for each crate
    --rust-src <LIBRARY>   Matching rust-src library directory (currently only the
                           default core::ops::Drop::pin_drop method)
    --rust-layout <SPEC>   Option layout, e.g. 'Option<[u8;64]> size=65 align=1 tag@0 some@1',
                           Result layout, e.g. 'Result<u8,app::Error> ok=0x110002',
                           borrowed enum, e.g. 'app::Font size=1 align=1 <variant>@0', or
                           borrowed struct or standalone async constructor layout, e.g.
                           'app::Guard size=8 align=4 target@0 len@4' or
                           'app::Pair size=8 align=4 0@4 1@0' for a tuple struct (repeatable)
    --rust-char-empty <N>  Empty variant beside a Rust char (0x110000 or 0xffffffff)
    --rust-enum-empty <SPEC>
                           Empty variant beside a fieldless Rust enum, e.g.
                           'core::cmp::Ordering=0xfe' (repeatable)
    --rust-return <SPEC>   Local Rust symbol returning only a payload in r0, e.g.
                           'app::read=Some' (Ready, Some, Ok or Err, repeatable)
    --rust-overflow-checks Require overflow checks for standalone Rust files
    --rust-panic-abort     Check panic paths, ignoring diagnostics (requires panic=abort).
                           For immediate aborts also supply --cfg 'panic=\"immediate-abort\"'
    --rust-cfg <FILE>      Complete list of enabled Rust predicates, one per line
                           (rustc --print cfg with the build's target and options)
    --compile-commands <FILE>
                           A compilation database (compile_commands.json): each C file listed
                           is a source, read with the -I, -isystem, -iquote, -idirafter, -D,
                           -U, -include, -imacros, -std, -ffreestanding, -mcmse,
                           -ftrivial-auto-var-init, -ffp-contract and prefix maps of
                           its own command line (then the options above, which apply to
                           every file and come after them); .S and .s files listed are
                           assembly sources
    --explain-flags        Show the evidence behind every detected compiler flag
    --compare              Compare two binaries with each other: is the new machine code
                           observably equivalent to the old?  With sources, both are first
                           verified against the source (three-way)
    --old-<OPT>, --new-<OPT>
                           In --compare mode, --symbols, --map, --base, --load, --static-base,
                           --cpu and --fpu for one of the two binaries only (unprefixed: for both)
    --assume <NAME>        Set or clear an assumption. Both modes accept no-snan (no signalling
    --no-assume <NAME>     NaN inputs) and privileged-msp (privileged entry on MSP for writes
                           to inactive PSP), both off by default. --compare also accepts
                           sp-aligned, ret32, caller-stack (on), ext-arity and void-r0 (off).
                           The report lists the assumptions.
                           --explain adds, for each difference, both values as expressions
                           and the code of both versions
    -h, --help             Show this help
    -V, --version          Show the version

EXIT STATUS:
    0  no difference found    1  the binary provably differs from the source    2  usage or input error
    Status 0 can include bounded, inconclusive or unsupported functions.
";

struct Args {
    binary: PathBuf,
    sources: Vec<PathBuf>,
    copts: cverif::c::Options,
    symbols: Vec<PathBuf>,
    loads: Vec<(PathBuf, u32)>,
    base: u32,
    static_base: Option<u32>,
    cpu: Option<String>,
    fpu: Option<String>,
    unalign_trp_clear: bool,
    lcov: Option<PathBuf>,
    drcov: Option<PathBuf>,
    json: Option<PathBuf>,
    opts: Options,
    /// `--memory-limit` (0: no limit, whatever the system's).
    memory_limit: Option<usize>,
    verbose: bool,
    explain_flags: bool,
    list_unsupported: bool,
    compare: bool,
    /// Per-side inputs of --compare: (symbols, loads, base, static base).
    sides: [Side; 2],
    assume: cverif::bindiff::Assumptions,
    /// `--explain`: None = off, empty = every function that is not proved.
    explain: Option<Vec<String>>,
    dump: Vec<String>,
    dump_all: bool,
    dump_binary: Vec<String>,
    full: bool,
    data: Vec<(u32, u32)>,
    unknown: Vec<(u32, u32)>,
    discover: bool,
    dopts: cverif::discover::Options,
    emit_symbols: Option<PathBuf>,
    compile_commands: Vec<PathBuf>,
}

#[derive(Default)]
struct Side {
    /// Sources of this image only, and the directory its relative sources and include
    /// directories are taken from.
    sources: Vec<PathBuf>,
    root: Option<PathBuf>,
    symbols: Vec<PathBuf>,
    loads: Vec<(PathBuf, u32)>,
    base: Option<u32>,
    static_base: Option<u32>,
    cpu: Option<String>,
    fpu: Option<String>,
}

/// The image's core, as `--cpu` / `--fpu` override its build attributes.
fn set_core(
    image: &mut Image,
    bytes: &[u8],
    cpu: Option<&str>,
    fpu: Option<&str>,
    unalign_trp_clear: bool,
) -> Result<(), String> {
    image.profile = image.profile.declared(cpu, fpu)?;
    if unalign_trp_clear {
        if cverif::inputs::sniff(bytes) != cverif::inputs::Format::Raw {
            return Err("--unalign-trp-clear requires a raw binary".into());
        }
        if cpu.is_none() || !image.profile.arch.is_some_and(|arch| arch.mainline()) {
            return Err("--unalign-trp-clear requires a Mainline --cpu (ARMv7-M, ARMv7E-M or ARMv8-M Mainline)".into());
        }
        // A runtime setting affects execution only. Keep the compiler
        // flags and preprocessor macros independent of the declaration.
        image.profile.unaligned = true;
    }
    Ok(())
}

fn hex_arg(v: Option<String>, what: &str) -> Result<u32, String> {
    v.and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok())
        .ok_or_else(|| format!("{what} needs a hex address"))
}

fn load_arg(v: Option<String>, what: &str) -> Result<(PathBuf, u32), String> {
    let v = v.ok_or_else(|| format!("{what} needs file@address"))?;
    Ok(match v.rsplit_once('@') {
        Some((f, x)) => (
            f.into(),
            u32::from_str_radix(x.trim_start_matches("0x"), 16)
                .map_err(|_| format!("{what} needs file@address with a hex address"))?,
        ),
        None => (v.into(), 0),
    })
}

fn time_limit(seconds: u64) -> Option<Duration> {
    let duration = Duration::from_secs(seconds);
    std::time::Instant::now().checked_add(duration)?;
    Some(duration)
}

fn function_limits_arg(opts: &mut Options, arg: Option<&str>) -> Result<(), String> {
    // A Rust path or an exported symbol can itself contain colons.
    let syntax = "--function-limits needs FUNC:KEY=N[,KEY=N...]";
    let arg = arg.ok_or(syntax)?;
    let (name, settings) = arg
        .rsplit_once(':')
        .filter(|(name, _)| !name.trim().is_empty())
        .ok_or(syntax)?;
    let limits = std::sync::Arc::make_mut(&mut opts.function_limits)
        .entry(name.to_string())
        .or_default();
    for setting in settings.split(',') {
        let (key, value) = setting
            .split_once('=')
            .filter(|(key, _)| !key.is_empty())
            .ok_or_else(|| format!("--function-limits {arg}: expected KEY=N"))?;
        let invalid = |_| format!("--function-limits {arg}: {key} needs a nonnegative integer");
        let duplicate = match key {
            "max-steps" => limits.max_steps.replace(value.parse().map_err(invalid)?).is_some(),
            "max-paths" => limits.max_paths.replace(value.parse().map_err(invalid)?).is_some(),
            "max-depth" => limits.max_depth.replace(value.parse().map_err(invalid)?).is_some(),
            "work-limit" => limits.work_limit.replace(value.parse().map_err(invalid)?).is_some(),
            "time-limit" => {
                let duration = time_limit(value.parse().map_err(invalid)?)
                    .ok_or_else(|| format!("--function-limits {arg}: time-limit is too large"))?;
                limits.time_limit.replace(duration).is_some()
            }
            _ => return Err(format!("--function-limits {arg}: unknown limit {key}")),
        };
        if duplicate {
            return Err(format!("--function-limits: duplicate {key} for {name}"));
        }
    }
    Ok(())
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut it = args.peekable();
    let mut pos: Vec<PathBuf> = Vec::new();
    let mut a = Args {
        binary: PathBuf::new(),
        sources: Vec::new(),
        copts: Default::default(),
        symbols: Vec::new(),
        loads: Vec::new(),
        base: 0,
        static_base: None,
        cpu: None,
        fpu: None,
        unalign_trp_clear: false,
        lcov: None,
        drcov: None,
        json: None,
        memory_limit: None,
        opts: Options::default(),
        verbose: false,
        explain_flags: false,
        list_unsupported: false,
        compare: false,
        sides: Default::default(),
        assume: Default::default(),
        explain: None,
        dump: Vec::new(),
        dump_all: false,
        dump_binary: Vec::new(),
        full: false,
        data: Vec::new(),
        unknown: Vec::new(),
        discover: false,
        dopts: Default::default(),
        emit_symbols: None,
        compile_commands: Vec::new(),
    };
    let num = |s: Option<String>, what: &str| -> Result<u64, String> {
        s.and_then(|v| v.parse().ok())
            .ok_or_else(|| format!("{what} needs a number"))
    };
    let mut mmio_given = false;
    let mut messages = None;
    let mut metadata: Option<String> = None;
    let mut cargo_crate = None;
    let mut expanded = Vec::new();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("cverif {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "-v" | "--verbose" => a.verbose = true,
            "--symbols" | "--map" => a.symbols.push(it.next().ok_or("--symbols needs a file")?.into()),
            "--load" => {
                let v = it.next().ok_or("--load needs file@address")?;
                let (file, addr) = match v.rsplit_once('@') {
                    Some((f, x)) => (
                        f,
                        u32::from_str_radix(x.trim_start_matches("0x"), 16)
                            .map_err(|_| "--load needs file@address with a hex address")?,
                    ),
                    None => (v.as_str(), 0),
                };
                a.loads.push((file.into(), addr));
            }
            "--explain-flags" => a.explain_flags = true,
            "--cpu" => a.cpu = Some(it.next().ok_or("--cpu needs a core name")?),
            "--unalign-trp-clear" => a.unalign_trp_clear = true,
            "--fpu" => a.fpu = Some(it.next().ok_or("--fpu needs a unit name")?),
            "--compare" => a.compare = true,
            "--assume" => a.assume.set(&it.next().ok_or("--assume needs a name")?, true)?,
            "--no-assume" => a.assume.set(&it.next().ok_or("--no-assume needs a name")?, false)?,
            s if s.starts_with("--old-") || s.starts_with("--new-") => {
                let side = &mut a.sides[s.starts_with("--new-") as usize];
                match &s[6..] {
                    "source" => side.sources.push(
                        it.next()
                            .ok_or_else(|| format!("{s} needs a file or directory"))?
                            .into(),
                    ),
                    "root" => side.root = Some(it.next().ok_or_else(|| format!("{s} needs a directory"))?.into()),
                    "symbols" | "map" => side
                        .symbols
                        .push(it.next().ok_or_else(|| format!("{s} needs a file"))?.into()),
                    "base" => side.base = Some(hex_arg(it.next(), s)?),
                    "static-base" => side.static_base = Some(hex_arg(it.next(), s)?),
                    "cpu" => side.cpu = Some(it.next().ok_or_else(|| format!("{s} needs a core name"))?),
                    "fpu" => side.fpu = Some(it.next().ok_or_else(|| format!("{s} needs a unit name"))?),
                    "load" => side.loads.push(load_arg(it.next(), s)?),
                    _ => return Err(format!("unknown option {s}")),
                }
            }
            "--explain" => {
                let names = a.explain.get_or_insert_with(Vec::new);
                // A function name may follow; a file or a directory is the next argument proper.
                if let Some(n) = it.next_if(|n| !n.starts_with('-') && !std::path::Path::new(n).exists()) {
                    names.push(n);
                }
            }
            s if s.starts_with("--explain=") => a
                .explain
                .get_or_insert_with(Vec::new)
                .push(s["--explain=".len()..].to_string()),
            "--dump" => a.dump.push(it.next().ok_or("--dump needs a function name")?),
            "--dump-all" => a.dump_all = true,
            "--dump-binary" => a
                .dump_binary
                .push(it.next().ok_or("--dump-binary needs a symbol or an address")?),
            "--full" => a.full = true,
            "--list-unsupported" => a.list_unsupported = true,
            "--lcov" => a.lcov = Some(it.next().ok_or("--lcov needs a file name")?.into()),
            "--drcov" => a.drcov = Some(it.next().ok_or("--drcov needs a file name")?.into()),
            "--json" => a.json = Some(it.next().ok_or("--json needs a file name")?.into()),
            "--progress" => a.opts.progress = Some(it.next().ok_or("--progress needs a file name")?.into()),
            "--static-base" => {
                let v = it.next().ok_or("--static-base needs an address")?;
                a.static_base = Some(
                    u32::from_str_radix(v.trim_start_matches("0x"), 16)
                        .map_err(|_| "--static-base needs a hex address")?,
                );
            }
            "--mmio" => {
                let v = it.next().ok_or("--mmio needs a range")?;
                let hex = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok();
                let range = v
                    .split_once('-')
                    .and_then(|(lo, hi)| Some((hex(lo)?, hex(hi)?)))
                    .filter(|(lo, hi)| lo <= hi)
                    .ok_or("--mmio needs a range of hex addresses: START-END")?;
                if !mmio_given {
                    a.opts.mmio.clear();
                    mmio_given = true;
                }
                a.opts.mmio.push(range);
            }
            "--discover" => a.discover = true,
            "--no-vectors" => a.dopts.no_vectors = true,
            "--vectors" => a.dopts.vectors = Some(hex_arg(it.next(), "--vectors")?),
            "--emit-symbols" => a.emit_symbols = Some(it.next().ok_or("--emit-symbols needs a file name")?.into()),
            "--data" | "--unknown" => {
                let v = it.next().ok_or(format!("{arg} needs a range"))?;
                let hex = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok();
                let range = v
                    .split_once('-')
                    .and_then(|(lo, hi)| Some((hex(lo)?, hex(hi)?)))
                    .filter(|(lo, hi)| lo < hi)
                    .ok_or(format!("{arg} needs a range of hex addresses: START-END"))?;
                if arg == "--data" {
                    a.data.push(range);
                } else {
                    a.unknown.push(range);
                }
            }
            "--base" => {
                let v = it.next().ok_or("--base needs an address")?;
                a.base =
                    u32::from_str_radix(v.trim_start_matches("0x"), 16).map_err(|_| "--base needs a hex address")?;
            }
            "--only" => a.opts.only.push(it.next().ok_or("--only needs a function name")?),
            "--max-paths" => a.opts.limits.max_paths = num(it.next(), "--max-paths")? as usize,
            "--max-depth" => a.opts.limits.max_depth = num(it.next(), "--max-depth")? as usize,
            "--max-steps" => a.opts.limits.max_steps = num(it.next(), "--max-steps")?,
            "--function-limits" => function_limits_arg(&mut a.opts, it.next().as_deref())?,
            "--no-modular" => a.opts.modular = false,
            "--no-merge" => a.opts.merge = false,
            "--merge-only" => a.opts.merge_only = true,
            "--no-joins" => a.opts.joins = false,
            // The former opt-in name of what is now the default.
            "--typed-memory" | "-fstrict-aliasing" => a.opts.aliasing = cverif::c::exec::Aliasing::Compiler,
            "-fno-strict-aliasing" => a.opts.aliasing = cverif::c::exec::Aliasing::Off,
            "--standard-aliasing" => a.opts.aliasing = cverif::c::exec::Aliasing::Standard,
            "--strict-stack" => a.opts.limits.strict_stack = true,
            "--constant-time" => {
                let v = it.next().ok_or("--constant-time needs a function name")?;
                let (name, params) = match v.rsplit_once(':').filter(|(name, _)| !name.ends_with(':')) {
                    Some((n, p)) => (
                        n,
                        p.split(',')
                            .map(|x| x.trim().to_string())
                            .filter(|x| !x.is_empty())
                            .collect(),
                    ),
                    None => (v.as_str(), Vec::new()),
                };
                a.opts.ct.funcs.push((name.to_string(), params));
            }
            "--no-ct-callees" => a.opts.ct.no_callees = true,
            "--secret" => a
                .opts
                .ct
                .secrets
                .push(it.next().ok_or("--secret needs an object name")?),
            "--public" => a.opts.ct.public.push(it.next().ok_or("--public needs a name")?),
            "--caller-frame" => {
                let v = it.next().ok_or("--caller-frame needs NAME:SIZE")?;
                let (name, n) = v
                    .split_once(':')
                    .ok_or_else(|| format!("--caller-frame {v}: give the frame's size, NAME:SIZE"))?;
                let n = cverif::inputs::frame_size(n).map_err(|e| format!("--caller-frame {v}: {e}"))?;
                a.opts.caller_frames.push((name.to_string(), n));
            }
            "--work-limit" => a.opts.work_limit = num(it.next(), "--work-limit")?,
            "--library-work-limit" => a.opts.library_work_limit = Some(num(it.next(), "--library-work-limit")?),
            "--certify" => a.opts.certify = true,
            "--cache" => a.opts.cache = Some(it.next().ok_or("--cache needs a directory")?.into()),
            "--timeout" => {
                let duration = Duration::from_secs(num(it.next(), "--timeout")?);
                a.opts.deadline = Some(
                    std::time::Instant::now()
                        .checked_add(duration)
                        .ok_or("--timeout is too large")?,
                );
            }
            "-j" | "--jobs" => a.opts.jobs = num(it.next(), "--jobs")? as usize,
            "--memory-limit" => {
                let v = it.next().ok_or("--memory-limit needs a size")?;
                let bytes = cverif::mem::parse_size(&v)
                    .ok_or_else(|| format!("--memory-limit {v}: not a size (bytes, or a number with K, M, G or T)"))?;
                a.memory_limit = Some(bytes);
            }
            "--time-limit" => {
                a.opts.time_limit = time_limit(num(it.next(), "--time-limit")?).ok_or("--time-limit is too large")?;
            }
            "-I" => a
                .copts
                .include_dirs
                .push(it.next().ok_or("-I needs a directory")?.into()),
            "-D" => {
                let d = it.next().ok_or("-D needs a macro")?;
                a.copts.defines.push(split_define(&d));
            }
            "--compiler" => {
                let v = it
                    .next()
                    .ok_or("--compiler needs a compiler: gcc-X.Y.Z or clang-X.Y.Z")?;
                a.copts.compiler = Some(cverif::c::target::Compiler::parse(&v).ok_or_else(|| {
                    format!("--compiler {v}: gcc-X.Y.Z or clang-X.Y.Z expected (as --version prints)")
                })?);
            }
            // (No longer read: a header `__has_include` does not find is not_sure.)
            "--include-paths-complete" => eprintln!(
                "cverif: --include-paths-complete is ignored: __has_include() of a header not found in the -I directories is not_sure (the source is read both ways)"
            ),
            "--options" => {
                let v = it
                    .next()
                    .ok_or("--options needs the compiler's options, e.g. --options \"-Os -std=gnu11\"")?;
                let args = cverif::c::ccdb::split_command(&v);
                if let Some(bad) = args.iter().find(|a| !a.starts_with('-')) {
                    return Err(format!("--options {v}: {bad} is not an option"));
                }
                a.copts.command_line = Some(args);
            }
            "-fshort-enums" => a.copts.short_enums = Some(true),
            "-fno-short-enums" => a.copts.short_enums = Some(false),
            "-U" => a.copts.undefines.push(it.next().ok_or("-U needs a macro name")?),
            "-include" => a
                .copts
                .forced_includes
                .push(it.next().ok_or("-include needs a file")?.into()),
            "--cargo-messages" => {
                if messages.is_some() {
                    return Err("expected one --cargo-messages file".into());
                }
                messages = Some(it.next().ok_or("--cargo-messages needs a file")?);
            }
            "--cargo-metadata" => {
                if metadata.is_some() {
                    return Err("expected one --cargo-metadata file".into());
                }
                metadata = Some(it.next().ok_or("--cargo-metadata needs a file")?);
            }
            "--cargo-crate" => cargo_crate = Some(it.next().ok_or("--cargo-crate needs a name")?),
            "--rust-expanded" => expanded.push(it.next().ok_or("--rust-expanded needs CRATE=FILE")?),
            "--crate-name" => a.copts.rust.crate_name = Some(it.next().ok_or("--crate-name needs a name")?),
            "--cfg" => a.copts.rust.add_cfg(&it.next().ok_or("--cfg needs a flag")?)?,
            "--edition" => a.copts.rust.set_edition(&it.next().ok_or("--edition needs a year")?)?,
            "--rust-src" => a.copts.rust.set_rust_src(std::path::Path::new(
                &it.next().ok_or("--rust-src needs a library directory")?,
            ))?,
            "--rust-layout" => a
                .copts
                .rust
                .add_layout(&it.next().ok_or("--rust-layout needs a specification")?)?,
            "--rust-char-empty" => a
                .copts
                .rust
                .set_char_empty(&it.next().ok_or("--rust-char-empty needs a value")?)?,
            "--rust-enum-empty" => a
                .copts
                .rust
                .add_enum_empty(&it.next().ok_or("--rust-enum-empty needs a specification")?)?,
            "--rust-return" => a
                .copts
                .rust
                .add_return(&it.next().ok_or("--rust-return needs a specification")?)?,
            "--rust-overflow-checks" => a.copts.rust.overflow_checks = true,
            "--rust-panic-abort" => a.opts.rust_panic_abort = true,
            "--rust-cfg" => {
                let path = it.next().ok_or("--rust-cfg needs a file")?;
                let flags = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
                for flag in flags.lines().map(str::trim).filter(|s| !s.is_empty()) {
                    a.copts.rust.add_cfg(flag).map_err(|e| format!("{path}: {e}"))?;
                }
                a.copts.rust.complete = true;
            }
            "--compile-commands" => a
                .compile_commands
                .push(it.next().ok_or("--compile-commands needs a file")?.into()),
            "-ffreestanding" => a.copts.hosted = Some(false),
            "-fhosted" => a.copts.hosted = Some(true),
            // Read every source as built with `-mcmse`: what the compiler then predefines,
            // before every `-D` and `-U` (default: what each unit's debug information records).
            "-mcmse" => a.copts.defines.insert(0, ("__ARM_FEATURE_CMSE".into(), "3".into())),
            s if s.starts_with("-ftrivial-auto-var-init=") => {
                a.copts.auto_var_init = Some(
                    cverif::c::AutoVarInit::parse(&s["-ftrivial-auto-var-init=".len()..])
                        .ok_or_else(|| format!("{s}: uninitialized, zero or pattern expected"))?,
                );
            }
            s if s.starts_with("-ffp-contract=") => {
                a.copts.fp_contract = Some(
                    cverif::c::FpContract::parse(&s["-ffp-contract=".len()..])
                        .ok_or_else(|| format!("{s}: off, on or fast expected"))?,
                );
            }
            s if s.starts_with("-std=") => {
                a.copts.strict_ansi = Some(!s[5..].starts_with("gnu"));
                a.copts.std = match cverif::c::target::std_value(&s[5..]) {
                    Some(Some(v)) => Some(v),
                    Some(None) => {
                        return Err(format!("{s}: C89/C90 is read with -U__STDC_VERSION__ instead"));
                    }
                    None => return Err(format!("unknown standard {s}")),
                }
            }
            s if s.starts_with("-ffile-prefix-map=") || s.starts_with("-fmacro-prefix-map=") => {
                let m = cverif::c::target::prefix_map(s).ok_or_else(|| format!("{s}: OLD=NEW expected"))?;
                a.copts.prefix_maps.push(m);
            }
            s if s.starts_with("-I") => a.copts.include_dirs.push(s[2..].into()),
            s if s.starts_with("-U") => a.copts.undefines.push(s[2..].into()),
            s if s.starts_with("-D") => a.copts.defines.push(split_define(&s[2..])),
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            _ => pos.push(arg.into()),
        }
    }
    // Exclude assumptions shared with the source verifier.
    let mut compare_only = a.assume.clone();
    compare_only.no_snan = false;
    compare_only.privileged_msp = false;
    if !a.compare && compare_only.list() != cverif::bindiff::Assumptions::default().list() {
        return Err("--assume / --no-assume: only no-snan and privileged-msp apply outside --compare".into());
    }
    a.opts.no_snan = a.assume.no_snan;
    a.opts.privileged_msp = a.assume.privileged_msp;
    if a.compare && !a.compile_commands.is_empty() {
        return Err("--compile-commands is not supported with --compare".into());
    }
    if a.compare && !a.opts.function_limits.is_empty() {
        return Err("--function-limits is not supported with --compare".into());
    }
    if !expanded.is_empty() && a.compare {
        return Err("--rust-expanded is not supported with --compare".into());
    }
    if a.opts.rust_panic_abort {
        if a.copts.rust.cfg.iter().any(|s| {
            s.starts_with("panic=") && !matches!(s.as_str(), r#"panic="abort""# | r#"panic="immediate-abort""#)
        }) {
            return Err("--rust-panic-abort conflicts with the Rust panic configuration".into());
        }
        a.opts.rust_panic_immediate_abort = a.copts.rust.cfg.contains(r#"panic="immediate-abort""#);
        a.copts.rust.add_cfg(r#"panic="abort""#)?;
    }
    if let Some(path) = messages {
        if pos.len() < if a.compare { 2 } else { 1 } {
            return Err("expected binary before Cargo inputs".into());
        }
        if a.copts.rust.crate_name.is_some() {
            return Err("Cargo sets the crate name. Select a crate with --cargo-crate".into());
        }
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
        let graph = metadata
            .as_ref()
            .map(|file| std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}")))
            .transpose()?;
        a.copts.rust_targets =
            cverif::rust::project::parse_with_metadata(&text, graph.as_deref(), &a.copts.rust, cargo_crate.as_deref())
                .map_err(|e| format!("{path}: {e}"))?;
        for spec in expanded {
            let (name, file) = spec.split_once('=').ok_or("--rust-expanded needs CRATE=FILE")?;
            cverif::rust::project::use_expanded(&mut a.copts.rust_targets, name, file.as_ref())
                .map_err(|e| format!("--rust-expanded: {e}"))?;
        }
        for target in &a.copts.rust_targets {
            if !pos.contains(&target.path) {
                pos.push(target.path.clone());
            }
        }
    } else if metadata.is_some() {
        return Err("--cargo-metadata requires --cargo-messages".into());
    } else if cargo_crate.is_some() {
        return Err("--cargo-crate requires --cargo-messages".into());
    } else if !expanded.is_empty() {
        return Err("--rust-expanded requires --cargo-messages".into());
    }
    if a.compare {
        if pos.len() < 2 {
            return Err("--compare expects two binaries".into());
        }
    } else if pos.len() == 1 && a.compile_commands.is_empty() && !a.opts.function_limits.is_empty() {
        return Err("--function-limits requires source inputs".into());
    } else if pos.len() == 1 && a.compile_commands.is_empty() && !a.opts.only.is_empty() {
        return Err(format!(
            "--only requires source files or --compare (requested {:?})",
            a.opts.only
        ));
    } else if pos.is_empty()
        || (pos.len() == 1 && a.compile_commands.is_empty() && a.dump_binary.is_empty() && !a.discover)
    {
        return Err("expected a binary and at least one source file or directory".into());
    }
    a.binary = pos.remove(0);
    a.sources = pos;
    Ok(Some(a))
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        parse_args(args.iter().copied().map(str::to_owned))?.ok_or_else(|| "expected arguments".into())
    }

    #[test]
    fn function_limits_combine_without_replacing_global_defaults() {
        let opts = parse(&[
            "--max-depth",
            "10",
            "--function-limits",
            "sample::draw:max-steps=120,time-limit=5",
            "--function-limits",
            "total:max-depth=0,time-limit=0",
            "--function-limits",
            "sample::draw:max-paths=13,work-limit=2400000",
            "--max-steps",
            "30000",
            "sample.o",
            "sample.rs",
        ])
        .unwrap()
        .opts;
        assert_eq!(opts.limits.max_depth, 10);
        assert_eq!(opts.limits.max_steps, 30000);
        assert!(opts.only.is_empty());
        assert_eq!(opts.function_limits.len(), 2);
        let draw = &opts.function_limits["sample::draw"];
        assert_eq!(draw.max_steps, Some(120));
        assert_eq!(draw.time_limit, Some(Duration::from_secs(5)));
        assert_eq!(draw.max_paths, Some(13));
        assert_eq!(draw.work_limit, Some(2400000));
        assert_eq!(draw.max_depth, None);
        assert_eq!(opts.function_limits["total"].max_depth, Some(0));
        assert_eq!(opts.function_limits["total"].max_steps, None);
        assert_eq!(opts.function_limits["total"].time_limit, Some(Duration::ZERO));
    }

    #[test]
    fn function_limits_reject_invalid_and_repeated_settings() {
        assert!(parse(&["--function-limits"]).is_err_and(|e| e.contains("--function-limits")));
        for arg in [
            "draw",
            ":max-steps=120",
            "draw:",
            "draw:=120",
            "draw:max-steps",
            "draw:max-steps=",
            "draw:max-steps=1,",
            "draw:max-depth=-1",
            "draw:work-limit=18446744073709551616",
            "draw:time-limit=18446744073709551615",
            "draw:max-paths=1,max-paths=1",
            "draw:memory-limit=100",
            "draw:timeout=1",
            "draw:library-work-limit=1",
            "draw:strict-stack=1",
        ] {
            let result = parse(&["--function-limits", arg, "sample.o", "sample.c"]);
            assert!(result.is_err_and(|e| e.contains("--function-limits")), "{arg}");
        }
        let repeated = parse(&[
            "--function-limits",
            "draw:max-steps=120",
            "--function-limits",
            "draw:max-steps=130",
            "sample.o",
            "sample.c",
        ]);
        assert!(repeated.is_err_and(|e| e.contains("duplicate max-steps for draw")));
    }

    #[test]
    fn function_limits_require_source_verification() {
        let with_limits = |args: &[&str]| {
            let mut argv = vec!["--function-limits", "draw:max-steps=120"];
            argv.extend_from_slice(args);
            parse(&argv)
        };
        for args in [
            &["--compare", "old.o", "new.o", "sample.c"][..],
            &["--discover", "sample.o"],
            &["--dump-binary", "draw", "sample.o"],
        ] {
            assert!(with_limits(args).is_err_and(|e| e.contains("--function-limits")));
        }
        assert!(with_limits(&["--discover", "sample.o", "sample.c"]).is_ok());
        assert!(with_limits(&["--compile-commands", "compile_commands.json", "sample.o"]).is_ok());
    }
}

fn split_define(d: &str) -> (String, String) {
    match d.split_once('=') {
        Some((k, v)) => (k.to_string(), v.to_string()),
        None => (d.to_string(), "1".to_string()),
    }
}

/// `--compare`: the first source argument is the new binary.
fn run_compare(a: Args) -> Result<ExitCode, String> {
    let paths = [a.binary.clone(), a.sources[0].clone()];
    let mut images = Vec::new();
    for (path, side) in paths.iter().zip(&a.sides) {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut extra = Vec::new();
        for (p, addr) in a.loads.iter().chain(&side.loads) {
            extra.push((std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?, *addr));
        }
        let mut symtabs = Vec::new();
        for p in a.symbols.iter().chain(&side.symbols) {
            symtabs.push(std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?);
        }
        let mut image = cverif::inputs::load(
            &bytes,
            side.base.unwrap_or(a.base),
            &extra,
            &symtabs,
            side.static_base.or(a.static_base),
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
        set_core(
            &mut image,
            &bytes,
            side.cpu.as_deref().or(a.cpu.as_deref()),
            side.fpu.as_deref().or(a.fpu.as_deref()),
            a.unalign_trp_clear,
        )?;
        images.push(image);
    }
    // The sources of each image: those given for both, taken from the image's own tree when
    // it has one, and its own.
    let mut progs = Vec::new();
    let any = a.sources.len() > 1 || a.sides.iter().any(|s| !s.sources.is_empty());
    if any {
        for (image, side) in images.iter().zip(&a.sides) {
            let at = |p: &PathBuf| match &side.root {
                Some(r) if p.is_relative() => r.join(p),
                _ => p.clone(),
            };
            let mut files = Vec::new();
            for s in a.sources[1..].iter().map(at).chain(side.sources.iter().cloned()) {
                files.extend(cverif::c::collect_sources(&s).map_err(|e| format!("{}: {e}", s.display()))?);
            }
            if files.is_empty() {
                return Err("no C or Rust source files found".into());
            }
            let mut copts = a.copts.with_target(image);
            copts.include_dirs = copts.include_dirs.iter().map(at).collect();
            progs.push(cverif::c::parse_files(&files, &copts)?);
        }
    }
    let opts = {
        let mut built = cverif::bindiff::Options::default();
        built.verify = a.opts.clone();
        built.assume = a.assume.clone();
        built.explain = a.explain.is_some();
        built
    };
    let src = (!progs.is_empty()).then(|| (&progs[0], &progs[1]));
    let mut cmp = cverif::bindiff::compare(&images[0], &images[1], src, &opts);
    if a.unalign_trp_clear {
        cmp.image_assumptions.push(("unalign-trp-clear", UNALIGN_TRP_CLEAR));
    }
    print!("{}", cmp.render());
    if let Some(p) = &a.json {
        let (old, new) = (paths[0].display().to_string(), paths[1].display().to_string());
        std::fs::write(p, cmp.json(&old, &new)).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(if cmp.differs() || cmp.may_differ() {
        ExitCode::from(1)
    } else if !cmp.unmatched_only.is_empty() {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    })
}

fn run(mut a: Args) -> Result<ExitCode, String> {
    if a.compare {
        return run_compare(a);
    }
    cverif::timing::mark("start");
    // (The progress log is the run's own: started empty, then appended to as functions are
    // verified, by every round of verification the run makes.)
    if let Some(p) = a.opts.progress.as_ref().filter(|p| p.as_os_str() != "-") {
        std::fs::File::create(p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    let bytes = std::fs::read(&a.binary).map_err(|e| format!("{}: {e}", a.binary.display()))?;
    let mut extra = Vec::new();
    for (p, addr) in &a.loads {
        extra.push((std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?, *addr));
    }
    let mut symtabs = Vec::new();
    for p in &a.symbols {
        symtabs.push(std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?);
    }
    let mut image = if a.discover {
        let mut image = cverif::discover::open(&bytes, a.base, &extra, &symtabs, &mut a.dopts)
            .map_err(|e| format!("{}: {e}", a.binary.display()))?;
        if a.static_base.is_some() {
            image.static_base = a.static_base;
        }
        image
    } else {
        cverif::inputs::load(&bytes, a.base, &extra, &symtabs, a.static_base)
            .map_err(|e| format!("{}: {e}", a.binary.display()))?
    };
    set_core(
        &mut image,
        &bytes,
        a.cpu.as_deref(),
        a.fpu.as_deref(),
        a.unalign_trp_clear,
    )?;
    for &(lo, hi) in &a.data {
        image.set_aside.push((lo, hi, "declared by the user (--data)".into()));
    }
    for &(lo, hi) in &a.unknown {
        image.set_unknown(lo, hi);
        image
            .set_aside
            .push((lo, hi, "declared by the user (--unknown)".into()));
    }
    let mut discovery: Option<cverif::discover::Discovery> = None;
    if a.discover && a.sources.is_empty() && a.compile_commands.is_empty() {
        let found = cverif::discover::discover(&image, &a.dopts);
        print!("{}", found.discovery.render(a.verbose));
        if let Some(p) = &a.emit_symbols {
            cverif::discover::write_atomic(p, found.discovery.symbols_text(&found.image).as_bytes())
                .map_err(|e| format!("{}: {e}", p.display()))?;
        }
        if let Some(p) = &a.json {
            let text = format!("{{\n  \"discovery\": {}\n}}\n", found.discovery.json());
            std::fs::write(p, text).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        image = found.image;
        discovery = Some(found.discovery);
    }
    let style = if a.full {
        cverif::explain::Style::full()
    } else {
        cverif::explain::Style::default()
    };
    for spec in &a.dump_binary {
        let mut budget = cverif::explain::binary::Budget::default();
        if a.full {
            budget.max_paths = a.opts.limits.max_paths;
        }
        print!(
            "{}",
            cverif::explain::binary::dump_binary(&image, spec, style, &budget)?
        );
    }
    if a.sources.is_empty() && a.compile_commands.is_empty() {
        return Ok(ExitCode::SUCCESS);
    }
    let explicit_only = a.opts.only.len();
    if a.dump_all || !a.dump.is_empty() {
        a.opts.dump = if a.full { usize::MAX } else { 32 };
        if !a.dump_all {
            a.opts.only.extend(a.dump.iter().cloned());
        }
    }
    cverif::timing::mark("load image");
    let mut files = Vec::new();
    for s in &a.sources {
        files.extend(cverif::c::collect_sources(s).map_err(|e| format!("{}: {e}", s.display()))?);
    }
    // Assembly sources (`.S`, `.s`) named on the command line are compared with the binary
    // instruction by instruction; they are not C.
    let is_asm = |f: &std::path::PathBuf| f.extension().is_some_and(|e| e == "S" || e == "s");
    for f in files.iter().filter(|f| is_asm(f)) {
        let text = std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))?;
        a.opts.asm_sources.push((f.display().to_string(), text));
    }
    files.retain(|f| !is_asm(f));
    // The files of the compilation databases, each with the options of its command line.
    let mut preprocessed = std::collections::HashSet::new();
    for db in &a.compile_commands {
        let text = std::fs::read_to_string(db).map_err(|e| format!("{}: {e}", db.display()))?;
        let dir = db.parent().map_or_else(PathBuf::new, |d| d.to_path_buf());
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        let entries = cverif::c::ccdb::parse(&text, &dir).map_err(|e| format!("{}: {e}", db.display()))?;
        for e in entries {
            if is_asm(&e.path) {
                let text = std::fs::read_to_string(&e.path).map_err(|x| format!("{}: {x}", e.path.display()))?;
                let name = e.path.display().to_string();
                // (The build's command says whether the file is preprocessed; nothing says
                // it of a file named on cverif's own command line.  A file that one command
                // preprocesses and another does not is read with the caution of the first.)
                if e.preprocessed != Some(false) {
                    a.opts.asm_plain.remove(&name);
                    preprocessed.insert(name.clone());
                } else if !preprocessed.contains(&name) {
                    a.opts.asm_plain.insert(name.clone());
                }
                a.opts.asm_sources.push((name, text));
            } else if e.path.extension().is_some_and(|x| x == "c") {
                // (A file compiled twice, with different options, is read as its first entry.)
                if !files.contains(&e.path) {
                    files.push(e.path.clone());
                    a.copts.per_file.push((e.path, e.unit));
                }
            } else {
                eprintln!("cverif: warning: {}: not C or assembly, left out", e.path.display());
            }
        }
    }
    if files.is_empty() && a.opts.asm_sources.is_empty() {
        return Err("no C, Rust or assembly source files found".into());
    }
    let copts = a.copts.with_target(&image);
    let (prog, skipped) = cverif::c::parse_files_lenient(&files, &copts)?;
    for (file, why) in &skipped {
        eprintln!("cverif: warning: skipping {}: {why}", file.display());
    }
    if prog.units.is_empty() && a.opts.asm_sources.is_empty() {
        return Err("none of the C or Rust source files could be parsed".into());
    }
    let rust_units = prog.units.iter().filter(|name| name.ends_with(".rs")).count();
    let rust_only = rust_units > 0 && rust_units == prog.units.len();
    let data_only_rust = rust_only && a.opts.asm_sources.is_empty() && !prog.funcs.iter().any(|f| f.body.is_some());
    if data_only_rust && !prog.globals.iter().any(|g| g.defined) {
        return Err("no Rust function definitions or readable statics found (see docs/rust.md)".into());
    }
    // The marks of the symbol table mean what the same --constant-time, --secret and --public
    // mean.
    let tagged = cverif::inputs::tag_options(&image.tags);
    cverif::ct::validate(&prog, &tagged).map_err(|e| format!("{e} (a mark of the symbol table)"))?;
    a.opts.ct.funcs.extend(tagged.funcs);
    a.opts.ct.secrets.extend(tagged.secrets);
    a.opts.ct.public.extend(tagged.public);
    cverif::ct::validate(&prog, &a.opts.ct)?;
    // (`caller-frame=N` marks mean what --caller-frame NAME:N means.)
    a.opts.caller_frames.extend(cverif::inputs::caller_frames(&image.tags));
    for (name, _) in &a.opts.caller_frames {
        if !prog.funcs.iter().any(|f| *f.name == **name && f.body.is_some()) {
            return Err(format!("--caller-frame {name}: the source defines no function {name}"));
        }
    }
    cverif::timing::mark("parse sources");
    // Large generated units leave free pages in the parsing threads'
    // allocator arenas. Give them back before starting the proof workers.
    let gate = cverif::mem::limit_marks().map_or(usize::MAX, |(gate, _)| gate);
    let mut used = cverif::mem::in_use();
    if used > gate || used.saturating_sub(cverif::mem::live_bytes()) > 128 << 20 {
        cverif::mem::release_free();
        used = cverif::mem::in_use();
    }
    // (Under a limit on memory that the program itself nearly fills, what follows is slow
    // or given up: said now, not found out from the report.)
    if used > gate {
        eprintln!(
            "cverif: warning: the sources as read take {} MB of the {} MB the run keeps its memory under ({}): \
             while that lasts functions are verified one at a time, and one that needs more than is left \
             is given up (BOUNDED, out of memory)",
            used >> 20,
            cverif::mem::limit() >> 20,
            MEMORY_LIMIT_FROM.get().map_or("--memory-limit", |s| s.as_str())
        );
    }
    let mut preset = cverif::verify::Preset::default();
    // (An explanation is not kept in the cache: with --explain everything is established afresh.)
    if a.explain.is_some() {
        a.opts.cache = None;
    }
    let mut settled: Option<cverif::verify::Report> = None;
    if a.discover {
        let (mut found, mut p) = cverif::discover::discover_with_source(&image, &prog, &a.dopts, &a.opts);
        let emit = |found: &cverif::discover::Analysis| -> Result<(), String> {
            match &a.emit_symbols {
                Some(path) => {
                    cverif::discover::write_atomic(path, found.discovery.symbols_text(&found.image).as_bytes())
                        .map_err(|e| format!("{}: {e}", path.display()))
                }
                None => Ok(()),
            }
        };
        // The table as matching leaves it is on disk before verification starts: what an
        // interrupted run leaves behind is whole.
        emit(&found)?;
        cverif::timing::mark("discover");
        let (report, retracted) = cverif::discover::settle(&prog, &mut found, &mut p, &a.opts);
        if !retracted.is_empty() {
            emit(&found)?;
        }
        print!("{}", found.discovery.render(a.verbose));
        for (name, addr, why) in &retracted {
            println!("  name taken back: {name} at {addr:#x} ({why})");
        }
        println!();
        image = found.image;
        discovery = Some(found.discovery);
        preset = p;
        settled = Some(report);
    }
    let image = image;
    cverif::timing::mark("discover");
    let mut report = match settled {
        Some(r) => r,
        None => cverif::verify::verify_with(&prog, &image, &a.opts, &preset),
    };
    if !report.function_limit_errors.is_empty() {
        return Err(report.function_limit_errors.join("\n"));
    }
    // --dump adds implicit filters. Only explicit --only names are required.
    if a.opts.only.len() > explicit_only {
        report
            .unmatched_only
            .retain(|name| a.opts.only[..explicit_only].contains(name));
    }
    // A data-only crate can still expose initialized storage. If every
    // object was folded away or left unmatched, there was nothing to check.
    if data_only_rust && report.data_checked == 0 && report.data_issues.is_empty() {
        return Err("no Rust function definitions or comparable statics found (see docs/rust.md)".into());
    }
    cverif::timing::mark("coverage accounting");
    report.skipped_sources = skipped
        .iter()
        .map(|(f, e)| (f.display().to_string(), e.clone()))
        .collect();
    if !rust_only {
        report.source_assumptions.extend(a.copts.assumptions(&image));
    }
    if a.unalign_trp_clear {
        report
            .source_assumptions
            .push(("--unalign-trp-clear".into(), UNALIGN_TRP_CLEAR.into()));
    }
    if rust_units > 0 && a.opts.rust_panic_abort {
        report.source_assumptions.push((
            "Rust".into(),
            if a.opts.rust_panic_immediate_abort {
                "panic=immediate-abort with unobserved diagnostics and terminal Thumb UDF #254".into()
            } else {
                "panic=abort with unobserved diagnostics and terminal unresolved core panic imports".into()
            },
        ));
    }
    if rust_units > 0 && copts.rust.overflow_checks {
        report
            .source_assumptions
            .push(("Rust".into(), "overflow-checks=on for standalone files".into()));
    }
    if rust_units > 0 && (copts.rust.complete || !copts.rust.cfg.is_empty()) {
        let how = if copts.rust.complete {
            "all enabled predicates"
        } else {
            "known predicates"
        };
        let cfg = copts.rust.cfg.iter().cloned().collect::<Vec<_>>().join(", ");
        report
            .source_assumptions
            .push(("Rust cfg".into(), format!("{how} [{cfg}]")));
    }
    for target in &copts.rust_targets {
        let opts = &target.options;
        let name = opts.crate_name.as_deref().unwrap_or_default();
        let flags = opts.cfg.iter().cloned().collect::<Vec<_>>().join(", ");
        let checks = if opts.overflow_checks { "on" } else { "off" };
        // (One of several packages of that crate name: its items go by a name of their own.)
        let named = target.instance().map_or(String::new(), |i| format!(", named {i}"));
        report.source_assumptions.push((
            format!("Cargo {name}"),
            format!(
                "{} with cfg [{flags}], overflow-checks={checks}{named}",
                target.path.display()
            ),
        ));
        for (dependency, path) in target.dependencies() {
            report.source_assumptions.push((
                format!("Cargo {name} dependency {dependency}"),
                path.display().to_string(),
            ));
        }
    }
    // (What is taken as known of GCC, unit by unit, is named with how the source was read,
    // and where cverif's command line said otherwise than a unit's records.)
    // (And where that reading is from: the image's records, cverif's command line.)
    let c_read_as = || {
        let mut s = copts.target_read_as().describe();
        let from = copts.read_as_origin(&image);
        if !from.is_empty() {
            s.push_str(&format!(" ({from})"));
        }
        s
    };
    let mut read_as = if rust_units == 0 {
        c_read_as()
    } else {
        let mut description = if copts.rust_targets.is_empty() {
            let checks = if copts.rust.overflow_checks { "on" } else { "off" };
            format!("Rust (32-bit Thumb, -C overflow-checks={checks} for ordinary arithmetic)")
        } else {
            "Rust (32-bit Thumb, per-crate Cargo settings)".to_string()
        };
        if !rust_only {
            description.push_str(", C as ");
            description.push_str(&c_read_as());
        }
        description
    };
    if let Some(facts) = prog.gcc_facts_described() {
        read_as.push_str(", ");
        read_as.push_str(&facts);
    }
    if let Some(compilers) = prog.compilers_described() {
        read_as.push_str(", ");
        read_as.push_str(&compilers);
    }
    if let Some(assumed) = prog.assumed_compilers_described() {
        report
            .source_assumptions
            .push(("compiler of units without a record".to_string(), assumed));
    }
    report.source_read_as = Some(read_as);
    for note in prog.build_fact_notes() {
        report
            .source_assumptions
            .push(("records taken over the command line".to_string(), note));
    }
    cverif::timing::mark("report: start");
    print_report(&report, &image, a.verbose, a.explain_flags, rust_only);
    cverif::timing::mark("report: text");
    if let Some(d) = &discovery {
        // A name that discovery chose is a hypothesis unless a symbol table gave it.
        let guessed = |f: &cverif::verify::FuncReport| {
            d.matches
                .iter()
                .any(|m| m.source == f.name && m.addr == f.addr && m.how != "given")
        };
        let n = (report.funcs.iter())
            .filter(|f| matches!(f.status, cverif::verify::Status::Mismatch(_)) && guessed(f))
            .count();
        let weak = |how: &str| {
            matches!(
                how,
                "conditional" | "ambiguous" | "bounded" | "by-data" | "by-calls" | "recognised"
            )
        };
        let hyp = d.matches.iter().filter(|m| weak(m.how)).count();
        if hyp > 0 {
            println!(
                "note: the results above hold for the recovered symbol table, in which {hyp} name(s) are not proved \
                 (conditional, ambiguous, bounded, by-data, by-calls, recognised: see the discovery above); a result that \
                 calls such a function rests on its name"
            );
        }
        if n > 0 {
            println!(
                "note: {n} of the mismatches are in functions that discovery named (no symbol table gave the name): \
                 either the code differs from the source, or it is another function"
            );
        }
    }
    // A table that `--discover --emit-symbols` wrote is not a symbol table from the build:
    // each name in it is as good as the provenance written after it, with or without the
    // header line of the file.  (A table without that column is the user's own statement.)
    if discovery.is_none() {
        let mut prov: Vec<(u32, String, String)> = Vec::new();
        for p in &a.symbols {
            if let Ok(t) = std::fs::read_to_string(p) {
                prov.extend(cverif::discover::provenance(&t));
            }
        }
        if !prov.is_empty() {
            let r = cverif::discover::rests_on(&report, &prov);
            let pct = |x: (usize, usize)| if x.1 == 0 { 0.0 } else { 100.0 * x.0 as f64 / x.1 as f64 };
            println!(
                "note: the symbol table carries the provenance column of --discover: {} of the {} proved functions \
                 rest on names that the user did not give, {} of them ({} code bytes) on names that are not proved \
                 either (conditional, bounded, by-data, by-calls, ambiguous, speculative): those results hold if the \
                 names are right.  Binary coverage without the code under such names: {:.1}% ({} of {} bytes), \
                 against {:.1}% as counted above",
                r.found,
                r.proved,
                r.soft,
                r.soft_bytes,
                pct(r.bin_firm),
                r.bin_firm.0,
                r.bin_firm.1,
                pct(r.bin)
            );
        }
    }
    print_details(&report, &image, &prog, &a, style);
    if a.list_unsupported {
        list_unsupported(&report);
    }
    let bin_name = a.binary.display().to_string();
    let write = |path: &std::path::Path, data: &[u8]| -> Result<(), String> {
        std::fs::write(path, data).map_err(|e| format!("{}: {e}", path.display()))
    };
    if let Some(path) = &a.lcov {
        write(path, cverif::report::lcov(&report).as_bytes())?;
    }
    if let Some(path) = &a.drcov {
        write(path, &cverif::report::drcov(&report, &image, &bin_name))?;
    }
    cverif::timing::mark("report: details, lcov, drcov");
    if let Some(path) = &a.json {
        let mut json = cverif::report::json(&report, &image, &bin_name);
        if let Some(d) = &discovery
            && let Some(i) = json.rfind('}')
        {
            json.truncate(i);
            json = format!("{},\n  \"discovery\": {}\n}}\n", json.trim_end(), d.json());
        }
        write(path, json.as_bytes())?;
    }
    cverif::timing::mark("reports");
    let given_up = cverif::mem::functions_given_up();
    if given_up > 0 {
        let limit = match cverif::mem::limit() {
            0 => String::new(),
            n => format!(
                " (the run keeps its memory under {} MB: {})",
                n >> 20,
                MEMORY_LIMIT_FROM.get().map_or("--memory-limit", |s| s.as_str())
            ),
        };
        // (A function that went on for long after it was asked: its work looked at nothing
        // meanwhile, and the limit did not hold it back for that long.)
        let slow = match cverif::mem::slowest_answer_ms() {
            ms if ms >= 1000 => format!(
                "; a function that was asked to give up went on for {ms} ms first, in work that does not look \
                 whether it is asked, and the memory in use was not held back meanwhile"
            ),
            _ => String::new(),
        };
        let retried = cverif::mem::completed_memory_retries();
        if retried == given_up {
            eprintln!(
                "cverif: note: memory pressure interrupted {given_up} verification attempt(s). \
                 All returned a result on retry{limit}{slow}"
            );
        } else {
            eprintln!(
                "cverif: warning: out of memory: the verification of a function was given up {given_up} time(s) to go \
                 on with the others (BOUNDED, out of memory, where the function has no other result). \
                 {retried} returned a result on retry{limit}. A lower -j needs less memory{slow}"
            );
        }
    }
    if let Some((count, most)) = cverif::mem::mappings_exhausted() {
        eprintln!(
            "cverif: warning: {} (an allocation failed because the process had as many memory mappings as the \
             kernel gives one, whatever memory was free)",
            cverif::mem::mappings_exhausted_note(count, most)
        );
    }
    Ok(if report.has_mismatch() {
        ExitCode::from(1)
    } else if !report.unmatched_only.is_empty() {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    })
}

/// Why functions could not be verified, most frequent reason first.  Source locations are
/// dropped from the reason so that one construct used in many places is one line.
fn list_unsupported(r: &Report) {
    let mut groups: Vec<(String, Vec<&str>)> = Vec::new();
    for f in &r.funcs {
        let Status::Unsupported(why) = &f.status else { continue };
        let mut key = why.as_str();
        // "reason (file:line)" -> "reason"
        if key.ends_with(')')
            && let Some(i) = key.rfind(" (")
            && key[i..].contains(':')
        {
            key = &key[..i];
        }
        let key = match key.strip_prefix("calls ") {
            Some(rest) => match rest.split_once(": ") {
                Some((_, inner)) => format!("calls a function that is unsupported: {inner}"),
                None => key.to_string(),
            },
            None => key.to_string(),
        };
        match groups.iter_mut().find(|g| g.0 == key) {
            Some(g) => g.1.push(&f.name),
            None => groups.push((key, vec![&f.name])),
        }
    }
    groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    println!();
    println!(
        "unsupported:     {} functions, {} distinct reasons",
        groups.iter().map(|g| g.1.len()).sum::<usize>(),
        groups.len()
    );
    for (why, names) in &groups {
        let shown: Vec<&str> = names.iter().copied().take(4).collect();
        let more = if names.len() > shown.len() { ", ..." } else { "" };
        println!("  {:>4}  {why}  [{}{more}]", names.len(), shown.join(", "));
    }
}

fn print_report(r: &Report, image: &Image, verbose: bool, explain_flags: bool, rust_only: bool) {
    let width = r.funcs.iter().map(|f| f.name.len()).max().unwrap_or(8);
    for f in &r.funcs {
        let mut line = format!(
            "{:<12} {:<width$}  {:>5} bytes  {:>4} paths  {:>6} ms",
            f.status.label(),
            f.name,
            f.size,
            f.paths,
            f.millis
        );
        if f.cached {
            line.push_str("  (cached)");
        }
        if !f.status.detail().is_empty() {
            line.push_str(&format!("  {}", f.status.detail()));
        }
        // What the result rests on that is not itself proved.
        let open: Vec<String> = (f.modulo.iter())
            .filter(|m| m.1 != "PROVED")
            .map(|m| format!("{}: {}", m.0, m.1))
            .collect();
        if !open.is_empty() && matches!(f.status, Status::Proved | Status::Bounded(_)) {
            line.push_str(&format!("  (modulo {})", open.join(", ")));
        }
        if let Some(n) = &f.note {
            line.push_str(&format!("  ({n})"));
        }
        if let Some(ct) = &f.constant_time
            && matches!(f.status, Status::Proved | Status::Bounded(_))
        {
            line.push_str(&format!("  [{}", ct.note));
            let open: Vec<String> = (ct.rests_on.iter())
                .filter(|c| c.1 != "proved")
                .map(|c| format!("{}: {}", c.0, c.1))
                .collect();
            if !open.is_empty() {
                line.push_str(&format!(", depends on {}", open.join(", ")));
            }
            line.push(']');
        }
        if f.assembly && matches!(f.status, Status::Proved) {
            line.push_str("  (assembly: every instruction is the source's)");
        }
        if let Some(what) = f.library {
            line.push_str(&format!("  (library: {what})"));
        }
        if matches!(f.status, Status::Proved | Status::Bounded(_)) {
            if let Some(g) = &f.given {
                line.push_str(&format!("  ({g})"));
            }
            if !f.assumes.is_empty() {
                line.push_str(&format!("  (assuming {})", f.assumes.join(", ")));
            }
        }
        // (A difference found in a unit read as built by a compiler that is only assumed:
        // another compiler may have read the source otherwise.)
        if matches!(f.status, Status::Mismatch(_))
            && let Some(a) = (f.assumes.iter()).find(|a| a.ends_with(cverif::verify::ASSUMED_COMPILER))
        {
            line.push_str(&format!("  (assuming {a}: --compiler)"));
        }
        // (A difference that no call of the function in the sources reaches.)
        if matches!(f.status, Status::Mismatch(_))
            && let Some(calls) = &f.source_calls
        {
            line.push_str(&format!("  ({})", calls.text()));
        }
        if !f.hazards.is_empty() {
            let kind = match (f.hazards.iter().any(|h| !h.write), f.hazards.iter().any(|h| h.write)) {
                (true, true) => "read and store",
                (false, true) => "store",
                _ => "read",
            };
            line.push_str(&format!("  (hazard: {kind} below the stack pointer)"));
        }
        println!("{line}");
        if let Some(a) = &f.modular_attempt {
            let mut line = format!(
                "  Earlier modular attempt before following {} proved {} path{} conditionally ({} source points, {} binary bytes, excluded from totals)",
                a.followed,
                a.paths,
                if a.paths == 1 { "" } else { "s" },
                a.source_points,
                a.binary_bytes
            );
            if !a.modulo.is_empty() {
                let deps: Vec<_> = a
                    .modulo
                    .iter()
                    .map(|(name, status)| format!("{name}: {status}"))
                    .collect();
                line.push_str(&format!("  (modulo {})", deps.join(", ")));
            }
            if let Some(g) = &a.given {
                line.push_str(&format!("  ({g})"));
            }
            if !a.assumes.is_empty() {
                line.push_str(&format!("  (assuming {})", a.assumes.join(", ")));
            }
            println!("{line}");
        }
        // The further violations of a constant-time claim, one line each: those of the
        // function's own code past the first, then each callee given secrets that is not
        // constant time (the first of these is the verdict's when the code has none).
        if let Some(ct) = &f.constant_time
            && matches!(f.status, Status::CtViolation(_))
        {
            let own = (ct.violations.iter().skip(1)).map(|(v, src)| v.text(image, src.as_ref()));
            let skip = usize::from(ct.violations.is_empty());
            let callees = (ct.callee_violations.iter().skip(skip))
                .map(|(name, why)| format!("gives secrets to {name}, which is not constant time: {why}"));
            for more in own.chain(callees) {
                println!("{:<12} {:<width$}  also: {more}", "", "");
            }
            for more in &ct.after_indirect {
                println!("{:<12} {:<width$}  conditional: {more}", "", "");
            }
            // (Said when the list is not complete: checks past the first were not all made.)
            if let Some(cut) = &ct.cut_short {
                println!("{:<12} {:<width$}  also: {cut}", "", "");
            }
        }
        if verbose {
            for h in &f.hazards {
                println!(
                    "{:<12} {} {} byte(s) below the stack pointer at {:#x}: unsafe if an exception is taken there",
                    "",
                    if h.write { "stores" } else { "reads" },
                    h.size,
                    h.pc
                );
            }
        }
    }
    for d in &r.data_issues {
        println!("{:<12} {d}", "DATA");
    }
    for d in &r.data_unverified {
        println!("{:<12} {d}", "DATA-UNVERIF");
    }
    for (file, why) in &r.skipped_sources {
        println!("{:<12} {file}: {why}", "SKIPPED");
    }
    for l in &r.asm_lints {
        let file = l.file.rsplit('/').next().unwrap_or(&l.file);
        let mut line = format!(
            "{:<12} {file}:{} in {}: inline asm could be written in C (`{}`)",
            "ASM-LINT",
            l.line,
            l.func,
            l.insns.join("; ")
        );
        if let Some(s) = &l.suggestion {
            line.push_str(&format!(": use {s}"));
        }
        println!("{line}");
    }
    let count = |p: fn(&Status) -> bool| r.funcs.iter().filter(|f| p(&f.status)).count();
    let proved = count(|s| matches!(s, Status::Proved));
    let mismatched = count(|s| matches!(s, Status::Mismatch(_)));
    println!();
    println!(
        "functions:       {proved} proved, {} bounded, {mismatched} mismatched, {} inconclusive, {} unsupported",
        count(|s| matches!(s, Status::Bounded(_))),
        count(|s| matches!(s, Status::Inconclusive(_))),
        count(|s| matches!(s, Status::Unsupported(_))),
    );
    let unstarted = r.funcs.iter().filter(|f| f.not_started()).count();
    if unstarted > 0 {
        println!("                 {unstarted} of the bounded not started: run deadline reached (--timeout)");
    }
    let stopped = (r.funcs.iter())
        .filter(|f| f.status.detail().starts_with("out of memory"))
        .count();
    if stopped > 0 {
        println!("                 {stopped} of the bounded given up: the process ran out of memory");
    }
    if r.funcs.iter().any(|f| f.constant_time.is_some()) || !r.constant_time_not_selected.is_empty() {
        let claim = |c: &str| {
            r.funcs
                .iter()
                .filter(|f| f.constant_time.as_ref().is_some_and(|o| o.claim == c))
                .count()
        };
        // (The violations whose list is cut short are said apart: they are violations, but
        // what else in them is one was not all checked.)
        let cut = (r.funcs.iter())
            .filter(|f| f.constant_time.as_ref().is_some_and(|o| o.cut_short.is_some()))
            .count();
        let cut = if cut > 0 {
            format!(" ({cut} not all listed)")
        } else {
            String::new()
        };
        // (Not established for want of any check at all: the deadline came first, or
        // the binary differs.)
        let not_checked =
            |o: &cverif::ct::Outcome| o.claim == "inconclusive" && o.note.starts_with("constant time not checked");
        let unchecked = (r.funcs.iter())
            .filter(|f| f.constant_time.as_ref().is_some_and(not_checked))
            .count();
        let unchecked = if unchecked > 0 {
            format!(" ({unchecked} not checked)")
        } else {
            String::new()
        };
        println!(
            "constant time:   {} proved, {} bounded, {} violations{cut}, {} not established{unchecked}",
            claim("proved"),
            claim("bounded"),
            claim("violation"),
            claim("inconclusive") + claim("unsupported")
        );
        // (A check that did not run gave no callee anything: those are not checked for
        // what it gives them, and their own lines cannot say so.)
        // (Of those: a violation, or a result a check that was not made leaves open, names
        // the functions too, on its own line.)
        let callers = (r.funcs.iter())
            .filter(|f| (f.constant_time.as_ref()).is_some_and(|o| not_checked(o) && !o.not_reached.is_empty()))
            .count();
        if callers > 0 {
            println!(
                "                 {callers} of the not checked call functions that are not checked for the secrets they may give them (named in their results)"
            );
        }
        // (The marks that the run did not look at: a run of some functions only.)
        let apart = r.constant_time_not_selected.len();
        if apart > 0 {
            println!(
                "                 {apart} more function{} marked constant time not checked: not among those --only selects, and given no secret by them",
                if apart == 1 { "" } else { "s" }
            );
        }
    }
    let hazards = r.funcs.iter().filter(|f| !f.hazards.is_empty()).count();
    if hazards > 0 {
        println!(
            "hazards:         {hazards} function(s) access memory below the stack pointer: unsafe if an exception is taken there (-v lists them, --strict-stack makes them mismatches)"
        );
    }
    let solid = r.funcs.iter().filter(|f| f.unconditional).count();
    if r.funcs.iter().any(|f| !f.modulo.is_empty()) {
        println!(
            "                 of the proved, {solid} rest only on proved functions; {} call a function that is not",
            proved - solid
        );
    }
    if !r.asm_lints.is_empty() {
        println!(
            "inline asm:      {} statement{} could be written in C (not counted in the score)",
            r.asm_lints.len(),
            if r.asm_lints.len() == 1 { "" } else { "s" }
        );
    }
    println!(
        "source coverage: {:5.1}%  ({} of {} statements and branches proved)",
        100.0 * r.src_coverage(),
        r.src.0,
        r.src.1
    );
    if !r.src_no_code.is_empty() {
        println!(
            "  {} more statements have no code: a constant condition rules them out (-v lists them)",
            r.src_no_code.len()
        );
    }
    if !r.skipped_sources.is_empty() {
        println!(
            "  {} source file(s) could not be read: what they define is not in these figures",
            r.skipped_sources.len()
        );
    }
    println!(
        "binary coverage: {:5.1}%  ({} of {} code bytes proved)",
        100.0 * r.bin_coverage(),
        r.bin.0,
        r.bin.1
    );
    if r.bin_constants > 0 {
        println!(
            "  {} of the proved bytes are constants among the code, equal to the source's",
            r.bin_constants
        );
    }
    if r.unexplained > 0 {
        println!(
            "  {} bytes outside the known code are unaccounted for (no proved path reads them, no source \
             object has their value): counted as unproved (-v lists them; see --data and --discover)",
            r.unexplained
        );
    }
    // Per declared or classified range: the bytes of it that nothing else accounts for.
    for (lo, hi, why) in &image.set_aside {
        let n: u32 = r
            .set_aside
            .iter()
            .map(|x| x.1.min(*hi).saturating_sub(x.0.max(*lo)))
            .sum();
        if n > 0 {
            println!(
                "  not counted: {n} of the {} bytes at {lo:#x}-{hi:#x}, taken to be data: {why}",
                hi - lo
            );
        }
    }
    let objects = cverif::report::object_coverage(r, image);
    if objects.len() > 1 {
        // Directories of object files and archives say nothing here.
        let short = |n: &str| n.rsplit('/').next().unwrap_or(n).to_string();
        let w = objects
            .iter()
            .map(|o| short(&o.0).len().max(9))
            .max()
            .unwrap_or(9)
            .min(60);
        for (name, proved, total) in &objects {
            let name = if name.is_empty() {
                "(unknown)".to_string()
            } else {
                short(name)
            };
            println!(
                "  {name:<w$}  {:5.1}%  ({proved} of {total})",
                100.0 * *proved as f64 / (*total).max(1) as f64
            );
        }
    }
    if objects.len() > 20 {
        // At this size: where the unproved code is.
        let (objects, dirs) = cverif::report::coverage_tables(r, image);
        let pct = |p: usize, t: usize| 100.0 * p as f64 / t.max(1) as f64;
        println!("code by source directory:");
        for (d, proved, total, n) in &dirs {
            let d = if d.is_empty() { "." } else { d };
            println!(
                "  {d:<28} {:5.1}%  ({proved} of {total} bytes, {n} object(s))",
                pct(*proved, *total)
            );
        }
        let mut worst: Vec<&cverif::report::ObjectCoverage> = objects.iter().filter(|o| o.has_source).collect();
        worst.sort_by_key(|o| std::cmp::Reverse(o.total - o.proved));
        println!("most unproved code, by object with source:");
        for o in worst.iter().take(12) {
            println!(
                "  {:<28} {:>6} bytes unproved  ({:.1}% proved)",
                o.name,
                o.total - o.proved,
                pct(o.proved, o.total)
            );
        }
        let none: Vec<&cverif::report::ObjectCoverage> = objects.iter().filter(|o| !o.has_source).collect();
        if !none.is_empty() {
            let bytes: usize = none.iter().map(|o| o.total).sum();
            let mut names: Vec<String> = (none.iter())
                .map(|o| {
                    format!(
                        "{} ({})",
                        if o.name.is_empty() { "(unknown)" } else { &o.name },
                        o.total
                    )
                })
                .collect();
            names.truncate(12);
            println!(
                "no source function (not verified): {} object(s), {bytes} bytes: {}{}",
                none.len(),
                names.join(", "),
                if none.len() > 12 { ", ..." } else { "" }
            );
        }
    }
    println!(
        "initialised data: {} objects compared, {} differ{}",
        r.data_checked,
        r.data_issues.len(),
        if r.data_unverified.is_empty() {
            String::new()
        } else {
            format!(", {} not fully verified", r.data_unverified.len())
        }
    );
    if r.no_snan {
        let used: Vec<&str> = r.funcs.iter().filter(|f| f.no_snan).map(|f| f.name.as_str()).collect();
        println!(
            "assumptions:     no-snan (floating-point inputs are not signalling NaNs): applied in {} function(s){}",
            used.len(),
            if used.is_empty() || used.len() > 8 {
                String::new()
            } else {
                format!(": {}", used.join(", "))
            }
        );
    }
    if let Some(c) = &r.cert {
        // Share of the functions' run time spent in the checker (proof logging itself is
        // part of the solver's time).
        let total: u128 = r.funcs.iter().map(|f| f.millis).sum();
        println!(
            "{} ({:.1}% of {total} ms verifying)",
            c.summary(),
            100.0 * c.time.as_secs_f64() / (total.max(1) as f64 / 1000.0)
        );
    }
    println!("core:            {}", image.profile);
    let flags = cverif::detect::detect(image);
    print!("{}", flags.render(explain_flags));
    let source = r
        .source_read_as
        .clone()
        .unwrap_or_else(|| cverif::c::target::Target::for_image(image).describe());
    if rust_only {
        println!("source read as:  {source}");
    } else {
        // (Where each part is from, the description says itself: it was "taken from the
        // image's records" here whatever it said, also of a raw image, issue #250.)
        println!("source read as:  {source} (-D and -U override the macros this predefines)");
    }
    for (name, meaning) in &r.source_assumptions {
        println!("assumptions:     {name} ({meaning})");
    }
    if !rust_only {
        // (What holds of each unit: a unit built with -fno-strict-aliasing, and Rust code,
        // take nothing from the units built with the rule.)
        println!(
            "aliasing:        {}{}",
            match r.aliasing {
                "standard" => "ISO C effective types only (--standard-aliasing)",
                "off" => "no type-based assumption (-fno-strict-aliasing)",
                _ =>
                    "type-based (default): GCC's rule, beyond ISO C's effective types, where GCC built the code \
                  with strict aliasing (-O2, -O3, -Os or -fstrict-aliasing, as recorded or given); elsewhere a proof \
                  that needs it is verified again under ISO C's rules alone, and where the options are not known, \
                  also with none; none for an access made in the code of a unit built with -fno-strict-aliasing, \
                  or of Rust code that accesses raw memory, which may meet an access of any type",
            },
            match &r.aliasing_untyped {
                Some(units) => format!("; in this run {units}"),
                None => String::new(),
            }
        );
    }
    if r.veneers > 0 {
        println!(
            "linker stubs:    {} (each proved to be a jump to its target; a call to one is a call to the target)",
            r.veneers
        );
    }
    if !r.library_trusted.is_empty() {
        let names: Vec<String> = (r.library_trusted.iter())
            .map(|(n, size)| format!("{n} ({size} bytes)"))
            .collect();
        println!(
            "library unproved: {} (no contract their code is proved against: no result that rests on them is PROVED)",
            names.join(", ")
        );
    }
    for d in &r.library_differs {
        println!("library:         {d}: callers were compiled to rely on the library's meaning");
    }
    for name in &r.unmatched_only {
        println!("unmatched --only {name:?}: no function selected");
    }
    println!("score:           {:.1} / 100", r.score());
    let verdict = if !r.data_issues.is_empty() || mismatched != 0 {
        "MISMATCH - the binary does not match the source".into()
    } else if r.has_mismatch() {
        "CT-VIOLATION - a function marked constant time is not".into()
    } else if !r.unmatched_only.is_empty() {
        "INCOMPLETE - some --only names matched no function".into()
    } else {
        // The score measures coverage. A caller can cover every byte while its library contract remains unproved.
        match r.funcs.len() - proved {
            0 => "no difference found".into(),
            1 => "no difference found (1 function unproved)".into(),
            n => format!("no difference found ({n} functions unproved)"),
        }
    };
    println!("verdict:         {verdict}");
    if !r.absent.is_empty() && !verbose {
        println!(
            "not in binary:   {} source functions ({} statements and branches) have no code in this image: not verified, not counted (-v lists them)",
            r.absent.len(),
            r.absent_points
        );
    }
    if verbose && !explain_flags {
        for e in &flags.evidence {
            println!("  flag evidence: {e}");
        }
    }
    if verbose {
        for (n, s) in &r.unmatched {
            println!("  unmatched binary function: {n} ({s} bytes)");
        }
        for n in &r.absent {
            println!("  source function not found in binary: {n}");
        }
        for (f, l, func) in &r.src_no_code {
            println!("  no code (constant condition): {f}:{l} in {func}");
        }
    }
}

/// What `--explain` says of a result that carries no explanation of a path: what else there
/// is to show of it, or why there is no path to show.  Never that the function was not
/// verified: every function with a result was looked at, and a difference in particular was
/// found by comparing (issue #278: a MISMATCH and every CT-VIOLATION were said to be of a
/// function that "was not verified").
///
/// * A function that is not constant time: each instruction found, where it is in the source
///   and in the binary, and the two runs that tell it apart (the same public inputs, two
///   values of the secrets); then the callees it gives secrets to that are not constant
///   time, each with its own violation.
/// * A routine written in assembly, or a naked function: its bytes are compared with the
///   text of the source instruction by instruction, so a difference has no path and no input.
/// * Anything else says what kind of result it is, and that the line above is all of it.
fn unexplained(f: &cverif::verify::FuncReport, names: &cverif::explain::Names) -> String {
    use std::fmt::Write;
    let mut o = String::new();
    let ct = f
        .constant_time
        .as_ref()
        .filter(|_| matches!(f.status, Status::CtViolation(_)));
    if let Some(ct) = ct.filter(|ct| !ct.violations.is_empty() || !ct.callee_violations.is_empty()) {
        for (i, (v, source)) in ct.violations.iter().enumerate() {
            let label = if i == 0 { "violated:" } else { "also:" };
            let _ = writeln!(o, "  {label:<10} constant time: {}", v.reason);
            let mut at = Vec::new();
            if let Some((file, line)) = source {
                at.push(format!("source {file}:{line}"));
            }
            at.push(match names.locate(v.addr) {
                Some(s) => format!("binary {:#x} <{s}>", v.addr),
                None => format!("binary {:#x}", v.addr),
            });
            let _ = writeln!(o, "  at:        {}", at.join(", "));
            if !v.witness.is_empty() {
                let _ = writeln!(o, "  two runs:  {}", v.witness);
            }
        }
        for (name, why) in &ct.callee_violations {
            let _ = writeln!(
                o,
                "  in callee: {name}, which is given secrets here and is not constant time: {why}"
            );
        }
        for more in &ct.after_indirect {
            let _ = writeln!(o, "  conditional: {more}");
        }
        if let Some(cut) = &ct.cut_short {
            let _ = writeln!(o, "  also:      {cut}");
        }
        return o;
    }
    let by_text = "its bytes are compared with the text of its source instruction by instruction: \
                   there is no path and no input to show, the line above is the first difference";
    let why = match &f.status {
        _ if f.assembly => format!("a routine written in assembly: {by_text}"),
        Status::Mismatch(why) if why.starts_with("naked function: ") => format!("a naked function: {by_text}"),
        Status::Mismatch(_) => "the difference is the one the line above names: no path or counterexample was \
                                recorded with it"
            .to_string(),
        Status::CtViolation(_) => {
            "the violation is the one the line above names: no instruction or pair of runs was recorded with it"
                .to_string()
        }
        Status::Bounded(_) => {
            "no path to show: the verification stopped at the limit the line above names, with no difference found"
                .to_string()
        }
        Status::Unsupported(_) => "no path to show: the comparison stopped at what the line above says is not \
                                   supported, and no difference is claimed"
            .to_string(),
        _ => "no path to show: the line above says what is not settled, and no difference is claimed".to_string(),
    };
    let _ = writeln!(o, "  ({why})");
    o
}

/// `--dump`, `--explain` and the detailed part of `-v`.
fn print_details(r: &Report, image: &Image, prog: &cverif::c::ast::Program, a: &Args, style: cverif::explain::Style) {
    if a.opts.dump == 0 && a.explain.is_none() && !a.verbose {
        return;
    }
    let names = cverif::explain::Names::new(image, Some(prog));
    if a.opts.dump > 0 {
        for f in &r.funcs {
            let Some(d) = f.detail.as_ref().filter(|d| !d.paths.is_empty() || d.skipped_paths > 0) else {
                continue;
            };
            println!();
            println!("== {} at {:#x}: {} ==", f.name, f.addr, f.status.label());
            print!("{}", d.dump_text(&names, style));
        }
    }
    if let Some(only) = &a.explain {
        for f in &r.funcs {
            if f.status == Status::Proved || !(only.is_empty() || only.contains(&f.name)) {
                continue;
            }
            println!();
            println!("== {} {}: {} ==", f.status.label(), f.name, f.status.detail());
            match f.detail.as_ref().and_then(|d| d.explanation.as_ref()) {
                Some(e) => print!("{}", e.text(&names, style)),
                None => print!("{}", unexplained(f, &names)),
            }
        }
        for n in only {
            if !r.funcs.iter().any(|f| f.name == *n) {
                println!();
                println!("== {n}: not a verified function ==");
            }
        }
    }
    if !(a.verbose || a.explain.is_some()) {
        return;
    }
    // Source the proof does not reach, with its text.
    let mut texts: std::collections::HashMap<&str, Vec<String>> = std::collections::HashMap::new();
    for (f, l) in &r.uncovered_lines {
        let lines = texts.entry(f.as_str()).or_insert_with(|| {
            std::fs::read_to_string(f)
                .map(|t| t.lines().map(|l| l.to_string()).collect())
                .unwrap_or_default()
        });
        match lines.get((*l as usize).wrapping_sub(1)) {
            Some(t) => println!("  unproved source line: {f}:{l}: {}", t.trim()),
            None => println!("  unproved source line: {f}:{l}"),
        }
    }
    // Machine code the proof does not account for.
    let limit = if a.full { usize::MAX } else { 24 };
    let unproved: Vec<_> = r
        .bin_ranges
        .iter()
        .filter(|b| b.state == cverif::verify::ByteState::Unproved)
        .collect();
    for b in unproved.iter().take(limit) {
        let at = match names.locate(b.start) {
            Some(s) => format!(" <{s}>"),
            None => String::new(),
        };
        println!();
        println!(
            "  {} {:#x}-{:#x}{at} ({} bytes):",
            if image.segment_at(b.start).is_none_or(|s| s.exec) {
                "unproved machine code"
            } else {
                "unaccounted bytes (code or data, shown as code)"
            },
            b.start,
            b.end,
            b.end - b.start
        );
        let text = cverif::explain::binary::listing(image, &names, b.start, b.end);
        for l in text.lines() {
            println!("  {l}");
        }
        // A whole function nothing was proved about: what it computes on its own.
        if let Some(s) = image
            .func_at(b.start)
            .filter(|s| s.addr == b.start && s.addr + s.size <= b.end + 4)
        {
            let budget = {
                let mut built = cverif::explain::binary::Budget::default();
                built.max_paths = if a.full { 64 } else { 6 };
                built.work_limit = 50_000;
                built.time_limit = std::time::Duration::from_secs(5);
                built
            };
            let end = s.addr + s.size.max(2);
            let text = cverif::explain::binary::summary_text(image, &names, s.addr, end, style, &budget);
            for l in text.lines() {
                println!("  {l}");
            }
        }
    }
    if unproved.len() > limit {
        println!("  ... {} more unproved ranges (--full)", unproved.len() - limit);
    }
}

/// (So that a run out of memory gives a function up and goes on, or at least names the
/// functions it was verifying: see `cverif::mem`.)
#[global_allocator]
static ALLOCATOR: cverif::mem::Reserve = cverif::mem::Reserve;

/// Where the limit on the run's memory is from, if there is one.
static MEMORY_LIMIT_FROM: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Allow for growth when starting proofs, and by default watch the same
/// budget while they run. A large host limit is shared with other processes.
const MEMORY_BUDGET: usize = (8usize).saturating_mul(1 << 30);

fn run_memory_limit(requested: Option<usize>, system: Option<(usize, String)>) -> (usize, String) {
    match requested {
        Some(bytes) => (bytes, "--memory-limit".into()),
        None => system
            .filter(|&(bytes, _)| bytes <= MEMORY_BUDGET)
            .unwrap_or_else(|| (MEMORY_BUDGET, "default memory limit".into())),
    }
}

#[test]
fn run_memory_limit_respects_smaller_hosts_and_explicit_overrides() {
    let small = (512 << 20, "memory.high".to_string());
    let large = (usize::MAX, "memory.max".to_string());
    let default = run_memory_limit(None, None);
    assert_eq!(default.0 as u64, (8u64 << 30).min(usize::MAX as u64));
    assert_eq!(run_memory_limit(None, Some(large)), default);
    assert_eq!(run_memory_limit(None, Some(small.clone())), small);
    for bytes in [0, 128 << 20, usize::MAX] {
        assert_eq!(
            run_memory_limit(Some(bytes), Some(small.clone())),
            (bytes, "--memory-limit".into())
        );
    }
}

fn main() -> ExitCode {
    // (For the tests of what a failed allocation does.)
    if let Some(bytes) = std::env::var("CVERIF_TEST_ALLOC_FAIL")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        cverif::mem::fail_one_allocation_of(bytes);
    }
    // (For the tests of a run whose functions all run out of memory at once:
    // `term[,lost]`, from that term on, see `cverif::mem::starve_from_term`; with `lost`
    // not 0 the reserve is not set aside again after it, see `lose_the_reserve`.)
    if let Ok(v) = std::env::var("CVERIF_TEST_STARVE") {
        let mut fields = v.split(',').map(|f| f.parse::<usize>().ok());
        if let Some(Some(term)) = fields.next() {
            if fields.next().flatten().is_some_and(|lost| lost != 0) {
                cverif::mem::lose_the_reserve();
            }
            cverif::mem::starve_from_term(term);
        }
    }
    // (For the tests of what a function given up leaves behind: `term[,every[,turn[,ms]]]`;
    // `ms`: the turn in which a function is given up lasts that long first, see
    // `cverif::mem::give_up_after`.)
    if let Ok(v) = std::env::var("CVERIF_TEST_GIVE_UP") {
        let mut parts = v.split(',');
        let mut number = || parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        let (term, every) = (number(), number());
        cverif::mem::give_up_at_term(term, every, parts.next() == Some("turn"));
        cverif::mem::give_up_after(parts.next().and_then(|p| p.parse().ok()).unwrap_or(0));
    }
    // (`CVERIF_TEST_ADMIT_WAIT=name:ms`: the verification of that function waits before it
    // starts, as under a limit on memory, see `cverif::mem::hold_admission_of`; with
    // `CVERIF_TEST_ADMIT_WAITS=n`, only the first `n` times.)
    if let Ok(v) = std::env::var("CVERIF_TEST_ADMIT_WAIT")
        && let Some((name, ms)) = v.rsplit_once(':')
    {
        cverif::mem::hold_admission_of(name, ms.parse().unwrap_or(0));
        if let Some(n) = std::env::var("CVERIF_TEST_ADMIT_WAITS")
            .ok()
            .and_then(|v| v.parse().ok())
        {
            cverif::mem::hold_attempts(n);
        }
    }
    // (`CVERIF_TEST_PAUSE=name:ms`: the verification of that function goes on for `ms`
    // milliseconds without looking whether it is asked to give up, as one whose work builds
    // no term and makes no step for that long, see `cverif::mem::pause_function`; from the
    // first look at which it holds `CVERIF_TEST_PAUSE_HELD` bytes, and until
    // `CVERIF_TEST_PAUSE_UNTIL` more functions have been given up, if that is earlier.
    // With `CVERIF_TEST_PAUSE_SPARE`, only in a check of the function made ahead of its
    // round, see `cverif::mem::pause_spare_only`.)
    if let Ok(v) = std::env::var("CVERIF_TEST_PAUSE")
        && let Some((name, ms)) = v.rsplit_once(':')
    {
        let number = |key: &str| std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        cverif::mem::pause_spare_only(std::env::var_os("CVERIF_TEST_PAUSE_SPARE").is_some());
        cverif::mem::pause_function(
            name,
            ms.parse().unwrap_or(0),
            number("CVERIF_TEST_PAUSE_HELD"),
            number("CVERIF_TEST_PAUSE_UNTIL"),
        );
    }
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(Some(a)) => a,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cverif: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    // (For the tests of what is said where the memory mappings of the process ran out:
    // what is taken as the most it may have.)
    if let Some(most) = std::env::var("CVERIF_TEST_MAP_LIMIT").ok().and_then(|v| v.parse().ok()) {
        cverif::mem::pretend_mapping_limit(most);
    }

    let system = args.memory_limit.is_none().then(cverif::mem::system_limit).flatten();
    let (bytes, from) = run_memory_limit(args.memory_limit, system);
    if bytes != 0 {
        cverif::mem::set_limit(bytes);
        let _ = MEMORY_LIMIT_FROM.set(from);
        cverif::mem::set_parallel_budget(MEMORY_BUDGET);
    }
    // (For the tests of a run that cannot start its threads: `0` refuses this one, as the
    // system does; a number from 1 the workers from that one on, see `verify.rs`.)
    let refused = std::env::var("CVERIF_TEST_SPAWN_FAIL").is_ok_and(|v| v == "0");
    let started = match refused {
        true => Err(std::io::Error::from(std::io::ErrorKind::WouldBlock)),
        false => cverif::verify::main_thread().spawn(move || run(args)),
    };
    let worker = match started {
        Ok(worker) => worker,
        // (Its stack has no address space under the limit the process runs with: that is
        // no defect of the verifier.)
        Err(e) => {
            eprintln!(
                "cverif: the thread of the run could not be started ({e}): it needs 64 MiB of address space for \
                 its stack (or RUST_MIN_STACK, if that is more), and the limits of this process, such as ulimit \
                 -v or those of a control group, do not leave them"
            );
            return ExitCode::from(2);
        }
    };
    match worker.join() {
        Ok(Ok(code)) => code,
        Ok(Err(e)) => {
            eprintln!("cverif: {e}");
            ExitCode::from(2)
        }
        // (A run that could start no thread to verify with has said so.)
        Err(e) if e.is::<cverif::verify::NoWorkers>() => ExitCode::from(2),
        Err(_) => {
            eprintln!("cverif: internal error");
            ExitCode::from(2)
        }
    }
}
