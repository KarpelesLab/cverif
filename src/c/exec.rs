//! Symbolic executor for the typed C program: evaluates one path of a function
//! into terms over the shared symbolic inputs, recording external calls, world
//! memory writes, coverage and the conditions under which behaviour is defined.

use super::ast::*;
use crate::image::{Image, SymKind};
use crate::sym::{Ctx, Escaped, Event, Mem, Open, R, Stop, UNINIT_EPOCH};
use crate::term::{T, mask};
use std::collections::{HashMap, HashSet};

mod alloc;
pub mod asm;
mod rust_slice;

/// The functions of `CEnv::library` that a reading of the program compares as functions of
/// the program's own (`CEnv::plain_own`), and whether anything was read by them: where
/// nothing was, the reading is the one without them, and what it found is what the other
/// finds.
#[derive(Clone, Default)]
pub(crate) struct PlainOwn {
    funcs: Vec<bool>,
    /// (Shared by the copies of the environment made while a function is verified.)
    read: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl PlainOwn {
    pub(crate) fn of(funcs: Vec<bool>) -> Self {
        PlainOwn {
            funcs,
            read: Default::default(),
        }
    }

    /// Is `f` one of them?  Asked by whatever reads a call of `f` one way or the other, so
    /// that an answer of yes is a place where the two readings part.
    pub(crate) fn has(&self, f: usize) -> bool {
        let has = self.funcs.get(f).copied().unwrap_or(false);
        if has {
            self.read.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        has
    }

    pub(crate) fn any(&self) -> bool {
        self.funcs.contains(&true)
    }

    /// Did the two readings part anywhere (`has`)?
    pub(crate) fn was_read(&self) -> bool {
        self.read.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// (For a program with functions added: see `verify::grow_env`.)
    pub(crate) fn grow(&mut self, old: usize, new: usize) {
        if self.funcs.len() == old {
            self.funcs.resize(new, false);
        }
    }
}

/// Placement of the program's objects in the binary's address space.
#[derive(Clone)]
pub struct CEnv<'a> {
    pub prog: &'a Program,
    pub global_addr: Vec<Option<u32>>,
    /// The ABI guard when the image identifies a standalone word object.
    /// Its implicit use has the same storage extent as a named global (#110).
    guard_word: Option<u32>,
    /// Structures the compiler broke up into one object per member (LLVM's `name.0`,
    /// `name.1`, ...): (offset in the structure, size, address) of each part.  Such a structure
    /// has no address; only its members do.
    pub split: HashMap<u32, Vec<(u32, u32, u32)>>,
    /// The structures of `split` whose parts are placed by a choice the image's bytes do
    /// not confirm (several parts alike, see `split_globals`): sound for a proof, but a
    /// difference found by a function that uses one is not reported as a difference.
    pub(crate) split_unsure: Vec<u32>,
    pub func_addr: Vec<Option<u32>>,
    pub str_addr: Vec<Option<u32>>,
    /// The address ranges of the image whose bytes no object of the program can be
    /// (`Image::foreign_ranges`): no copy of a string literal is taken there, on either side.
    pub(crate) foreign: Vec<(u32, u32)>,
    /// Read-only data as the *source* defines it: (address, bytes).
    pub rom: Vec<(u32, Vec<u8>)>,
    /// The address ranges `rom` covers, merged: [start, end).
    pub rom_ranges: Vec<(u32, u32)>,
    /// The bytes `rom` covers exactly (no gap closed), as sorted disjoint ranges [start, end):
    /// what `rom_span` looks up, instead of walking every entry of `rom`.
    rom_cover: Vec<(u64, u64)>,
    /// Where a store through a pointer cannot land: the read-only segments of the image
    /// that hold constants (no object of the program that may be modified lives in one),
    /// and the constants elsewhere.
    pub no_store: Vec<(u32, u32)>,
    /// The read-only segments of the image: [start, end).
    ro_segments: Vec<(u32, u32)>,
    /// The writable segments of the image: [start, end).
    rw_segments: Vec<(u32, u32)>,
    pub addr_to_func: HashMap<u32, u32>,
    /// Functions without a body, by the (odd) address the binary uses for them.
    pub ext_funcs: HashMap<u32, u32>,
    /// Functions defined in the source and present in the binary, by address: the possible
    /// targets of a call through a pointer that is not pinned to one value.
    pub targets: Vec<(u32, u32)>,
    /// Source functions that several symbols of the image could be: (function, candidate addresses).
    pub ambiguous: Vec<(u32, Vec<u32>)>,
    /// Addresses still possible for a function when at least one also fits
    /// another definition. A pairing of bodies does not identify a callback.
    pub(crate) shared_callbacks: std::collections::BTreeMap<u32, Vec<u32>>,
    /// Further addresses at which the image has the code of a source function under the
    /// function's own name, beyond `func_addr` (filled in by the verifier, see
    /// `verify::resolve_ambiguous`): address -> function.  Each is verified against the
    /// source on its own, and a call the binary makes to any of them is the call the source
    /// makes to the function.
    pub copies: HashMap<u32, u32>,
    /// Names without a definition in the source that the symbol table gives to several
    /// addresses whose code is not the same instructions: (name -> number of addresses).
    /// A call compared under such a name assumes that they are one function.
    pub one_name: HashMap<String, u32>,
    /// Every address of a name without a definition in the source that the symbol table
    /// gives to several addresses: (address, name).
    pub several: Vec<(u32, String)>,
    /// Initialised pointers to string literals that do not point to the literal's bytes.
    pub data_notes: Vec<String>,
    /// Object owning each diagnostic, to compare readings across units.
    pub(crate) data_note_objects: Vec<usize>,
    /// Objects with internal linkage that the program never writes and whose address it never
    /// takes: (address, initial bytes).  Nothing can change them, so both sides may rely on
    /// their initial contents although they are not `const`.
    pub frozen: Vec<(u32, Vec<u8>)>,
    /// The binary's immutable segments and frozen objects, shared once
    /// the verification driver has applied all placement overrides.
    pub(crate) proof_rom: Option<std::sync::Arc<crate::bv::SharedRom>>,
    /// Functions whose calls may be compared as events (filled in by the verifier; empty
    /// means none).
    pub callable: Vec<bool>,
    /// Those of the program's functions that stand for C library functions (see
    /// `is_library`) and can be compared as calls, whether or not `callable` is in use.
    pub library: Vec<bool>,
    /// Per function and parameter, the values its callers pass when the function can only
    /// be entered from them (see `c::callers`; filled in by the verifier).
    pub callers: crate::c::callers::Callers,
    /// Functions the binary only has as a clone GCC specialised for its callers
    /// (`f.isra.0`, `f.constprop.0`): the clone's symbol (filled in by the verifier, which
    /// says how such code is compared).
    pub clones: HashMap<u32, String>,
    /// A function the source only declares whose symbol is at the address of a function the
    /// source defines (`__attribute__((alias))`, a linker-script alias): another name of
    /// that definition, and a call to it is a call to the definition.
    pub alias_of: Vec<Option<u32>>,
    /// For a function symbol that shares its address with others: the one name by which
    /// calls to that code are compared (the first in the symbol table, which is the name
    /// the binary's side of a call gets).
    pub canon: HashMap<String, String>,
    /// For each function and parameter: a pointer the function only borrows (see
    /// `borrow::borrowed_params`; filled in by the verifier, empty means none).
    pub borrowed: Vec<Vec<bool>>,
    /// For each function: `borrowed` is not what it would be were the program read as a
    /// freestanding one, where nothing says which it is (`hosted_known`): a call that takes
    /// what `borrowed` says of the function is read by the hosted reading
    /// (`Ctx::hosted_guessed`).  Empty where the program is known to be one or the other.
    pub(crate) borrowed_guessed: Vec<bool>,
    /// For each function of which `borrowed` says less than the bodies alone do: the
    /// program's functions it was read through whose calls a hosted compiler may take for
    /// those of the C library's function of their name, which returns a pointer it is given
    /// where the body does not (see `verify::borrowed_facts`; empty means none).
    pub(crate) borrowed_through: Vec<Vec<u32>>,
    /// What `borrowed` is by the bodies alone, where `borrowed_through` names a function
    /// (empty: the same): the second of the two ways a function is then verified
    /// (`verify::verify_calls`).
    pub(crate) borrowed_bodies: Vec<Vec<bool>>,
    /// The functions of `borrowed_through` for the callees whose `borrowed` a call took: the
    /// answer was one of this reading of the program's calls.  (Shared like
    /// `writes_by_reading`.)
    pub(crate) borrowed_by_reading: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<u32>>>,
    /// For each function: it never returns zero (see `results::nonzero_results`; filled in
    /// by the verifier, empty means none).
    pub nonzero_result: Vec<bool>,
    /// For each function: the values it may return (see `results::result_ranges`; filled in
    /// by the verifier, empty means none known).
    pub result_range: Vec<crate::c::results::ValueSet>,
    /// For each function: its source writes no memory (see `results::writes_nothing`; filled
    /// in by the verifier, empty means none).
    pub writes_nothing: Vec<bool>,
    /// For each function `writes_nothing` says yes of: the program's functions that answer
    /// was read through whose calls a hosted compiler may take for those of the C library's
    /// function of their name, which stores (see `results::writes_nothing_through` and
    /// `writes_no_memory`; filled in by the verifier, empty means none).
    pub(crate) writes_through: Vec<Vec<u32>>,
    /// The functions of `writes_through` for which an answer of `writes_no_memory` was no
    /// where the bodies alone say yes: it was one of this reading of the program's calls.
    /// (Shared by the copies of the environment made while a function is verified: see
    /// `verify::verify_calls`.)
    pub(crate) writes_by_reading: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<u32>>>,
    /// For each function: the pointer parameters its source may store through, bit `i` for
    /// parameter `i`, where it stores nowhere else but in its own objects; `None` for one
    /// that may write anything (see `writes::written_params`; filled in by the verifier,
    /// empty means nothing is known of any).
    pub(crate) written_params: Vec<Option<u32>>,
    /// Functions whose code in this binary callers may not rely on: an object file defines
    /// them weakly, and the linker may put another definition in their place.  A call to one
    /// is always compared as a call.
    pub replaceable: Vec<bool>,
    /// For each function: what its source says of the program's GNU file-scope register
    /// variables (see `results::register_use`; filled in by the verifier, empty where no
    /// function reads one).
    pub(crate) register_use: Vec<crate::c::results::RegUse>,
    /// For each function, the first function of the program whose definition is the same
    /// as its own (see `verify::same_definitions`): itself if no earlier one is.  Empty: none
    /// computed.
    pub(crate) same_code: Vec<u32>,
    /// For each function of `library`: whether the program's definition was proved to do
    /// what the library function of that name does (filled in by the verifier), and if it
    /// was found not to, how it differs.
    /// Every call the binary makes into code of the image is followed, whatever its name
    /// (set while a library routine is verified against its contract: what such a routine
    /// expects of the routines it calls may be more than their contracts say).
    pub follow_code: bool,
    /// Linker stubs (see `verify::veneers`): the address of each and where it jumps.
    pub veneers: HashMap<u32, u32>,
    pub library_proved: Vec<bool>,
    pub library_differs: Vec<(u32, String)>,
    /// Those of `library` that this reading of the program compares as functions of the
    /// program's own all the same (see `verify::as_the_programs_own`): a call of one is a
    /// call of that function, with the same arguments, or is followed into its body, and
    /// nothing is taken of what the library's function of the name does.  None, but in
    /// that reading.
    pub(crate) plain_own: PlainOwn,
    /// A hosted program: the compiler may rely on what the C library promises.
    pub hosted: bool,
    /// Whether the program is hosted is known: the image records the options of its units,
    /// or cverif was told (`-fhosted`, `-ffreestanding`, `--options`).  Where it is not,
    /// `hosted` is how the program is read, which nothing says of its build.
    pub(crate) hosted_known: bool,
    /// Where it is not known: the functions whose source names a static of which more is
    /// taken in a hosted program than in a freestanding one (`escapes`: its address given
    /// to the library's `memset` goes nowhere, given to a function that only has that name
    /// it may be kept).  What is known of such a static (that no pointer reaches it, the
    /// values it holds) is known of the reading taken only, so a result that ran one of
    /// these functions is verified under the other reading too (`Ctx::hosted_guessed`).
    pub(crate) hosted_funcs: Vec<bool>,
    /// Retry a difference under C11 allocation contracts. No proof may
    /// rely on this trial (see verify_attempt).
    pub(crate) trial_allocations: bool,
    /// Event at which the binary called calloc instead of malloc (#218).
    pub(crate) trial_calloc: Option<usize>,
    /// What the allocation functions of the C library return is aligned as the library
    /// promises, where their calls are the compiler's built-ins (see
    /// `CExec::allocation_alignment`, #261): the reading a difference is verified again
    /// under, which proves nothing of the function (`verify::verify_attempt`).
    pub(crate) allocation_alignment: bool,
    /// Functions the image has code for and the program no definition of: the C library's
    /// routines, when they are, whose code a call of one of them reaches (see
    /// `library_here`).
    pub lib_code: std::collections::BTreeSet<String>,
    /// Functions the image calls without having their code (undefined symbols of an object
    /// file not linked with them): a call of one of them is a call of an external function
    /// (see `library_here`).
    pub(crate) lib_unresolved: std::collections::BTreeSet<String>,
    /// Try a disjoint block copy for eligible Rust zip loops in this
    /// attempt. The ordinary loop is always available for a retry.
    pub(crate) rust_zip_copies: bool,
    /// The calls of `lib_unresolved` are read as the library's functions on both sides, as
    /// if their code were here and verified: only to tell whether a difference found where
    /// they are read as calls stands with what the library promises (see
    /// `verify::verify_attempt`), never for a proof.
    pub(crate) unlinked_as_library: bool,
    /// The calls of the compiler's built-ins (`Func::builtin`) of `lib_unresolved` routines
    /// are read as the library's functions, which is what a built-in is in any program
    /// (`CExec::library_call`), where the first reading took them for calls because the
    /// input refers to the routine without having its code (`library_here`).  A result
    /// read so stands if no call the binary makes was given a meaning by it (see
    /// `verify::verify_attempt`): the compiler computed the built-in in this function and
    /// left it to the routine in another.  Ordinary calls stay what they are.
    pub(crate) unlinked_builtins: bool,
    /// The function is being compared with the C library's function of a name
    /// (`verify::library_contract_as`) for the arguments the library's function is defined
    /// for alone: none of its pointers is null (see `CExec::library_arguments`).
    pub(crate) library_inputs: bool,
    /// How the source's calls of `fabs`, `fmax` and `fmin` are read (see [`C11`]).
    pub(crate) c11: C11,
    /// How the compiler had the text of `asm` statements assembled.
    pub asm_target: crate::thumb::assembler::Target,
    /// The core the binary runs on (the text of `asm` statements runs on it too).
    pub profile: crate::thumb::arch::Profile,
    /// Modifiable objects with internal linkage that a relocatable object does not contain at
    /// all: the compiler removed every access (a static only ever written, or one whose value it
    /// worked out).  The binary cannot reach them, so the source keeps them in private memory
    /// with arbitrary contents at entry, and its stores to them are not compared.  Should the
    /// source's results depend on those contents, the difference is reported as unsupported
    /// (the object could not be located), never as a mismatch.
    pub ghosts: HashSet<u32>,
    /// The ghosts nothing can observe (see `write_only_statics`): the program only stores to
    /// them.  A difference found while the source stored to one is a difference all the same
    /// (no value compared can depend on the object), so their private places are named
    /// apart from the objects that could not be located (`&name#u<id>`, not `#g`).
    pub(crate) unobservable: HashSet<u32>,
    /// Objects with internal linkage whose address the program never takes, by global id:
    /// (address, size).  No valid pointer to them can exist, so an access through a pointer of
    /// unknown origin does not touch them (compilers rely on it).
    pub sealed: HashMap<u32, (u32, u32)>,
    /// Statics whose addresses are only borrowed, e.g. by a hosted memcpy.
    /// Unknown pointers cannot reach them, but the call itself can write them.
    pub(crate) borrowed_statics: std::collections::BTreeSet<u32>,
    /// Local pointers that hold addresses of sealed objects, by (function, local): an access
    /// through one of them may reach those objects (see `escapes`).
    pub holders: HashMap<(u32, u32), Vec<u32>>,
    /// Invariants of statics written by name only (see `static_ranges`): (address, size,
    /// signed, least value, greatest value).  They hold at the entry of every function.
    pub ranges: Vec<(u32, u8, bool, i128, i128)>,
    /// Source functions that a relocatable object does not contain at all (inlined everywhere
    /// and removed), by id: an address of their own in `GHOST_FUNCS`, so that a constant table
    /// pointing to them has contents and a call through it runs their source.
    pub ghost_funcs: HashMap<u32, u32>,
    /// The functions and objects with external linkage that are undefined weak symbols of
    /// a relocatable object which this image has as a link that defines none of them leaves
    /// them (`Image::weak_null`, see `Image::weak_cases`), by id: their address is zero, a
    /// null pointer, in the source as in the machine code's relocations.  Calling such a
    /// function is undefined (`CExec::call_inner`); an access to such an object, which is
    /// undefined too, is run as an access at that address, as the machine code makes it.
    pub(crate) null_funcs: std::collections::BTreeSet<u32>,
    pub(crate) null_globals: std::collections::BTreeSet<u32>,
    /// Of a relocatable object: what the link places on its own (`Image::link_pieces`),
    /// which says of two addresses of the object whether the link may make them one
    /// (`CExec::by_layout`).
    pub(crate) link: Option<crate::image::LinkPieces>,
    /// Which type-based aliasing rules the source is held to.
    pub aliasing: Aliasing,
    /// What `verify::code_keeps` found for the routines of the image, by (address, level of
    /// calls, certified): shared by every function verified with this placement (and its
    /// copies), which all run against the one image it was made for.
    pub(crate) keeps: KeepsMemo,
    /// Whether the routine at an address of the image is proved to meet a division
    /// contract (see `verify::division_call`), by (address, contract): shared like `keeps`.
    pub(crate) dividers: DividersMemo,
    /// What `qualify::refuted_division` found of the routine at an address, by (address,
    /// signed): shared like `keeps`.
    pub(crate) refutes: RefutesMemo,
}

/// The results of `verify::code_keeps` for one image (see `CEnv::keeps`).
pub(crate) type KeepsMemo = std::sync::Arc<std::sync::Mutex<HashMap<(u32, u32, bool), crate::verify::Kept>>>;

/// The outcomes of proving routines of one image against division contracts (see
/// `CEnv::dividers`).
/// A caller can wait for a proof up to its own deadline. Only completed outcomes are kept.
pub(crate) type DividersMemo = std::sync::Arc<
    std::sync::Mutex<
        HashMap<(u32, crate::verify::qualify::Contract), std::sync::Arc<crate::verify::qualify::DividerProof>>,
    >,
>;

/// The outcomes of `qualify::refuted_division` for one image (see `CEnv::refutes`).
pub(crate) type RefutesMemo =
    std::sync::Arc<std::sync::Mutex<HashMap<(u32, bool), std::sync::Arc<std::sync::OnceLock<Option<String>>>>>>;

/// What says whether the program is hosted, if anything does: cverif's command line
/// (`-fhosted`, `-ffreestanding`), else the image's records, else the build's own command
/// line given with `--options`.
/// How a call of `fabs`, `fmax` or `fmin` in the source (the `f`, `l` and `__builtin_` forms
/// too) is read.
///
/// C11 fixes less of these functions than IEEE 754-2008 does of `abs`, `maxNum` and
/// `minNum` (see `fp::c11_fabs`, `fp::c11_max_min`): the sign of the zero `fmax(+0, -0)`
/// returns, which NaN two NaNs or `fabs` of a NaN give, anything about a signalling NaN.
/// A compiler may compute the call itself, with the instruction of the unit or with bit
/// operations, which do what IEEE 754-2008 says, or leave it to the library's routine, which
/// does what it does.  Each is the source's meaning, an implementation's choice of what the
/// standard leaves open; a function is the source's where it is under one of them.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum C11 {
    /// The IEEE 754-2008 operation (`fp::fabs`, `fp::max_min`): what the compiler's own
    /// code for the call computes.
    #[default]
    Exact,
    /// Of a function whose routine the image has code for (`CEnv::lib_code`): what C11
    /// fixes, and an unknown for what it leaves open, the one a call of that routine with
    /// the same arguments is given in the binary (`verify::model_c11_call`).  The choice
    /// the image's library makes is the source's.
    Library,
    /// What C11 fixes, with every call (the source's, and the binary's of a routine) taken
    /// not to be one whose result the standard leaves open.  Never for a proof: a
    /// difference found so is one whatever is chosen where the standard chooses nothing
    /// (`verify::verify_attempt`).
    Strict,
    /// The text of a routine's contract (`library::SPECS`): what C11 fixes, the value the
    /// routine's code returns deciding what it leaves open (`verify::c11_result`).
    Contract,
}

pub(crate) fn hosted_said(prog: &Program, image: &Image) -> Option<bool> {
    prog.hosted
        .or(crate::c::target::Target::for_image(image).hosted)
        .or(prog.fallback_hosted)
}

impl CEnv<'_> {
    /// A function of the program that its callers were compiled to treat as the C library
    /// function of that name.
    ///
    /// In a hosted program `memcpy`, `memmove` and `memset` are reserved names: the compiler
    /// gives a call to one of them the library's meaning whether or not the program defines
    /// the function (clang turns a call to the program's `memcpy` into `__aeabi_memcpy`, or
    /// into loads and stores).  Such a call is therefore the library call on the source side
    /// as well; the definition is verified against its own code like any function.
    ///
    /// `strlen` likewise: C11 7.1.3 reserves the name, and a hosted compiler gives the
    /// program's `strlen` the library's meaning (GCC keeps a value loaded before the call in a
    /// register across it, the call being `pure`: MicroPython's `decompress_error_text_maybe`
    /// passes the pointer it stored before `strlen` where the source reads it back).  Such a
    /// call is then a call of the pure library function (`PURE_LIBRARY`), with all that says.
    /// What that assumes of the definition is what the result names, unless the definition is
    /// proved to be the library's (`verify::library_contract`).
    /// Is a call of `f` in the source read as the C library's function of that name (its
    /// effects on memory, its value), rather than as a call of an unknown function?
    ///
    /// The source's call means what the C standard says a hosted program's call of the
    /// library function means; what is at stake is only how the binary is held to it.  Read
    /// as the library's function, the binary must do what the function does: in its own
    /// instructions, or by a call that reaches code verified against that meaning (the
    /// program's own definition its callers take for the library's, `library`, see
    /// `is_library`, checked by `verify::library_contracts`; a routine of the image the
    /// program does not define, `lib_code`, checked by `verify::library_routines`, which every
    /// result whose binary calls it rests on).  A binary call that reaches no such code is
    /// given no meaning (`verify::library_meaning`), so a binary that leaves the work to it is
    /// not verified.  Read as a call, the binary must make the same call, with the same
    /// arguments, and nothing is taken of what it does.
    ///
    /// Both readings are sound; the one taken is the one the binary can meet: a call of a
    /// function whose code the input lacks but refers to (an undefined symbol of an object
    /// file not linked with the library, `lib_unresolved`) is read as a call, which is all an
    /// object file says; any other, as the library's function.
    pub fn library_here(&self, f: &crate::c::ast::Func, library: bool) -> bool {
        // (The program's own definition too, where it is under a weak symbol of an object
        // file: the link may put other code there, and `lib_unresolved` has its name.)
        (library || f.body.is_none())
            && (self.lib_code.contains(&*f.name)
                || self.unlinked_as_library
                || (self.unlinked_builtins && f.builtin)
                || !self.lib_unresolved.contains(&*f.name))
    }

    /// Is a call of `f` one that does not return by the name of `f` alone: one of the C
    /// library's `abort`, `exit` and the like (`NORETURN`), which the source need not
    /// declare `noreturn`?
    ///
    /// Only where the call is read as one of the library's function (`library_here`): of a
    /// function the program does not define, whose code is here or is not asked of the
    /// input.  A function the program defines under such a name is that function, which
    /// returns where its body does; and the call of one an object file leaves to the link
    /// is a call of a function of which nothing is known.  What the source's call does
    /// after such a call is then part of the function, here and in every fact that is
    /// read from the paths of a body (`noreturn_calls`).
    pub(crate) fn noreturn_by_name(&self, f: &crate::c::ast::Func) -> bool {
        NORETURN.contains(&&*f.name) && self.library_here(f, false)
    }

    /// For every function of the program: does a call of it not return, as the call is
    /// read where the function that makes it is verified (`CExec::call_inner`)?  One the
    /// source declares `noreturn` (C11 6.7.4p8: its returning is undefined; of the function
    /// itself, `Program::is_noreturn`, whatever another function of its name is declared),
    /// or the library's by its name (`noreturn_by_name`); a name that is another name of
    /// one of the program's definitions (`alias_of`) is that definition.
    ///
    /// The facts read from the paths of a function's body end a path at such a call
    /// (`results::nonzero_results_of`, `results::result_ranges_of`, `callers::callers_read`):
    /// they are facts about the function as it is verified only if they end it where this
    /// does, so they are given this list and no list of names.  (Asked of the environment
    /// the functions are first verified with: the readings that take more calls for the
    /// library's, `unlinked_as_library` and `unlinked_builtins`, end more paths, and a fact
    /// that holds on every path of the first holds on those that are left.)
    pub(crate) fn noreturn_calls(&self) -> Vec<bool> {
        let p = self.prog;
        (0..p.funcs.len())
            .map(|i| {
                let i = self.alias_of.get(i).copied().flatten().map_or(i, |a| a as usize);
                p.is_noreturn(i as u32) || self.noreturn_by_name(&p.funcs[i])
            })
            .collect()
    }

    /// One of the program's own functions that a hosted compiler takes for the C library's
    /// function of its name: `memcpy`, `memmove`, `memset` and `strlen` (see above).
    ///
    /// `memcmp`, `strcmp`, `strcpy` and `strchr` likewise (#242): GCC and clang compute
    /// `strcmp("a", "c")` themselves (-1, whatever the program's `strcmp` returns for it),
    /// make `memcmp(a, b, 1)` the difference of the two bytes and `strcpy(d, "text")`
    /// stores, as of their built-ins.  A call of one of these four is read so only in code
    /// whose own options leave the built-in on (`CExec::string_builtin_on`): in a unit
    /// built `-ffreestanding` or `-fno-builtin` it stays a call of the program's function,
    /// which it is in a freestanding program.  (The value of the library's `strcmp` is any
    /// of the right sign, the program's function returns one of them: unlike the three
    /// above, the two readings differ even where the definition is the library's function.)
    ///
    /// Where nothing says whether the program is hosted (`hosted_known`), this is the
    /// hosted reading of it, and whoever reads a call by it says so (`Ctx::hosted_guessed`):
    /// the result is one of that reading, and the function is verified under the other
    /// too (`verify::hosted_reading`).
    pub fn is_library(&self, f: &crate::c::ast::Func) -> bool {
        self.hosted
            && f.body.is_some()
            && !f.is_static
            && match f.ty.params.len() {
                3 => matches!(&*f.name, "memcpy" | "memmove" | "memset" | "memcmp"),
                2 => matches!(&*f.name, "strcmp" | "strcpy" | "strchr"),
                1 => &*f.name == "strlen",
                _ => false,
            }
    }

    /// Is the program's function `f` compared as the library's function of its name
    /// (`library`) in this reading of the program (`plain_own`)?
    pub(crate) fn as_library(&self, f: usize) -> bool {
        self.library.get(f).copied().unwrap_or(false) && !self.plain_own.has(f)
    }

    /// Does the source of the program's function `f` write no memory, in this reading of
    /// the program?
    ///
    /// `writes_nothing` is read from the bodies: a call of the program's own `memset` in
    /// `f`, or in a function `f` calls, counts as what that `memset`'s body does.  That is
    /// what the call is where the program's function is what it calls.  In a hosted
    /// program the call may as well be one of the C library's function of the name
    /// (`is_library`): `f` is then verified as a function that stores what that function
    /// stores, and its binary may store it (a compiler that takes the call for its
    /// built-in expands it).  The bodies say nothing of what such a call of `f` leaves as
    /// it was, and a caller that kept a value across it by them would be proved beside a
    /// callee that is verified to change it.  Which of the two a call was compiled as is
    /// not known here (it is another function's code, verified on its own, under either
    /// reading: `verify::verify_named`), so the answer is yes only where it was read
    /// through no such function (`writes_through`: the program's `memcpy`, `memmove`,
    /// `memset` and `strcpy`, whose library functions store; none in a freestanding
    /// program, whose calls are the program's functions).  An answer of no that the bodies
    /// alone do not give is noted (`writes_by_reading`): a difference found with it is one
    /// of that way of taking the call, see `verify::verify_calls`.  (A direct call of such
    /// a function is not asked about here: it is given what the body says only where it is
    /// read as the program's function, see `CExec::call`.)
    pub(crate) fn writes_no_memory(&self, f: usize) -> bool {
        if !self.writes_nothing.get(f).copied().unwrap_or(false) {
            return false;
        }
        match self.writes_through.get(f) {
            Some(through) if !through.is_empty() => {
                let mut noted = self.writes_by_reading.lock().unwrap_or_else(|e| e.into_inner());
                noted.extend(through);
                false
            }
            _ => true,
        }
    }

    /// Everything the environment holds besides the program, written to `out` in an order
    /// that does not depend on how its hash maps lay out their entries: two environments over
    /// the same program that write the same text place everything alike (discovery keys the
    /// results of its trials by it).  Every field is named here, so that a field added to
    /// the environment cannot be left out without the compiler saying so.
    pub(crate) fn fingerprint(&self, out: &mut dyn std::fmt::Write) -> std::fmt::Result {
        fn sorted<K: Ord, V>(m: impl IntoIterator<Item = (K, V)>) -> Vec<(K, V)> {
            let mut v: Vec<(K, V)> = m.into_iter().collect();
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        }
        let CEnv {
            prog: _,
            global_addr,
            guard_word,
            split,
            split_unsure,
            func_addr,
            str_addr,
            foreign,
            rom,
            rom_ranges,
            rom_cover: _,
            no_store,
            ro_segments,
            rw_segments,
            addr_to_func,
            ext_funcs,
            targets,
            ambiguous,
            shared_callbacks,
            copies,
            one_name,
            several,
            data_notes,
            data_note_objects: _,
            frozen,
            proof_rom: _,
            callable,
            library,
            callers,
            clones,
            alias_of,
            canon,
            borrowed,
            borrowed_guessed,
            borrowed_through,
            borrowed_bodies,
            borrowed_by_reading: _,
            nonzero_result,
            result_range,
            writes_nothing,
            writes_through,
            writes_by_reading: _,
            written_params,
            replaceable,
            register_use,
            same_code,
            follow_code,
            veneers,
            library_proved,
            library_differs,
            plain_own,
            hosted,
            hosted_known,
            hosted_funcs,
            trial_allocations,
            trial_calloc,
            allocation_alignment,
            lib_code,
            lib_unresolved,
            rust_zip_copies,
            unlinked_as_library,
            unlinked_builtins,
            library_inputs,
            c11,
            asm_target,
            profile,
            ghosts,
            unobservable,
            sealed,
            borrowed_statics,
            holders,
            ranges,
            ghost_funcs,
            null_funcs,
            null_globals,
            link,
            aliasing,
            keeps: _,
            dividers: _,
            refutes: _,
        } = self;
        let mut ghosts: Vec<&u32> = ghosts.iter().collect();
        ghosts.sort();
        let mut unobservable: Vec<&u32> = unobservable.iter().collect();
        unobservable.sort();
        write!(
            out,
            "{global_addr:?};{guard_word:?};{:?};{split_unsure:?};{func_addr:?};{str_addr:?};{foreign:?};",
            sorted(split)
        )?;
        write!(
            out,
            "{rom:?};{rom_ranges:?};{no_store:?};{ro_segments:?};{rw_segments:?};"
        )?;
        write!(out, "{:?};{:?};", sorted(addr_to_func), sorted(ext_funcs))?;
        write!(
            out,
            "{targets:?};{ambiguous:?};{shared_callbacks:?};{:?};{:?};",
            sorted(copies),
            sorted(one_name)
        )?;
        write!(out, "{several:?};{data_notes:?};{frozen:?};{callable:?};{library:?};")?;
        write!(
            out,
            "{callers:?};{:?};{alias_of:?};{:?};",
            sorted(clones),
            sorted(canon)
        )?;
        write!(
            out,
            "{borrowed:?};{nonzero_result:?};{result_range:?};{writes_nothing:?};{replaceable:?};{same_code:?};{follow_code:?};"
        )?;
        write!(
            out,
            "{:?};{library_proved:?};{library_differs:?};{hosted:?};{hosted_known:?};{hosted_funcs:?};{trial_allocations:?};{trial_calloc:?};{allocation_alignment:?};{lib_code:?};{lib_unresolved:?};{rust_zip_copies:?};{unlinked_as_library:?};{unlinked_builtins:?};{library_inputs:?};{c11:?};",
            sorted(veneers)
        )?;
        write!(
            out,
            "{asm_target:?};{profile:?};{ghosts:?};{unobservable:?};{borrowed_statics:?};{:?};",
            sorted(sealed)
        )?;
        write!(
            out,
            "{:?};{ranges:?};{:?};{aliasing:?};{null_funcs:?};{null_globals:?};{link:?}",
            sorted(holders),
            sorted(ghost_funcs)
        )?;
        // (Written only where the reading has some, so that the text of every other
        // environment is what it was.)
        if plain_own.any() {
            write!(out, ";{:?}", plain_own.funcs)?;
        }
        if !register_use.is_empty() {
            write!(out, ";{register_use:?}")?;
        }
        if written_params.iter().any(|w| w.is_some()) {
            write!(out, ";{written_params:?}")?;
        }
        if writes_through.iter().any(|t| !t.is_empty()) {
            write!(out, ";{writes_through:?}")?;
        }
        // (Each under its name: the text of one is the text another could have.)
        if borrowed_guessed.contains(&true) {
            write!(out, ";guessed{borrowed_guessed:?}")?;
        }
        if borrowed_through.iter().any(|t| !t.is_empty()) {
            write!(out, ";through{borrowed_through:?}{borrowed_bodies:?}")?;
        }
        Ok(())
    }
}

/// How much of "an object is only accessed with its own type" the source is held to.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[non_exhaustive]
pub enum Aliasing {
    /// Nothing: the code was compiled with `-fno-strict-aliasing`.
    Off,
    /// What C11 6.5p6-7 says: a declared object has its declared type, and memory is not read
    /// with a type incompatible with the one it was last stored with.  Allocated storage may
    /// be given a new type by storing to it.
    Standard,
    /// What GCC and clang implement under `-fstrict-aliasing`: in addition, two accesses
    /// through incompatible types, one of them a store, do not touch the same memory in
    /// whatever order they come.  This is how the compilers justify moving a store across a
    /// load or another store, and it is all they know: they do not track which stores give
    /// allocated storage a new type.
    #[default]
    Compiler,
}

/// The aliasing rules a program is held to as a whole when cverif is told `given`: none
/// where the code of every one of its units is held to none (each was built with
/// `-fno-strict-aliasing`, as its recorded or given options say, or is Rust code that
/// accesses memory with no type of its own: `Program::unit_untyped`).  Where only some
/// are, the program keeps `given`, and what holds of an access is decided where it is made
/// (`CExec::aliasing`): such a unit's code may rely on accesses through incompatible types
/// meeting, and so may the code of another unit it was inlined into, but the compiler of a
/// unit built with the rule relied on it between that unit's own accesses whatever the
/// other units were built with.
pub fn effective_aliasing(prog: &Program, given: Aliasing) -> Aliasing {
    if prog.all_untyped() { Aliasing::Off } else { given }
}

thread_local! {
    /// The build facts read the way that asks most of the binary in every unit where the
    /// image does not record them (`STRICT_*` bits; see `under_strictest`).
    static STRICTEST: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// Signed overflow wraps around, as under `-fwrapv` (see `CExec::no_overflow`).
pub(crate) const STRICT_WRAP: u8 = 1;
/// A value that is a rounded product: the value without its sign, and operands whose
/// product it is (see `CExec::note_product`).
type Product = (T, (T, T));

/// A sum or difference the build lets the compiler contract (see `CExec::contraction`).
#[derive(Clone, Copy)]
struct Fusable {
    /// The left operand is, as written, a product of the sum's type; the right one.
    left: bool,
    right: bool,
    /// Any operand whose value is a product may be fused (`-ffp-contract=fast`).
    by_value: bool,
    /// Nothing records that the unit's build allows contraction.
    guessed: bool,
}

/// Floating-point expressions are not contracted, as under `-ffp-contract=off` (see
/// `CExec::contraction`).
pub(crate) const STRICT_NO_CONTRACT: u8 = 2;
/// Nothing is assumed of which types may share memory, as under `-fno-strict-aliasing`
/// (see `CExec::aliasing`).
pub(crate) const STRICT_TYPELESS: u8 = 4;
/// Only ISO C's effective-type rules (C11 6.5p6-7) hold, not the compilers' further
/// reading of them (`Aliasing::Compiler` read as `Aliasing::Standard`): what a proof that
/// needed that reading is verified under again, see `verify::verify_following`.
pub(crate) const STRICT_ISO_ALIASING: u8 = 8;
/// The output functions of the C library are not the compiler's built-ins, as under
/// `-ffreestanding` or `-fno-builtin` (see `verify::output_call`).
pub(crate) const STRICT_NO_BUILTIN: u8 = 16;

/// Whether the output functions of the C library are read as no built-ins of the compiler
/// in the units whose options are not known (`STRICT_NO_BUILTIN`).
pub(crate) fn no_builtins_guessed() -> bool {
    strictest(STRICT_NO_BUILTIN)
}

/// Run `f` with the build facts `what` (`STRICT_*` bits) read the way that asks most of the
/// binary in the units whose options the image does not record: where a proof made under
/// the reading that asks least relied on it, the function is verified again so (see
/// `verify::verify_function`).
pub(crate) fn under_strictest<R>(what: u8, f: impl FnOnce() -> R) -> R {
    /// The reading is what it was again whichever way `f` is left: a function given up
    /// in it (a panic, see `verify::caught_limit`) must not leave the next one verified
    /// on this thread to be read so from the start.
    struct Before(u8);
    impl Drop for Before {
        fn drop(&mut self) {
            STRICTEST.with(|w| w.set(self.0));
        }
    }
    let _before = Before(STRICTEST.with(|w| w.replace(w.get() | what)));
    f()
}

/// The readings in force on this thread (see `under_strictest`), and a way to put them
/// back: for `verify::ThreadState`.
pub(crate) fn strictest_state() -> u8 {
    STRICTEST.with(|w| w.get())
}

pub(crate) fn restore_strictest(state: u8) {
    STRICTEST.with(|w| w.set(state));
}

/// Whether a call of a library routine whose code is not in the input was given the meaning its
/// name has.  It no longer is: such a call is a call of an external function like any other,
/// and a library routine's meaning rests only on its code, proved against its contract.  Kept
/// (always `false`) for the API of 0.1.10; nothing reads it.
#[deprecated(
    since = "0.1.11",
    note = "a library routine's meaning now rests only on its code; nothing reads this"
)]
pub const UNLINKED_LIBRARY_MEANING: bool = false;

/// `a`, but ISO C's rules alone where the compilers' further reading is not to be relied on
/// (`STRICT_ISO_ALIASING`), unless `gcc`: in code of units GCC is known to have built with
/// strict aliasing, where that reading is GCC's own rule (see `CExec::in_gcc_units`).
fn iso_only(a: Aliasing, gcc: bool) -> Aliasing {
    if a == Aliasing::Compiler && strictest(STRICT_ISO_ALIASING) && !gcc {
        Aliasing::Standard
    } else {
        a
    }
}

/// Whether ISO C's rules alone are taken where GCC is not known to have built the code
/// with its own (`STRICT_ISO_ALIASING`): a condition of the model assumed now is GCC's rule
/// of such code (see `iso_only`).
pub(crate) fn iso_rules_only() -> bool {
    strictest(STRICT_ISO_ALIASING)
}

fn strictest(what: u8) -> bool {
    STRICTEST.with(|w| w.get() & what != 0)
}

/// Addresses given to source functions the binary does not contain.
pub const GHOST_FUNCS: std::ops::Range<u32> = 0xf7e0_0000..FROZEN_BASE;

/// Addresses cverif gives to functions and objects the binary does not contain (see
/// `GHOST_FUNCS` and `FROZEN_BASE`).  Such an address reaching a comparison means the binary
/// would need the function or object: unsupported, never a mismatch.
pub const NO_BINARY_ADDRESS: std::ops::Range<u32> = GHOST_FUNCS.start..0xf800_0000;

/// Which symbol of the image each source function and object is.
#[non_exhaustive]
pub struct Binding {
    pub funcs: Vec<Option<u32>>,
    pub globals: Vec<Option<u32>>,
    /// Source functions (with a body) that several symbols could be, with the candidates.
    pub ambiguous: Vec<(u32, Vec<u32>)>,
}

/// `app` for `src/app.c`, `build/app.c.o`, `libfw.a(app.o)`.
fn file_stem(path: &str) -> &str {
    let path = match (path.rfind('('), path.ends_with(')')) {
        (Some(i), true) => &path[i + 1..path.len() - 1],
        _ => path,
    };
    let mut name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    while let Some(i) = name.rfind('.') {
        if i == 0 || !matches!(&name[i + 1..], "o" | "obj" | "c" | "lo" | "i") {
            break;
        }
        name = &name[..i];
    }
    name
}

/// Whether the files the image records are named as the program's units are: some piece of
/// the image comes from a file with a unit's name.  (Otherwise the code was built from files
/// under other names, and a file's name says nothing.)
fn files_named_alike(image: &Image, unit_stems: &[&str]) -> bool {
    (image.owners.iter().map(|o| o.1.as_str()))
        .chain(image.symbols.iter().filter_map(|s| s.file.as_deref()))
        .any(|f| unit_stems.contains(&file_stem(f)))
}

/// The file the image's symbols record a symbol as coming from.  A record without a name is
/// none: the `FILE` symbol of a partition of a link-time optimised link has an empty name,
/// and the symbols after it are those of whichever `-flto` units the partition holds (the
/// image's debug information may still say which, see `Image::declared_unit`).
fn recorded_file(s: &crate::image::Symbol) -> Option<&str> {
    s.file.as_deref().filter(|f| !f.is_empty())
}

/// The units a symbol may come from as far as the `file` the image records for it says:
/// `None` where the image does not say (or its files are not named as the units are,
/// `named_alike`); otherwise every unit whose file has that base name (none, for a file that
/// is none of the units).  Base names only narrow: `board/usb.c` and `lib/usb.c` are both
/// `usb`.
fn symbol_units(unit_stems: &[&str], named_alike: bool, file: Option<&str>) -> Option<Vec<usize>> {
    let stem = file_stem(file?);
    let v: Vec<usize> = (0..unit_stems.len()).filter(|&u| unit_stems[u] == stem).collect();
    (!v.is_empty() || named_alike).then_some(v)
}

/// Remove the suffixes link-time optimisation adds when it makes a local symbol unique
/// (`.lto_priv.0`, `.llvm.123`, and for functions a bare `.1`).
fn strip_unique(name: &str, bare_number: bool) -> &str {
    let mut name = name;
    loop {
        let Some(i) = name.rfind('.') else { return name };
        let (head, tail) = (&name[..i], &name[i + 1..]);
        if i == 0 || tail.is_empty() || !tail.bytes().all(|c| c.is_ascii_digit()) {
            return name;
        }
        if let Some(h) = head.strip_suffix(".lto_priv").or_else(|| head.strip_suffix(".llvm")) {
            name = h;
        } else if bare_number {
            name = head;
        } else {
            return name;
        }
    }
}

/// Whether `s`, a symbol that may be the function or object `name` of internal linkage, is
/// a symbol of something with internal linkage: a local symbol, or a global one under a
/// name made unique (`name.lto_priv.N`), as a link-time optimised link has the statics its
/// partitions share.  (A global symbol of the plain name is another unit's definition with
/// external linkage, and stands for the static only where no such symbol does.)
fn is_private(s: &crate::image::Symbol, name: &str) -> bool {
    !s.global || s.name != name
}

/// Decide which symbol each source function and object corresponds to.
///
/// A name with external linkage is the global symbol of that name.  A name with internal
/// linkage may exist once per translation unit: the image's record of which file a local
/// symbol comes from (ELF `FILE` symbols, link-map contributions) selects the right one.
/// Function-local statics are `name.N` (GCC, numbered in declaration order within the file)
/// or `function.name` (clang).  What cannot be decided is left unbound: it is then reported as
/// absent or unverified rather than checked against the wrong code.
///
/// Names only propose.  For an object with internal linkage (a `static` at file scope or in
/// a function), the binding is a choice of where the source's object lives, and what makes a
/// choice sound is not the name it came from: every function is compared with the binary's
/// code at the bound addresses, so a function whose code uses another object than the one
/// chosen for the source's is a difference, never an equivalence; the bound object's initial
/// contents are compared with the source's (`verify::check_data`); and no object of the
/// binary is two of the source's (the last step below), so that the source's objects stay
/// distinct, as C makes them.  What decides between several candidates is evidence from the
/// image's bytes, never the order or form of names:
/// - the file the image records a symbol as coming from (ELF `FILE` symbols, link-map
///   contributions) excludes the units whose file has another name.  These are base names,
///   so they only narrow: two units with one base name (`board/usb.c`, `lib/usb.c`) are
///   both still possible for a symbol of that file, and the symbol is a unit's for sure only
///   if no other of those units defines a static of that name.  Where the symbol table
///   names no file (the symbols of a link-time optimised link follow a `FILE` symbol
///   without a name, and the statics its partitions share are global symbols
///   `name.lto_priv.N`, numbered in no order of the units), the file of a candidate for a
///   name with internal linkage is the unit the image's debug information records as
///   declaring what is at the symbol's address (`Image::declared_unit`), if it has one; a
///   symbol with no record is a candidate for every unit;
/// - the candidate must be large enough to hold the object (it may be larger: an initialised
///   flexible array member, as MicroPython's types have, is in the symbol's size, not the
///   type's);
/// - the addresses the code of the unit's own functions loads and stores (failing that,
///   passes to callees or returns, failing that forms), for the functions whose source uses
///   the object: if those hit candidates, they decide, and only when they hit one (or one
///   of exactly the object's size);
/// - the initial contents, when they are plain bytes and no other unit's object of that name
///   has the same;
/// - the objects that point to it: the address the binary's copy of an object already
///   placed holds where the source's holds the address of the static (`bind_referred`).
pub fn bind_symbols(prog: &Program, image: &Image) -> Binding {
    let unit_stems: Vec<&str> = prog.units.iter().map(|u| file_stem(u)).collect();
    let named_alike = files_named_alike(image, &unit_stems);
    // The unit a symbol's file denotes, if it is one of the program's (and only one):
    // `Some(Some(unit))`; `Some(None)` for a file that is none of the program's units (a
    // static of a unit whose source was not given) in an image whose files are named as the
    // units are; `None` where the image does not say or several units have the file's name.
    let unit_of = |s: &crate::image::Symbol| -> Option<Option<usize>> {
        let stem = file_stem(recorded_file(s)?);
        let mut it = unit_stems.iter().enumerate().filter(|(_, u)| **u == stem);
        match (it.next(), it.next()) {
            (Some((i, _)), None) => Some(Some(i)),
            (None, _) if named_alike => Some(None),
            _ => None,
        }
    };
    let units_of = |s: &crate::image::Symbol| symbol_units(&unit_stems, named_alike, recorded_file(s));
    // The same for a symbol that may be a function or an object of internal linkage: where
    // the symbols name no file for it, the unit the image's debug information records as
    // declaring what is at its address (`Image::declared_unit`), in an image whose records
    // name units as the program's are.  (Not for a definition with external linkage: its
    // unit is here the one that first declares it, which need not be the one that defines
    // it and that the record names.)
    let declared_alike = (image.declared.values()).any(|f| unit_stems.contains(&file_stem(f)));
    let owners_of = |s: &crate::image::Symbol| match recorded_file(s) {
        Some(file) => symbol_units(&unit_stems, named_alike, Some(file)),
        None => symbol_units(&unit_stems, declared_alike, image.declared_unit(s)),
    };
    // Sort the candidates for an internal-linkage definition of unit `unit` (`defs`: the
    // units that define something of that name, `unit` among them) into those that are
    // this unit's for sure (its file allows this unit and no other of `defs`) and those
    // that may be (the image does not say, or another unit of `defs` has the same base
    // name).  A symbol the image records as coming from another file is neither: a function
    // of internal linkage exists once per unit, and the compiler may have inlined this
    // unit's everywhere (no symbol) while another unit's of the same name, given or not
    // among the sources, has one (Trezor One's `erase_sector` of `flash_area.c` and of
    // `norcow.c`).  The function is then absent from the image, which is what it is
    // reported as.
    // (`internal`: the definition has internal linkage, see `owners_of`.)
    let classify = |cands: &[&'_ crate::image::Symbol], unit: usize, defs: &[usize], internal: bool| {
        let mut sure: Vec<u32> = Vec::new();
        let mut unknown: Vec<u32> = Vec::new();
        for s in cands {
            match if internal { owners_of(s) } else { units_of(s) } {
                Some(v) if !v.contains(&unit) => {}
                Some(v) if defs.iter().all(|d| *d == unit || !v.contains(d)) => sure.push(s.addr),
                _ => unknown.push(s.addr),
            }
        }
        sure.sort_unstable();
        sure.dedup();
        unknown.sort_unstable();
        unknown.dedup();
        (sure, unknown)
    };
    // Choose among them: the one that is this unit's for sure; or the one candidate there
    // is, if no other unit defines that name; otherwise the candidates that remain.
    let pick_static = |cands: &[&crate::image::Symbol],
                       unit: usize,
                       defs: &[usize],
                       internal: bool|
     -> Result<Option<u32>, Vec<u32>> {
        let (sure, unknown) = classify(cands, unit, defs, internal);
        let rivals = defs.iter().any(|d| *d != unit);
        match (sure.len(), unknown.len()) {
            (1, _) => Ok(Some(sure[0])),
            (0, 0) => Ok(None),
            (0, 1) if !rivals => Ok(Some(unknown[0])),
            (0, _) => Err(unknown),
            _ => Err(sure),
        }
    };
    // A local symbol the image records as another unit's of the program is that unit's
    // static, never the external-linkage definition of `unit` (OneKey's
    // `is_ethereum_slip44`: the global of `ethereum_networks.c`, discarded by
    // `--gc-sections`, and the static copy a header gives another unit, which the binary
    // has).  Leaving it out can only leave the definition without code in the image (how
    // it is then reported), never compare it with code it is not.  A local symbol of the
    // definition's own unit, or of a file that is none of the units (the partitions of
    // link-time optimisation, which localises functions), may still be it.
    let others_static = |s: &crate::image::Symbol, unit: usize| -> bool {
        !s.global && matches!(unit_of(s), Some(Some(u)) if u != unit)
    };
    let mut out = Binding {
        funcs: Vec::new(),
        globals: Vec::new(),
        ambiguous: Vec::new(),
    };
    // A generated unit can define tens of thousands of objects. Index the
    // exact and LTO spellings in symbol-table order, listing a symbol only
    // once under each spelling. The file and size checks below still decide
    // which of the symbols of a name can belong to this definition.
    let mut functions: HashMap<&str, Vec<&crate::image::Symbol>> = HashMap::new();
    let mut objects_by_name = HashMap::new();
    for s in &image.symbols {
        let func = s.kind == SymKind::Func;
        let names = if func { &mut functions } else { &mut objects_by_name };
        names.entry(&s.name).or_default().push(s);
        let plain = strip_unique(&s.name, func);
        if plain != s.name {
            names.entry(plain).or_default().push(s);
        }
    }
    let mut func_defs: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, f) in prog.funcs.iter().enumerate() {
        if f.body.is_some() {
            let unit = prog.func_unit.get(i).copied().unwrap_or(0) as usize;
            func_defs.entry(&f.name).or_default().push(unit);
        }
    }
    let rust = crate::rust::symbols::roots(prog, image);
    for (i, f) in prog.funcs.iter().enumerate() {
        if f.body.is_none() {
            out.funcs.push(None);
            continue;
        }
        if prog.rust.get(&(i as u32)).is_some_and(|r| r.mangled) {
            // (Several crates of one name define this path, and the image has it at these
            // addresses: which is this function is found by proof, like a static function's
            // address among the symbols of its name.)
            if let Some(candidates) = rust.candidates.get(&*f.name) {
                out.ambiguous.push((i as u32, candidates.clone()));
            }
            out.funcs.push(rust.addr.get(&*f.name).copied().flatten());
            continue;
        }
        let unit = prog.func_unit.get(i).copied().unwrap_or(0) as usize;
        let cands: Vec<&crate::image::Symbol> = functions
            .get(&*f.name)
            .into_iter()
            .flatten()
            .copied()
            .filter(|s| f.is_static || !others_static(s, unit))
            .collect();
        let exact_global: Vec<&&crate::image::Symbol> =
            cands.iter().filter(|s| s.global && s.name == *f.name).collect();
        let a = if !f.is_static && exact_global.len() == 1 {
            Some(exact_global[0].addr)
        } else if !f.is_static && !cands.is_empty() && cands.iter().all(|s| s.addr == cands[0].addr) {
            Some(cands[0].addr)
        } else if cands.is_empty() {
            None
        } else {
            let defs = &func_defs[&*f.name];
            let private = |s: &&crate::image::Symbol| is_private(s, &f.name);
            let locals: Vec<&crate::image::Symbol> = if f.is_static && cands.iter().any(private) {
                cands.iter().copied().filter(private).collect()
            } else {
                cands.clone()
            };
            match pick_static(&locals, unit, defs, f.is_static) {
                Ok(a) => a,
                Err(c) => {
                    out.ambiguous.push((i as u32, c));
                    None
                }
            }
        };
        out.funcs.push(a);
    }
    drop(functions);
    drop(func_defs);
    let mut static_defs: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut local_defs: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, g) in prog.globals.iter().enumerate() {
        if g.is_local_static {
            local_defs.entry(&g.name).or_default().push(i);
        } else if g.is_static {
            let unit = prog.global_unit.get(i).copied().unwrap_or(0) as usize;
            static_defs.entry(&g.name).or_default().push(unit);
        }
    }
    // A local static needs at most two lookups: function.name[.N]
    // (clang) and name.N (GCC). Keep the original symbol order under
    // each key, removing the LTO suffix before testing the final number.
    let mut locals: HashMap<&str, Vec<(&crate::image::Symbol, bool)>> = HashMap::new();
    let mut starts = Vec::new();
    if !local_defs.is_empty() {
        for s in image.symbols.iter().filter(|s| s.kind != SymKind::Func) {
            let name = strip_unique(&s.name, false);
            if let Some((base, n)) = name.rsplit_once('.') {
                locals.entry(name).or_default().push((s, false));
                if !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) {
                    locals.entry(base).or_default().push((s, true));
                }
            }
        }
        for (i, f) in prog.funcs.iter().enumerate() {
            if f.body.is_some() {
                starts.push((f.loc.file, f.loc.line, i));
            }
        }
        starts.sort_unstable();
    }
    // Last definition starting before the local in this file. For
    // ties on a line, take the last function in program order.
    let enclosing = |g: &Global| -> Option<usize> {
        let i = starts.partition_point(|&(file, line, _)| (file, line) <= (g.loc.file, g.loc.line));
        let &(file, _, fid) = starts.get(i.checked_sub(1)?)?;
        (file == g.loc.file).then_some(fid)
    };
    let rust_objects = crate::rust::symbols::objects(prog, image);
    // The statics at file scope left unbound among several symbols, with those symbols'
    // addresses (see `bind_referred`).
    let mut undecided: HashMap<usize, Vec<u32>> = HashMap::new();
    for (i, g) in prog.globals.iter().enumerate() {
        if prog.rust_statics.contains(&(i as u32)) {
            out.globals.push(rust_objects.get(&*g.name).copied().flatten());
            continue;
        }
        let unit = prog.global_unit.get(i).copied().unwrap_or(0) as usize;
        let a = if g.is_local_static {
            let defs = &local_defs[&*g.name];
            let candidates = |key: &str, numbered: bool| -> Vec<_> {
                locals
                    .get(key)
                    .into_iter()
                    .flatten()
                    .filter(|(_, has_number)| !numbered || *has_number)
                    .map(|&(s, _)| s)
                    .filter(|s| owners_of(s).is_none_or(|v| v.contains(&unit)))
                    .collect()
            };
            let me = enclosing(g);
            let clang = me
                .map(|fid| candidates(&format!("{}.{}", prog.funcs[fid].name, g.name), false))
                .unwrap_or_default();
            let same_name = |same_fn: bool| -> Vec<usize> {
                let owner = |i: Option<usize>| i.map(|fid| &*prog.funcs[fid].name as *const str);
                defs.iter()
                    .copied()
                    .filter(|&j| {
                        prog.global_unit.get(j).copied().unwrap_or(0) as usize == unit
                            && (!same_fn || owner(enclosing(&prog.globals[j])) == owner(me))
                    })
                    .collect()
            };
            let (named, peers) = if clang.is_empty() {
                (candidates(&g.name, true), same_name(false))
            } else {
                (clang, same_name(true))
            };
            let size = prog.size_of(g.ty);
            let fits = |s: &crate::image::Symbol| s.size == 0 || size.is_none_or(|n| s.size >= n);
            if named.len() == 1 && peers.len() == 1 && fits(named[0]) {
                Some(named[0].addr)
            } else {
                // Several of that name.  The numbers in the names (GCC's `name.N`, clang's
                // `function.name.N`) are the order the compiler emits them in, which says
                // nothing the image's bytes show (GCC's is not the order of the
                // declarations), so they decide nothing.  The size may: the one of this
                // object's size, if the name has one object of that size.  Otherwise the
                // code decides, below, or it stays unbound and what uses it is reported as
                // not verified.
                let sized: Vec<u32> = (named.iter())
                    .filter(|s| Some(s.size) == size)
                    .map(|s| s.addr)
                    .collect();
                let alike = (peers.iter())
                    .filter(|&&j| prog.size_of(prog.globals[j].ty) == size)
                    .count();
                let units: Vec<_> = defs
                    .iter()
                    .map(|&j| prog.global_unit.get(j).copied().unwrap_or(0) as usize)
                    .collect();
                let sure = classify(&named, unit, &units, true).1.is_empty() || prog.units.len() == 1;
                if sure && named.len() == peers.len() && alike == 1 && sized.len() == 1 {
                    Some(sized[0])
                } else {
                    // Several of this name and size (`static int acc;` in two functions): the
                    // one of them the enclosing function's code is seen to load or store.
                    // Which object of the binary a private static is does not matter as long
                    // as no two of the source's are the same object, each has the size and
                    // the initial contents of the source's (compared like every bound object),
                    // and each function is verified against the object chosen for its own:
                    // a function that uses another one is then a difference.  The choice is
                    // made unique (one candidate, one such static in the function, the
                    // function's code at one address that no other source function has) and
                    // made injective below; when it is not, the object stays unbound.
                    //
                    // The image may hold fewer objects of that name than the unit defines
                    // (`--gc-sections` drops a function that nothing calls together with its
                    // static: OneKey's `se0N_get_version`, of which one is kept).  A static
                    // without a candidate stays unbound, and what uses it is not verified;
                    // the others are bound as above, by what their own function's code
                    // accesses.  Nothing of the argument above needs every static of the
                    // name to have a place: the place of one is chosen from its own
                    // function's code, compared like any, and two of the source's that come
                    // to one object are both undone below.  (More candidates than statics
                    // still binds nothing: the image is not what these sources build.)
                    let in_fn = (same_name(true).iter())
                        .filter(|&&j| prog.size_of(prog.globals[j].ty) == size)
                        .count();
                    let sized: Vec<&crate::image::Symbol> =
                        named.iter().copied().filter(|s| Some(s.size) == size).collect();
                    let mine = match (me, sure && named.len() <= peers.len() && in_fn == 1) {
                        (Some(k), true) => code_hits(image, &out.funcs, &[k], &sized),
                        _ => Vec::new(),
                    };
                    (mine.len() == 1).then(|| mine[0])
                }
            }
        } else {
            let cands: Vec<&crate::image::Symbol> = objects_by_name
                .get(&*g.name)
                .into_iter()
                .flatten()
                .copied()
                .filter(|s| g.is_static || !others_static(s, unit))
                .collect();
            let exact_global: Vec<&&crate::image::Symbol> =
                cands.iter().filter(|s| s.global && s.name == *g.name).collect();
            if !g.is_static && !exact_global.is_empty() {
                Some(exact_global[0].addr)
            } else if !g.is_static && !cands.is_empty() && cands.iter().all(|s| s.addr == cands[0].addr) {
                Some(cands[0].addr)
            } else if cands.is_empty() || !g.is_static {
                None
            } else {
                let defs = &static_defs[&*g.name];
                let size = prog.size_of(g.ty);
                let private = |s: &&crate::image::Symbol| is_private(s, &g.name);
                let locals: Vec<&crate::image::Symbol> = (if cands.iter().any(private) {
                    cands.iter().copied().filter(private).collect()
                } else {
                    cands.clone()
                })
                .into_iter()
                .filter(|s| s.size == 0 || size.is_none_or(|n| s.size >= n))
                .collect();
                // What the unit's code accesses decides, among the candidates its file and
                // size leave, if it accesses any (see the comment of this function).
                let (sure, unknown) = classify(&locals, unit, defs, true);
                let open: Vec<&crate::image::Symbol> = (locals.iter().copied())
                    .filter(|s| sure.contains(&s.addr) || unknown.contains(&s.addr))
                    .collect();
                // A code hit can only select an address in `open`. If
                // every hit would confirm the unique choice, avoid walking
                // every function body just to confirm it.
                let choice = pick_static(&locals, unit, defs, true);
                let decided = matches!(choice, Ok(Some(a)) if open.iter().all(|s| s.addr == a));
                let users: Vec<usize> = if open.is_empty() || decided {
                    Vec::new()
                } else {
                    (0..prog.funcs.len())
                        .filter(|&k| prog.func_unit.get(k).copied().unwrap_or(0) as usize == unit)
                        .filter(|&k| {
                            (prog.funcs[k].body.as_ref()).is_some_and(|b| b.exprs().any(|e| mentions(e, i as u32)))
                        })
                        .collect()
                };
                let hits = code_hits(image, &out.funcs, &users, &open);
                let bound = match choice {
                    _ if !hits.is_empty() => {
                        // Several: the one of exactly the object's size, if only one is.
                        let exact: Vec<u32> = (hits.iter().copied())
                            .filter(|&a| open.iter().any(|s| s.addr == a && Some(s.size) == size))
                            .collect();
                        match (hits.len(), exact.len()) {
                            (1, _) => Some(hits[0]),
                            (_, 1) => Some(exact[0]),
                            _ => None,
                        }
                    }
                    Ok(a) => a,
                    Err(c) => {
                        // Tell them apart by their initial contents, if those are plain bytes.
                        let want = g.init.as_ref().filter(|i| i.relocs.is_empty()).map(|i| {
                            let mut b = i.bytes.clone();
                            b.resize(prog.size_of(g.ty).unwrap_or(0) as usize, 0);
                            b
                        });
                        let same: Vec<u32> = match &want {
                            Some(w) if !w.is_empty() => c
                                .iter()
                                .copied()
                                .filter(|&a| image.read(a, w.len() as u32) == Some(&w[..]))
                                .collect(),
                            _ => Vec::new(),
                        };
                        // Unique here, and no other unit's object of that name looks the same.
                        let twin = prog.globals.iter().enumerate().any(|(j, h)| {
                            j != i
                                && h.is_static
                                && !h.is_local_static
                                && h.name == g.name
                                && h.init.as_ref().map(|i| &i.bytes) == g.init.as_ref().map(|i| &i.bytes)
                        });
                        (same.len() == 1 && !twin).then(|| same[0])
                    }
                };
                if bound.is_none() && !open.is_empty() {
                    undecided.insert(i, open.iter().map(|s| s.addr).collect());
                }
                bound
            }
        };
        out.globals.push(a);
    }
    drop(objects_by_name);
    drop(static_defs);
    drop(locals);
    drop(local_defs);
    drop(starts);
    bind_referred(prog, image, &mut out.globals, undecided);
    bind_literals(prog, image, &mut out.globals, &unit_of);
    // No object of the binary is two of the source's: a static (at file scope or in a
    // function) whose place overlaps the place of another object the source defines stays
    // unbound.  (Every overlap is found before any is undone, so that two statics that are
    // one object both go; the compound literals, which `bind_literals` places on these
    // terms already, are left to it.)
    let mut spans: Vec<(u32, u32, usize)> = (0..prog.globals.len())
        .filter_map(|j| {
            let h = &prog.globals[j];
            let a = out.globals[j]?;
            let n = prog.size_of(h.ty).filter(|&n| n > 0)?;
            (h.defined && !h.literal).then_some((a, a.saturating_add(n), j))
        })
        .collect();
    spans.sort_unstable();
    let mut clash: Vec<usize> = Vec::new();
    let mut k = 0;
    while k < spans.len() {
        // The objects that overlap one after the other from `k` on.
        let (mut end, mut e) = (spans[k].1, k + 1);
        while e < spans.len() && spans[e].0 < end {
            end = end.max(spans[e].1);
            e += 1;
        }
        if e - k > 1 {
            clash.extend(spans[k..e].iter().map(|s| s.2));
        }
        k = e;
    }
    for j in clash {
        if prog.globals[j].is_static || prog.globals[j].is_local_static {
            out.globals[j] = None;
        }
    }
    out
}

/// A structure of `env.split_unsure` that function `fid` or a source function it calls,
/// directly or not, names.
pub(crate) fn uses_unsure_split(prog: &Program, env: &CEnv, fid: u32) -> Option<u32> {
    if env.split_unsure.is_empty() {
        return None;
    }
    fn walk(e: &Expr, unsure: &[u32], found: &mut Option<u32>, calls: &mut Vec<u32>) {
        match e.kind {
            EK::Global(g) if unsure.contains(&g) => *found = found.or(Some(g)),
            EK::Func(f) => calls.push(f),
            _ => {}
        }
        for x in e.children() {
            walk(x, unsure, found, calls);
        }
    }
    let mut seen: HashSet<u32> = HashSet::new();
    let mut todo = vec![fid];
    while let Some(f) = todo.pop() {
        if !seen.insert(f) {
            continue;
        }
        let Some(body) = prog.funcs.get(f as usize).and_then(|x| x.body.as_ref()) else {
            continue;
        };
        let mut found = None;
        for e in body.exprs() {
            walk(e, &env.split_unsure, &mut found, &mut todo);
        }
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Whether expression `e` names global `g`.
fn mentions(e: &Expr, g: u32) -> bool {
    matches!(e.kind, EK::Global(x) if x == g) || e.children().into_iter().any(|c| mentions(c, g))
}

/// The candidates (symbols for one source object) that the code of the source functions
/// `users` is seen to access: for each function, those holding an address its code loads
/// or stores at; failing that, one whose address it passes to a callee or returns (an object
/// the code only takes the address of, as `static char version[16]` is passed to a reader and
/// returned); failing that, one whose address it forms at all (GCC 14 may form a neighbour's
/// address and add to it, so the neighbour's is formed too, but only the object's is passed).
/// A function bound to no code, or to code that another source function is bound to as well
/// (identical code folding: whose accesses those are is not known), says nothing.
///
/// This is only evidence for the choice; what makes the choice sound is that it is unique,
/// injective and compared (see `bind_symbols`).
fn code_hits(image: &Image, funcs: &[Option<u32>], users: &[usize], cands: &[&crate::image::Symbol]) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for &k in users {
        let Some(fa) = funcs.get(k).copied().flatten() else {
            continue;
        };
        if funcs.iter().filter(|x| **x == Some(fa)).count() > 1 {
            continue;
        }
        let len = image.func_at(fa).map_or(0, |s| s.size);
        let (seen, passed, formed) = constant_accesses(image, fa & !1, len);
        let within = |seen: &[u32]| -> Vec<u32> {
            (cands.iter())
                .filter(|s| seen.iter().any(|&a| a >= s.addr && a - s.addr < s.size.max(1)))
                .map(|s| s.addr)
                .collect()
        };
        let mut mine = within(&seen);
        if mine.is_empty() {
            mine = within(&passed);
        }
        if mine.is_empty() {
            mine = within(&formed);
        }
        out.extend(mine);
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Place the statics at file scope that their name, file, size, contents and their unit's
/// code left `undecided` among several symbols (the statics of one name of several `-flto`
/// units, which link-time optimisation renames `name.lto_priv.N` in no order of the units)
/// by the objects that point to them: where the initializer of a placed object holds the
/// address of such a static, the binary's copy of that object holds the address of one of
/// the candidates, and every placed object that points to the static agrees on which, that
/// candidate is the static.  Repeated, as a static so placed may point to another.
///
/// Like every choice among candidates this is only what proposes the place (see
/// `bind_symbols`): the static's contents there are compared with the source's, as are
/// those of the objects that point to it, the functions that use it are compared with the
/// binary's code at that address, and a place that is another object's too is undone.
fn bind_referred(prog: &Program, image: &Image, globals: &mut [Option<u32>], mut undecided: HashMap<usize, Vec<u32>>) {
    while !undecided.is_empty() {
        // Per undecided static: the candidates the placed objects point to.
        let mut pointed: HashMap<usize, Vec<u32>> = HashMap::new();
        for (h, g) in prog.globals.iter().enumerate() {
            let (Some(base), true) = (globals[h], g.defined) else {
                continue;
            };
            for (off, t, add) in g.init.iter().flat_map(|i| &i.relocs) {
                let SymRef::Global(c) = t else { continue };
                let c = *c as usize;
                let Some(cands) = undecided.get(&c) else { continue };
                let Some(w) = image.read(base.wrapping_add(*off), 4) else {
                    continue;
                };
                let at = u32::from_le_bytes([w[0], w[1], w[2], w[3]]).wrapping_sub(*add as u32);
                if cands.contains(&at) {
                    pointed.entry(c).or_default().push(at);
                }
            }
        }
        let mut changed = false;
        for (c, at) in pointed {
            // (Pointed to at two candidates: the binary has two objects where the source
            // has one, and neither is chosen.)
            undecided.remove(&c);
            if at.iter().all(|a| *a == at[0]) {
                globals[c] = Some(at[0]);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

/// Place the compound literals outside functions (`Global::literal`), which the source does
/// not name.  Which object of the binary each one is matters only in two ways: no object of
/// the binary is two of the source's (distinct objects do not share storage; only `const`
/// compound literals may, C11 6.5.2.5p7), and each holds the source's initial contents,
/// which `verify::check_data` compares as it does every placed object's.  Under any placement
/// that keeps both, a function proved to behave as its source does so: nothing in C tells
/// two such objects apart but their contents and that they are distinct.  A placement that is
/// not the compiler's shows up as a difference (the contents, or a pointer to the literal the
/// binary's code or data does not hold), never as an equivalence that does not hold.
///
/// In order of preference:
/// 1. where the binary's copy of a placed object whose initializer points into the literal
///    points (as string literals are found), if the literal's bytes are there; repeated for a
///    literal a literal points to;
/// 2. GCC's name `__compound_literal.N`, which the rule for every static object has already
///    looked for;
/// 3. clang's names `.compoundliteral` and `.compoundliteral.N` (numbered in the order clang
///    emits them, not the source's): the one such object of the literal's size and bytes,
///    if no other literal of the program has those bytes.
///
/// Then a literal that shares storage with another placed object is not placed after all
/// (unless both are `const` literals): what uses it is reported as not verified.
fn bind_literals(
    prog: &Program,
    image: &Image,
    globals: &mut [Option<u32>],
    unit_of: &dyn Fn(&crate::image::Symbol) -> Option<Option<usize>>,
) {
    let lits: Vec<usize> = (0..prog.globals.len()).filter(|&i| prog.globals[i].literal).collect();
    if lits.is_empty() {
        return;
    }
    // Literal `i`'s bytes are at `at`, but for the words that hold an address (compared once
    // everything is placed).
    let holds = |i: usize, at: u32| -> bool {
        let g = &prog.globals[i];
        let (Some(size), Some(init)) = (prog.size_of(g.ty), &g.init) else {
            return false;
        };
        let mut want = init.bytes.clone();
        want.resize(want.len().max(size as usize), 0);
        let Some(have) = image.read(at, want.len() as u32) else {
            return false;
        };
        let mut skip = vec![false; want.len()];
        for (off, _, _) in &init.relocs {
            let o = *off as usize;
            if let Some(s) = skip.get_mut(o..o + 4) {
                s.fill(true);
            }
        }
        (0..want.len()).all(|k| skip[k] || want[k] == have[k])
    };
    let clang_name = |n: &str| {
        n == ".compoundliteral"
            || n.strip_prefix(".compoundliteral.")
                .is_some_and(|r| !r.is_empty() && r.bytes().all(|c| c.is_ascii_digit()))
    };
    // (Each placement may allow more of the other kind: a literal placed by its name points
    // to another.)
    let mut derived = vec![false; prog.globals.len()];
    loop {
        let mut changed = false;
        // 1.
        for (h, g) in prog.globals.iter().enumerate() {
            let (Some(base), true) = (globals[h], g.defined) else {
                continue;
            };
            for (off, t, add) in g.init.iter().flat_map(|i| &i.relocs) {
                let SymRef::Global(c) = t else { continue };
                let c = *c as usize;
                if !prog.globals[c].literal || derived[c] {
                    continue;
                }
                let Some(w) = image.read(base.wrapping_add(*off), 4) else {
                    continue;
                };
                let at = u32::from_le_bytes([w[0], w[1], w[2], w[3]]).wrapping_sub(*add as u32);
                if holds(c, at) {
                    globals[c] = Some(at);
                    derived[c] = true;
                    changed = true;
                }
            }
        }
        // 3.
        for &i in &lits {
            if globals[i].is_some() {
                continue;
            }
            let g = &prog.globals[i];
            let unit = prog.global_unit.get(i).copied().unwrap_or(0) as usize;
            let Some(size) = prog.size_of(g.ty).filter(|&s| s > 0) else {
                continue;
            };
            let mut cands: Vec<u32> = (image.symbols.iter())
                .filter(|s| s.kind != SymKind::Func && s.size == size && clang_name(&s.name))
                .filter(|s| unit_of(s).is_none_or(|u| u == Some(unit)))
                .map(|s| s.addr)
                .filter(|&a| holds(i, a))
                .collect();
            cands.sort_unstable();
            cands.dedup();
            if let [a] = cands[..]
                && !lits.iter().any(|&j| j != i && holds(j, a))
            {
                globals[i] = Some(a);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // No storage shared.
    let span = |i: usize| -> Option<(u32, u32)> {
        let a = globals[i]?;
        let size = prog.size_of(prog.globals[i].ty).filter(|&s| s > 0)?;
        Some((a, a.wrapping_add(size)))
    };
    let shared: Vec<usize> = (lits.iter().copied())
        .filter(|&i| {
            let Some((lo, hi)) = span(i) else { return false };
            (0..prog.globals.len()).any(|j| {
                let both_const = prog.globals[j].literal && prog.globals[i].is_const && prog.globals[j].is_const;
                j != i && !both_const && span(j).is_some_and(|(l, h)| l < hi && lo < h)
            })
        })
        .collect();
    for i in shared {
        globals[i] = None;
    }
}

/// The addresses a function's code loads from or stores to through a base register that
/// holds a constant (a literal-pool word, `adr`, `movw`/`movt`, plus immediates), found by
/// reading the instructions in order; the constants among those held in the argument
/// registers at a call or in `r0` at a return; and the constants its code forms in registers
/// that way (whether or not they are then used as an address).  A guess, not a fact (it
/// ignores where branches lead): only used to choose among objects that are then checked by
/// verification.
fn constant_accesses(image: &Image, start: u32, size: u32) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
    use crate::thumb::decode::{Addr, DpOp, Offset, Op, Operand, decode};
    let mut regs: [Option<u32>; 16] = [None; 16];
    let mut out = Vec::new();
    let mut formed = Vec::new();
    let mut passed = Vec::new();
    let end = start.saturating_add(size);
    let mut pc = start;
    while pc + 2 <= end {
        if image.is_data_in_code(pc) {
            pc += 2;
            continue;
        }
        let Some(bytes) = image.read(pc, (end - pc).min(4)) else {
            break;
        };
        let Some(insn) = decode(bytes, pc, false) else { break };
        pc += insn.len as u32;
        let mut access = |a: &Addr, regs: &mut [Option<u32>; 16]| match *a {
            Addr::Base {
                rn,
                offset,
                index,
                wback,
            } => {
                let o = match offset {
                    Offset::Imm(o) => Some(o as u32),
                    Offset::Reg { rm, shift } => regs[rm as usize & 15].map(|v| v << shift),
                };
                if let (Some(b), Some(o)) = (regs[rn as usize & 15], o) {
                    out.push(if index { b.wrapping_add(o) } else { b });
                    if wback {
                        regs[rn as usize & 15] = Some(b.wrapping_add(o));
                    }
                } else if wback {
                    regs[rn as usize & 15] = None;
                }
            }
            Addr::Lit(_) => {}
        };
        let set = |regs: &mut [Option<u32>; 16], r: u8, v: Option<u32>| regs[r as usize & 15] = v;
        let before = regs;
        match insn.op {
            Op::Bl { .. } | Op::Blx { .. } => passed.extend(regs[..4].iter().flatten()),
            Op::Bx { rm: 14 } => passed.extend(regs[0]),
            Op::LoadMulti { regs: list, .. } if list & 1 << 15 != 0 => passed.extend(regs[0]),
            _ => {}
        }
        match insn.op {
            Op::Load {
                rt,
                size: 4,
                addr: Addr::Lit(a),
                ..
            } => {
                let v = image.read(a, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                set(&mut regs, rt, v);
            }
            Op::Load { rt, ref addr, .. } => {
                access(addr, &mut regs);
                set(&mut regs, rt, None);
            }
            Op::Store { ref addr, .. } | Op::StoreDual { ref addr, .. } => access(addr, &mut regs),
            Op::LoadDual { rt, rt2, ref addr } => {
                access(addr, &mut regs);
                set(&mut regs, rt, None);
                set(&mut regs, rt2, None);
            }
            Op::Adr { rd, target } => set(&mut regs, rd, Some(target)),
            Op::Movt { rd, imm } => {
                let v = regs[rd as usize & 15].map(|v| (v & 0xffff) | (imm as u32) << 16);
                set(&mut regs, rd, v);
            }
            Op::Dp {
                op,
                rd: Some(rd),
                rn,
                src,
                ..
            } => {
                let v = match (op, rn.map(|r| regs[r as usize & 15]), src) {
                    (DpOp::Mov, None, Operand::Imm { value, .. }) => Some(value),
                    (DpOp::Mov, None, Operand::Reg { rm, amount: 0, .. }) => regs[rm as usize & 15],
                    (DpOp::Add, Some(Some(b)), Operand::Imm { value, .. }) => Some(b.wrapping_add(value)),
                    (DpOp::Sub, Some(Some(b)), Operand::Imm { value, .. }) => Some(b.wrapping_sub(value)),
                    _ => None,
                };
                set(&mut regs, rd, v);
            }
            Op::Dp { rd: None, .. }
            | Op::B { .. }
            | Op::Cbz { .. }
            | Op::It { .. }
            | Op::Nop
            | Op::Bx { .. }
            | Op::TableBranch { .. } => {}
            Op::StoreMulti { rn, wback, .. } => {
                if wback {
                    set(&mut regs, rn, None);
                }
            }
            Op::ShiftReg { rd, .. }
            | Op::Mul { rd, .. }
            | Op::Mla { rd, .. }
            | Op::MulHalves { rd, .. }
            | Op::Mls { rd, .. }
            | Op::Div { rd, .. }
            | Op::Bfi { rd, .. }
            | Op::Bfc { rd, .. }
            | Op::Bfx { rd, .. }
            | Op::Extend { rd, .. }
            | Op::Clz { rd, .. }
            | Op::Rbit { rd, .. }
            | Op::Rev { rd, .. }
            | Op::Rev16 { rd, .. }
            | Op::Revsh { rd, .. }
            | Op::Sat { rd, .. } => set(&mut regs, rd, None),
            Op::MulLong { rdlo, rdhi, .. } | Op::Umaal { rdlo, rdhi, .. } => {
                set(&mut regs, rdlo, None);
                set(&mut regs, rdhi, None);
            }
            Op::LoadMulti {
                rn, regs: list, wback, ..
            } => {
                for (r, v) in regs.iter_mut().enumerate() {
                    if list & (1 << r) != 0 {
                        *v = None;
                    }
                }
                if wback {
                    set(&mut regs, rn, None);
                }
            }
            Op::Bl { .. } | Op::Blx { .. } => {
                for r in [0, 1, 2, 3, 12, 14] {
                    regs[r] = None;
                }
            }
            _ => regs = [None; 16],
        }
        for (r, v) in regs.iter().enumerate() {
            if let Some(v) = *v
                && before[r] != Some(v)
            {
                formed.push(v);
            }
        }
    }
    (out, passed, formed)
}

/// Globals that some expression of the program may modify or take the address of: every use
/// other than reading the object, one of its members or one of its elements.
fn touched_globals(prog: &Program) -> HashSet<u32> {
    globals_used(prog, true)
}

fn asm_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$' || c == '.'))
}

fn asm_names(text: &str) -> impl Iterator<Item = &str> {
    asm_words(text).flat_map(|w| std::iter::once(w).chain(w.split_once('.').map(|(base, _)| base)))
}

/// Objects of static storage duration that nothing can observe: the program only ever stores
/// to them, by name.  Each one:
/// - has internal linkage (a file-scope or block-scope `static`), is defined, and is neither
///   `volatile` (nor stored to through a `volatile` lvalue) nor `const`;
/// - carries no attribute or asm label through which the linker or code the unit does not
///   show can see it (`used`, `section`, `retain`, `alias`..., see `Program::pinned`), and no
///   attribute names it (the target of another declaration's `alias`);
/// - appears in the program only as the object an assignment stores to: by name, through
///   members and bit-fields, and through elements (`a[i] = v`, the array's address taken only
///   to be indexed and stored through at once).  Never read (no load, no compound assignment
///   or increment), its address never taken otherwise (not kept, passed, returned, compared,
///   in an initialiser), not named by the text of any `asm` (statement, block or file-scope);
/// - is not named by a function definition the front end could not read (by an identifier
///   or a word of a string literal of its body, see `Program::unread_names`): such a body
///   may do anything with an object it names.  One that does not name it cannot reach it
///   (internal linkage, and no pointer to it exists), so a unit with unread functions (the
///   inline functions of a header with assembly the front end does not model: CMSIS) keeps
///   its other statics in;
/// - belongs to a unit that defines no `naked` function, nor other body in assembly that the
///   front end read (whose text it compares rather than models).  Only the unit with the
///   body counts: a function declared in the unit (by a header it includes) and defined in
///   another is assembled with that other unit, where the static's local symbol is not
///   visible (internal linkage: another object file cannot name it), so its text cannot
///   reach the static (Trezor's `bootutils.c`, which calls the `naked` `call_with_new_stack`
///   of `sysutils.c`).
///
/// No other unit can name it (internal linkage), and no pointer to it exists, so no code of
/// the program, in the unit or out of it, can read what it holds: its contents are not part of
/// what any function does, and a compiler may remove it with every store to it (GCC does).
/// Its stores need not be compared, which is what `CEnv::ghosts` does for the ones the binary
/// does not contain.
fn write_only_statics(prog: &Program) -> HashSet<u32> {
    /// Whether `e` is an lvalue that a store may go to without counting as a use of its
    /// object: the object by name, a member, bit-field or element of one; the indices it
    /// evaluates are added to `idx`.
    fn target<'e>(p: &Program, e: &'e Expr, idx: &mut Vec<&'e Expr>) -> bool {
        if p.is_volatile(e.ty) {
            return false;
        }
        match &e.kind {
            EK::Global(_) => true,
            EK::Member(b, _) | EK::BitField(b, ..) => target(p, b, idx),
            EK::Deref(ptr) => {
                let mut q: &Expr = ptr;
                loop {
                    match &q.kind {
                        EK::PtrAdd(x, i, _) => {
                            idx.push(i);
                            q = x;
                        }
                        EK::Cast(x) => q = x,
                        _ => break,
                    }
                }
                matches!(&q.kind, EK::Addr(inner) if target(p, inner, idx))
            }
            _ => false,
        }
    }
    /// Every global `e` uses other than as the object a store goes to.
    fn walk<'a>(p: &Program, e: &'a Expr, used: &mut HashSet<u32>, names: &mut HashSet<&'a str>) {
        match &e.kind {
            EK::Global(g) => {
                used.insert(*g);
            }
            EK::Assign(a, b) => {
                let mut idx = Vec::new();
                if target(p, a, &mut idx) {
                    idx.into_iter().for_each(|i| walk(p, i, used, names));
                } else {
                    walk(p, a, used, names);
                }
                walk(p, b, used, names);
                return;
            }
            EK::Asm(a) => names.extend(asm_names(&a.template)),
            EK::AsmBlock(a) => names.extend(asm_names(&a.name)),
            _ => {}
        }
        for x in e.children() {
            walk(p, x, used, names);
        }
    }
    // Units that define a function in assembly the front end read.  (A body it could not read
    // is `unsupported`: what it names is in `unread_names`, below.)  The unit of its body, not
    // the one that first declared it (a header's prototype); where no unit is recorded for
    // its body, every unit it is known in.
    let mut partial: HashSet<u16> = HashSet::new();
    for (i, f) in prog.funcs.iter().enumerate() {
        if f.unsupported.is_none() && (f.opaque || f.asm.is_some()) {
            match prog.func_def_unit.get(i).copied().flatten() {
                Some(u) => {
                    partial.insert(u);
                }
                None => partial.extend(prog.func_unit.get(i).copied()),
            }
        }
    }
    // A device header may repeat an inline assembly template in every
    // unit. Match the union of its names against the globals once.
    let mut names = HashSet::new();
    let mut used: HashSet<u32> = HashSet::new();
    for f in &prog.funcs {
        if let Some(body) = &f.body {
            body.exprs().for_each(|e| walk(prog, e, &mut used, &mut names));
        }
        if let Some(text) = &f.asm {
            names.extend(asm_names(text));
        }
    }
    for g in &prog.globals {
        for (_, sym, _) in g.init.iter().flat_map(|i| &i.relocs) {
            if let SymRef::Global(i) = sym {
                used.insert(*i);
            }
        }
    }
    for (_, text) in &prog.file_asm {
        names.extend(asm_names(text));
    }
    used.extend((0..prog.globals.len() as u32).filter(|&g| prog.unread_names.contains(&prog.globals[g as usize].name)));
    (0..prog.globals.len() as u32)
        .filter(|&i| {
            let g = &prog.globals[i as usize];
            g.is_static
                && g.defined
                && !g.is_volatile
                && !g.is_const
                && !g.literal
                && !used.contains(&i)
                && !names.contains(&*g.name)
                && !prog.pinned.contains(&i)
                && !prog.attr_names.contains(&g.name)
                && prog.global_unit.get(i as usize).is_some_and(|u| !partial.contains(u))
        })
        .collect()
}

/// The globals whose value the program can read: those with external linkage, those a function
/// that can run names (or the template of an `asm` in it), and those whose address the
/// initialiser of a global the program reads from holds.  A function can run if it has external
/// linkage, if the binary has it (`present`), or if a function that can run or such an
/// initialiser refers to it; a static function the compiler removed and nothing refers to never
/// runs.  A static pointer that the program only reads to access memory through it (`*p`,
/// `p[i]`, `p->m`, never `&p` nor `&*p`) is read from, but its value goes nowhere: it is not
/// in the result, while the objects its initialiser points to are.
fn readable_globals(prog: &Program, present: &[bool]) -> HashSet<u32> {
    enum Item {
        Func(u32),
        Global(u32),
    }
    // The first reachable template builds the index. Each named item
    // needs to enter the reachability walk only once, even if thousands
    // of templates mention it. Keep all definitions of a given name.
    struct References<'a> {
        prog: &'a Program,
        remaining: Option<HashMap<&'a str, Vec<Item>>>,
    }
    impl References<'_> {
        fn mention<'w>(&mut self, words: impl Iterator<Item = &'w str>, full: &mut Vec<u32>, fs: &mut Vec<u32>) {
            let names = self.remaining.get_or_insert_with(|| {
                let mut names: HashMap<&str, Vec<Item>> = HashMap::new();
                for (i, g) in self.prog.globals.iter().enumerate() {
                    names.entry(&g.name).or_default().push(Item::Global(i as u32));
                }
                for (i, f) in self.prog.funcs.iter().enumerate() {
                    names.entry(&f.name).or_default().push(Item::Func(i as u32));
                }
                names
            });
            for word in words {
                if let Some(items) = names.remove(word) {
                    for item in items {
                        match item {
                            Item::Global(g) => full.push(g),
                            Item::Func(f) => fs.push(f),
                        }
                    }
                }
            }
        }
    }
    /// `e`, under an `&` when `addr`: the globals read (`full`), the static globals only
    /// dereferenced (`deref`), the functions referred to.
    fn walk(
        p: &mut References<'_>,
        e: &Expr,
        addr: bool,
        full: &mut Vec<u32>,
        deref: &mut Vec<u32>,
        fs: &mut Vec<u32>,
    ) {
        match &e.kind {
            EK::Global(g) => full.push(*g),
            EK::Func(f) => fs.push(*f),
            EK::Asm(a) => p.mention(asm_names(&a.template), full, fs),
            EK::AsmBlock(a) => {
                p.mention(asm_words(&a.name), full, fs);
                if let Some(x) = &a.input {
                    walk(p, x, false, full, deref, fs);
                }
            }
            EK::Deref(ptr) if !addr => {
                let mut q: &Expr = ptr;
                loop {
                    match &q.kind {
                        EK::Cast(x) => q = x,
                        EK::PtrAdd(x, i, _) => {
                            walk(p, i, addr, full, deref, fs);
                            q = x;
                        }
                        _ => break,
                    }
                }
                if let EK::Load(l) = &q.kind
                    && let EK::Global(g) = l.kind
                    && p.prog.globals[g as usize].is_static
                {
                    deref.push(g);
                    return;
                }
                walk(p, ptr, addr, full, deref, fs);
                return;
            }
            EK::Addr(x) => {
                walk(p, x, true, full, deref, fs);
                return;
            }
            _ => {}
        }
        for x in subexprs(e) {
            walk(p, x, addr, full, deref, fs);
        }
    }
    let mut references = References { prog, remaining: None };
    let mut work: Vec<Item> = Vec::new();
    let mut funcs: HashSet<u32> = HashSet::new();
    // Globals read from (their initialiser's targets are read from too), and of these, those
    // whose value is read.
    let mut used: HashSet<u32> = HashSet::new();
    let mut globals: HashSet<u32> = HashSet::new();
    for (i, f) in prog.funcs.iter().enumerate() {
        if !f.is_static || present.get(i).copied().unwrap_or(true) {
            funcs.insert(i as u32);
            work.push(Item::Func(i as u32));
        }
    }
    for (i, g) in prog.globals.iter().enumerate() {
        if !g.is_static {
            used.insert(i as u32);
            globals.insert(i as u32);
            work.push(Item::Global(i as u32));
        }
    }
    while let Some(item) = work.pop() {
        let (mut full, mut deref, mut fs) = (Vec::new(), Vec::new(), Vec::new());
        match item {
            Item::Func(f) => {
                let Some(body) = &prog.funcs[f as usize].body else {
                    continue;
                };
                let mut w = |e: &Expr| walk(&mut references, e, false, &mut full, &mut deref, &mut fs);
                for b in &body.blocks {
                    for op in &b.ops {
                        match &op.kind {
                            OpKind::Eval(e) => w(e),
                            OpKind::Init { items, .. } => items.iter().for_each(|(_, x)| w(x)),
                        }
                    }
                    if let Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) = &b.term {
                        w(e);
                    }
                }
            }
            Item::Global(g) => {
                for (_, sym, _) in prog.globals[g as usize].init.iter().flat_map(|i| &i.relocs) {
                    match sym {
                        SymRef::Global(i) => full.push(*i),
                        SymRef::Func(i) => fs.push(*i),
                        SymRef::Str(_) | SymRef::Label(..) => {}
                    }
                }
            }
        }
        for g in full {
            globals.insert(g);
            if used.insert(g) {
                work.push(Item::Global(g));
            }
        }
        for g in deref {
            if used.insert(g) {
                work.push(Item::Global(g));
            }
        }
        for f in fs {
            if funcs.insert(f) {
                work.push(Item::Func(f));
            }
        }
    }
    globals
}

/// Where the addresses of globals go.  Returns the globals whose address escapes (may reach a
/// pointer of unknown origin: stored in memory, passed to a function, returned, in an
/// initialiser...), and the local pointers that hold the address of others: a local assigned
/// `&g` (or `&g.m`, `&g[i]`) and used only to access memory through it or to be assigned again
/// keeps the address to itself.  Holders are keyed by (function, local).
#[allow(clippy::type_complexity)]
fn escapes(
    prog: &Program,
    present: &[bool],
    hosted: bool,
) -> (
    HashSet<u32>,
    HashMap<(u32, u32), Vec<u32>>,
    std::collections::BTreeSet<u32>,
) {
    /// The global whose address `e` is (through casts and pointer arithmetic), if any.
    fn addr_global(e: &Expr) -> Option<u32> {
        let mut q = e;
        while let EK::Cast(x) | EK::PtrAdd(x, ..) = &q.kind {
            q = x;
        }
        match &q.kind {
            EK::Addr(inner) => lv_base(inner),
            _ => None,
        }
    }
    fn lv_base(e: &Expr) -> Option<u32> {
        match &e.kind {
            EK::Global(g) => Some(*g),
            EK::Member(b, _) | EK::BitField(b, ..) => lv_base(b),
            EK::Deref(p) => addr_global(p),
            _ => None,
        }
    }
    struct W<'a> {
        f: u32,
        prog: &'a Program,
        hosted: bool,
        borrowed: &'a mut std::collections::BTreeSet<u32>,
        out: &'a mut HashSet<u32>,
        cand: &'a mut HashMap<(u32, u32), Vec<u32>>,
        dirty: &'a mut HashSet<(u32, u32)>,
    }
    impl W<'_> {
        /// `e` is an lvalue accessed by name.
        fn lv(&mut self, e: &Expr) {
            match &e.kind {
                EK::Global(_) => {}
                EK::Local(l) => {
                    // Its value is read as a value, or its address taken.
                    self.dirty.insert((self.f, *l));
                }
                EK::Member(b, _) | EK::BitField(b, ..) => self.lv(b),
                EK::Deref(ptr) => {
                    let mut q: &Expr = ptr;
                    loop {
                        match &q.kind {
                            EK::PtrAdd(inner, idx, _) => {
                                self.rv(idx);
                                q = inner;
                            }
                            EK::Cast(inner) => q = inner,
                            _ => break,
                        }
                    }
                    match &q.kind {
                        EK::Addr(inner) => self.lv(inner),
                        // An access through a local pointer.
                        EK::Load(l) if matches!(l.kind, EK::Local(_)) => {}
                        _ => self.rv(q),
                    }
                }
                _ => self.rv(e),
            }
        }
        /// `e` is the address of a global going into a local: only its indices are values.
        fn held(&mut self, e: &Expr) {
            match &e.kind {
                EK::Cast(x) => self.held(x),
                EK::PtrAdd(x, idx, _) => {
                    self.rv(idx);
                    self.held(x);
                }
                EK::Addr(inner) => self.lv(inner),
                _ => self.rv(e),
            }
        }
        fn hold(&mut self, l: u32, x: &Expr) {
            match addr_global(x) {
                Some(g) => {
                    self.cand.entry((self.f, l)).or_default().push(g);
                    self.held(x);
                }
                None => self.rv(x),
            }
        }
        fn borrow(&mut self, e: &Expr) {
            if let Some(g) = addr_global(e) {
                self.borrowed.insert(g);
                self.held(e);
            } else {
                self.rv(e);
            }
        }
        fn call(&mut self, callee: &Expr, args: &[Expr], discarded: bool) {
            // A direct call to the hosted library does not publish its
            // pointer arguments. memcpy, memmove and memset do return their
            // destination, which may escape via the result (#219).
            // (Only of a function the program does not define: one it defines publishes
            // what it is given whatever its body does with it, so nothing here is read
            // from a body that a call read as the library's would not run.)
            if self.hosted
                && args.len() == 3
                && let EK::Addr(target) = &callee.kind
                && let EK::Func(id) = target.kind
                && let f = &self.prog.funcs[id as usize]
                && !f.is_static
                && f.body.is_none()
                && f.ty.proto
                && !f.ty.variadic
                && f.ty.params.len() == 3
                && matches!(&*f.name, "memcpy" | "memmove" | "memset" | "memcmp")
            {
                for (i, a) in args.iter().enumerate() {
                    let borrowed = match i {
                        0 => discarded || &*f.name == "memcmp",
                        1 => &*f.name != "memset",
                        _ => false,
                    };
                    if borrowed && self.prog.is_ptr(a.ty) {
                        self.borrow(a);
                    } else {
                        self.rv(a);
                    }
                }
                return;
            }
            self.rv(callee);
            args.iter().for_each(|x| self.rv(x));
        }
        fn rv(&mut self, e: &Expr) {
            match &e.kind {
                EK::Global(g) => {
                    self.out.insert(*g);
                }
                // Whatever an `asm` statement gets (an lvalue, a value, a memory operand) is
                // out of sight: its objects and pointers escape.
                EK::Asm(a) => a.outputs.iter().chain(&a.inputs).for_each(|o| self.rv(&o.expr)),
                EK::AsmBlock(a) => a.input.iter().for_each(|x| self.rv(x)),
                EK::Load(l) => self.lv(l),
                EK::Local(l) => {
                    self.dirty.insert((self.f, *l));
                }
                EK::Const(_)
                | EK::FConst(_)
                | EK::EntryReg(_)
                | EK::LabelAddr(_)
                | EK::Str(_)
                | EK::Func(_)
                | EK::Prev
                | EK::VlaLive(_)
                | EK::ScopeEnd(_)
                | EK::RoundEnd(_) => {}
                EK::Alloca(n, ..) => self.rv(n),
                EK::Assign(a, b) => match a.kind {
                    EK::Local(l) => self.hold(l, b),
                    _ => {
                        self.lv(a);
                        self.rv(b);
                    }
                },
                EK::AssignOp(a, b, _) => {
                    if !matches!(a.kind, EK::Local(_)) {
                        self.lv(a);
                    }
                    self.rv(b);
                }
                EK::Deref(a)
                | EK::Member(a, _)
                | EK::BitField(a, ..)
                | EK::Bits(a, ..)
                | EK::Addr(a)
                | EK::Cast(a)
                | EK::Neg(a)
                | EK::BitNot(a)
                | EK::VaStart(a)
                | EK::VaArg(a)
                | EK::LogNot(a) => self.rv(a),
                EK::Bin(BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le, a, b)
                    if self.prog.is_ptr(a.ty) && self.prog.is_ptr(b.ty) =>
                {
                    self.borrow(a);
                    self.borrow(b);
                }
                EK::Bin(_, a, b)
                | EK::PtrAdd(a, b, _)
                | EK::PtrDiff(a, b, _)
                | EK::LogAnd(a, b)
                | EK::LogOr(a, b)
                | EK::Comma(a, b) => {
                    self.rv(a);
                    self.rv(b);
                }
                EK::Cond(a, b, c) => {
                    self.rv(a);
                    self.rv(b);
                    self.rv(c);
                }
                EK::Compound { items, .. } => items.iter().for_each(|(_, x)| self.rv(x)),
                EK::Call(f, args) => self.call(f, args, false),
            }
        }
    }
    let mut out = HashSet::new();
    let mut borrowed = std::collections::BTreeSet::new();
    let mut cand: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
    let mut dirty = HashSet::new();
    // An address in the initialiser of an object that can be read escapes; the addresses in an
    // object nothing reads go nowhere.
    for g in readable_globals(prog, present) {
        for (_, sym, _) in prog.globals[g as usize].init.iter().flat_map(|i| &i.relocs) {
            if let SymRef::Global(i) = sym {
                out.insert(*i);
            }
        }
    }
    for (fid, f) in prog.funcs.iter().enumerate() {
        let Some(body) = &f.body else { continue };
        let mut w = W {
            f: fid as u32,
            prog,
            hosted: hosted && !prog.rust.contains_key(&(fid as u32)),
            borrowed: &mut borrowed,
            out: &mut out,
            cand: &mut cand,
            dirty: &mut dirty,
        };
        for b in &body.blocks {
            for op in &b.ops {
                match &op.kind {
                    OpKind::Eval(Expr {
                        kind: EK::Call(f, args),
                        ..
                    }) => w.call(f, args, true),
                    OpKind::Eval(e) => w.rv(e),
                    OpKind::Init { var, items, .. } => match &items[..] {
                        [(0, x)] => w.hold(*var, x),
                        _ => items.iter().for_each(|(_, x)| w.rv(x)),
                    },
                }
            }
            match &b.term {
                Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => w.rv(e),
                _ => {}
            }
        }
    }
    let mut holders = HashMap::new();
    for (k, gs) in cand {
        if dirty.contains(&k) {
            out.extend(gs);
        } else {
            holders.insert(k, gs);
        }
    }
    // Maintain the stricter original set for range invariants and for
    // keeping statics unchanged across a library write. Only the test
    // for access through an unknown pointer can use the weaker property.
    borrowed.retain(|g| {
        let gl = &prog.globals[*g as usize];
        gl.is_static && gl.defined && !out.contains(g)
    });
    out.extend(&borrowed);
    (out, holders, borrowed)
}

/// Globals that the program writes by name only, always with the same integer constant: global
/// -> that constant.  (A global also written otherwise is absent.)
fn single_constant_stores(prog: &Program) -> HashMap<u32, u64> {
    fn walk(e: &Expr, seen: &mut HashMap<u32, Option<u64>>) {
        let mut note = |g: u32, v: Option<u64>| {
            let e = seen.entry(g).or_insert(v);
            if *e != v {
                *e = None;
            }
        };
        match &e.kind {
            EK::Assign(a, b) => {
                if let EK::Global(g) = a.kind {
                    let mut r: &Expr = b;
                    while let EK::Cast(x) = &r.kind {
                        r = x;
                    }
                    note(
                        g,
                        if let EK::Const(c) = r.kind {
                            Some(c & 0xff)
                        } else {
                            None
                        },
                    );
                }
            }
            EK::AssignOp(a, ..) => {
                if let EK::Global(g) = a.kind {
                    note(g, None);
                }
            }
            _ => {}
        }
        for x in subexprs(e) {
            walk(x, seen);
        }
    }
    let mut seen: HashMap<u32, Option<u64>> = HashMap::new();
    for f in &prog.funcs {
        let Some(body) = &f.body else { continue };
        for b in &body.blocks {
            for op in &b.ops {
                match &op.kind {
                    OpKind::Eval(e) => walk(e, &mut seen),
                    OpKind::Init { items, .. } => items.iter().for_each(|(_, x)| walk(x, &mut seen)),
                }
            }
            if let Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) = &b.term {
                walk(e, &mut seen);
            }
        }
    }
    seen.into_iter().filter_map(|(g, v)| Some((g, v?))).collect()
}

/// The direct operands of an expression.
fn subexprs(e: &Expr) -> Vec<&Expr> {
    match &e.kind {
        EK::Const(_)
        | EK::FConst(_)
        | EK::EntryReg(_)
        | EK::LabelAddr(_)
        | EK::Str(_)
        | EK::Local(_)
        | EK::Global(_)
        | EK::Func(_)
        | EK::Prev
        | EK::VlaLive(_)
        | EK::ScopeEnd(_)
        | EK::RoundEnd(_) => vec![],
        EK::Alloca(a, ..) => vec![a],
        EK::Deref(a)
        | EK::Member(a, _)
        | EK::BitField(a, ..)
        | EK::Bits(a, ..)
        | EK::Addr(a)
        | EK::Load(a)
        | EK::Cast(a)
        | EK::Neg(a)
        | EK::BitNot(a)
        | EK::VaStart(a)
        | EK::VaArg(a)
        | EK::LogNot(a) => vec![a],
        EK::Bin(_, a, b)
        | EK::PtrAdd(a, b, _)
        | EK::PtrDiff(a, b, _)
        | EK::LogAnd(a, b)
        | EK::LogOr(a, b)
        | EK::Comma(a, b)
        | EK::Assign(a, b)
        | EK::AssignOp(a, b, _) => vec![a, b],
        EK::Cond(a, b, c) => vec![a, b, c],
        EK::Compound { items, .. } => items.iter().map(|(_, x)| x).collect(),
        EK::Call(f, args) => std::iter::once(&**f).chain(args.iter()).collect(),
        EK::Asm(a) => a.outputs.iter().chain(&a.inputs).map(|o| &o.expr).collect(),
        EK::AsmBlock(a) => a.input.iter().collect(),
    }
}

/// Least and greatest value of integer type `t`.
fn type_range(p: &Program, t: TypeId) -> Option<(i128, i128)> {
    let bits = match p.ty(p.unqual(t)) {
        Type::Int { size, .. } => *size as u32 * 8,
        Type::Bool => return Some((0, 1)),
        _ => return None,
    };
    Some(if p.is_signed(t) {
        (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
    } else {
        (0, (1i128 << bits) - 1)
    })
}

/// The values an expression of integer type can take, as far as its form says.
fn expr_range(p: &Program, e: &Expr) -> Option<(i128, i128)> {
    let full = type_range(p, e.ty)?;
    let fits = |r: (i128, i128)| r.0 >= full.0 && r.1 <= full.1;
    let r = match &e.kind {
        EK::Const(c) => {
            let bits = p.bits(e.ty) as u32;
            let v = if bits >= 64 {
                *c as i64 as i128
            } else {
                (*c & ((1u64 << bits) - 1)) as i128
            };
            let v = if p.is_signed(e.ty) && bits < 128 && v >= 1i128 << (bits - 1) {
                v - (1i128 << bits)
            } else {
                v
            };
            (v, v)
        }
        EK::Cast(x) => expr_range(p, x).filter(|&r| fits(r)).unwrap_or(full),
        // A signed sentinel such as -1 in an otherwise bounded index.
        // The final fits check also excludes negation of the minimum.
        EK::Neg(x) if p.is_signed(e.ty) => {
            let (lo, hi) = expr_range(p, x)?;
            (-hi, -lo)
        }
        EK::Bin(BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le, ..) | EK::LogAnd(..) | EK::LogOr(..) | EK::LogNot(_) => {
            (0, 1)
        }
        EK::Cond(_, a, b) => match (expr_range(p, a), expr_range(p, b)) {
            (Some(x), Some(y)) => (x.0.min(y.0), x.1.max(y.1)),
            _ => full,
        },
        _ => full,
    };
    Some(if fits(r) { r } else { full })
}

/// Is `v`, the new value of a read-modify-write, the old value shifted right (`x >>= n`)?  The
/// result lies between 0 and the old value, so a range that holds the old value and 0 also
/// holds the new one (and converting it back to the object's type keeps it).  The old value may
/// be converted before the shift, but only to a type that holds every value of its own.
fn shifted_right(p: &Program, v: &Expr) -> bool {
    let v = match &v.kind {
        EK::Cast(x) => x,
        _ => v,
    };
    let EK::Bin(BinOp::Shr, x, _) = &v.kind else {
        return false;
    };
    let mut x: &Expr = x;
    while let EK::Cast(inner) = &x.kind {
        match (type_range(p, inner.ty), type_range(p, x.ty)) {
            (Some(a), Some(b)) if b.0 <= a.0 && a.1 <= b.1 => x = inner,
            _ => return false,
        }
    }
    matches!(x.kind, EK::Prev)
}

/// In `array[i].field = value; index = i;`, a defined execution of
/// the first store bounds the value of the second (#230). Only use
/// consecutive operations in the same block, a fixed array and the
/// unchanged value of a non-volatile integer parameter. Conversions
/// on the subscript must preserve the parameter's entire range.
fn stored_index_range(p: &Program, f: &Func, prev: &Op, rhs: &Expr) -> Option<(i128, i128)> {
    let EK::Load(local) = &rhs.kind else { return None };
    let EK::Local(i) = local.kind else { return None };
    if i as usize >= f.nparams || p.is_volatile(local.ty) || p.unqual(local.ty) != p.unqual(rhs.ty) {
        return None;
    }
    let (lo, hi) = type_range(p, local.ty)?;
    let OpKind::Eval(op) = &prev.kind else { return None };
    let EK::Assign(lhs, value) = &op.kind else { return None };
    if !plain_arg(p, value) {
        return None;
    }
    let mut lv = &**lhs;
    while let EK::Member(base, _) = &lv.kind {
        lv = base;
    }
    let EK::Deref(ptr) = &lv.kind else { return None };
    let EK::PtrAdd(base, idx, stride) = &ptr.kind else {
        return None;
    };
    let EK::Addr(arr) = &base.kind else { return None };
    let Type::Array(elem, Some(n)) = *p.ty(p.unqual(arr.ty)) else {
        return None;
    };
    let EK::Global(g) = arr.kind else { return None };
    if p.unqual(arr.ty) != p.unqual(p.globals[g as usize].ty) || n == 0 || *stride == 0 || *stride != p.size_of(elem)? {
        return None;
    }
    let mut idx = &**idx;
    while let EK::Cast(x) = &idx.kind {
        let (a, b) = type_range(p, idx.ty)?;
        if a > lo || b < hi {
            return None;
        }
        idx = x;
    }
    let EK::Load(subscript) = &idx.kind else { return None };
    matches!(subscript.kind, EK::Local(j) if j == i).then_some((0, hi.min(i128::from(n - 1))))
}

/// Statics that only stores by name write (their address does not escape and no local pointer
/// holds it), with the range of values those stores and the initial value span: at the entry
/// of every function the object holds a value in that range.  Compilers rely on it (clang
/// tracks the values stored to an internal global, then for instance computes a signed
/// remainder of a static that is never negative as an unsigned one).
fn static_ranges(
    prog: &Program,
    escaping: &HashSet<u32>,
    holders: &HashMap<(u32, u32), Vec<u32>>,
) -> HashMap<u32, (i128, i128)> {
    fn walk(p: &Program, e: &Expr, prev: Option<(&Func, &Op)>, seen: &mut HashMap<u32, Option<(i128, i128)>>) {
        let mut note = |g: u32, r: Option<(i128, i128)>| {
            let e = seen.entry(g).or_insert(r);
            *e = match (*e, r) {
                (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
                _ => None,
            };
        };
        match &e.kind {
            EK::Assign(a, b) => {
                if let EK::Global(g) = a.kind {
                    let range = prev.and_then(|(f, op)| stored_index_range(p, f, op, b));
                    note(g, range.or_else(|| expr_range(p, b)));
                }
            }
            EK::AssignOp(a, b, _) => {
                if let EK::Global(g) = a.kind {
                    note(g, shifted_right(p, b).then_some((0, 0)));
                }
            }
            _ => {}
        }
        for x in subexprs(e) {
            walk(p, x, None, seen);
        }
    }
    let held: HashSet<u32> = holders.values().flatten().copied().collect();
    let mut seen: HashMap<u32, Option<(i128, i128)>> = HashMap::new();
    for (fid, f) in prog.funcs.iter().enumerate() {
        let Some(body) = &f.body else { continue };
        let c = !prog.rust.contains_key(&(fid as u32));
        for b in &body.blocks {
            let mut prev = None;
            for op in &b.ops {
                match &op.kind {
                    OpKind::Eval(e) => walk(prog, e, prev, &mut seen),
                    OpKind::Init { items, .. } => items.iter().for_each(|(_, x)| walk(prog, x, None, &mut seen)),
                }
                prev = c.then_some((f, op));
            }
            if let Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) = &b.term {
                walk(prog, e, None, &mut seen);
            }
        }
    }
    let mut out = HashMap::new();
    for (i, g) in prog.globals.iter().enumerate() {
        let gi = i as u32;
        if !g.is_static || !g.defined || g.is_volatile || escaping.contains(&gi) || held.contains(&gi) {
            continue;
        }
        let Some(full) = type_range(prog, g.ty) else { continue };
        let Some(size) = prog.size_of(g.ty).filter(|&s| (1..=8).contains(&s)) else {
            continue;
        };
        // The initial value, little-endian, sign-extended for a signed type.
        let mut bytes = g.init.as_ref().map(|i| i.bytes.clone()).unwrap_or_default();
        if g.init.as_ref().is_some_and(|i| !i.relocs.is_empty()) {
            continue;
        }
        bytes.resize(size as usize, 0);
        let raw = bytes.iter().rev().fold(0u128, |v, &b| v << 8 | b as u128) as i128;
        let bits = size * 8;
        let init = if prog.is_signed(g.ty) && raw >= 1i128 << (bits - 1) {
            raw - (1i128 << bits)
        } else {
            raw
        };
        let r = match seen.get(&gi) {
            None => (init, init),
            Some(None) => continue,
            Some(Some(r)) => (r.0.min(init), r.1.max(init)),
        };
        if r != full {
            out.insert(gi, r);
        }
    }
    out
}

/// A local pointer that may hold addresses of sealed objects: (function, local).
type Holder = Option<(u32, u32)>;

/// The local pointer an access path dereferences, if its pointer is one: `l->m`, `l[i]`.
/// The alignment the address `ptr` computes is sure to have where it is the address of a
/// member of a structure aligned below that member's type (`packed`), an element of such a
/// member array, or within one (`s->v[i]` for an array `v` of a packed structure): the
/// alignment of the structure, or of the member's offset in it if lower.  None where `ptr`
/// is not formed so (then the type it points to gives the alignment).  GCC and clang make
/// such an access through bytes, or as an unaligned one where the core has them: the
/// expression, not its pointer type, tells them it may be misaligned, and so the source
/// promises nothing more of it.  (A pointer to the member kept in a variable, or converted
/// by a cast to another type, is an ordinary pointer of its type: an access through it
/// promises the type's alignment, C11 6.3.2.3p7.)
fn packed_bound(p: &Program, ptr: &Expr) -> Option<u32> {
    match &ptr.kind {
        EK::PtrAdd(b, _, scale) => packed_bound(p, b).map(|a| a.min(1 << scale.trailing_zeros().min(16))),
        EK::Cast(x) if x.ty == ptr.ty => packed_bound(p, x),
        EK::Addr(lv) => place_bound(p, lv),
        _ => None,
    }
}

/// The alignment the place of lvalue `lv` is sure to have, where its own type's alignment
/// may say more than its container's (see `packed_bound`).
fn place_bound(p: &Program, lv: &Expr) -> Option<u32> {
    match &lv.kind {
        EK::Member(c, off) => {
            let outer = p.align_of(c.ty).min(place_bound(p, c).unwrap_or(u32::MAX)).max(1);
            let at = if *off == 0 {
                outer
            } else {
                outer.min(1 << off.trailing_zeros().min(16))
            };
            (at < p.align_of(lv.ty)).then_some(at).or_else(|| place_bound(p, c))
        }
        EK::Deref(ptr) => packed_bound(p, ptr),
        _ => None,
    }
}

fn root_local(ptr: &Expr) -> Option<u32> {
    let mut q = ptr;
    while let EK::Cast(x) | EK::PtrAdd(x, ..) = &q.kind {
        q = x;
    }
    match &q.kind {
        EK::Load(l) => match l.kind {
            EK::Local(i) => Some(i),
            _ => None,
        },
        _ => None,
    }
}

/// Uses of globals other than access by name: reads only, or also writes when `writes`.
fn globals_used(prog: &Program, writes: bool) -> HashSet<u32> {
    fn lv(e: &Expr, out: &mut HashSet<u32>, w: bool) {
        // `e` is an lvalue accessed by name: only read, or (unless `w`) also written.
        match &e.kind {
            EK::Global(_) => {}
            EK::Member(b, _) | EK::BitField(b, ..) => lv(b, out, w),
            EK::Deref(ptr) => {
                // Element of an array: `*(&array + index)`.
                let mut q: &Expr = ptr;
                loop {
                    match &q.kind {
                        EK::PtrAdd(inner, idx, _) => {
                            rv(idx, out, w);
                            q = inner;
                        }
                        EK::Cast(inner) => q = inner,
                        _ => break,
                    }
                }
                match &q.kind {
                    EK::Addr(inner) => lv(inner, out, w),
                    _ => rv(q, out, w),
                }
            }
            _ => rv(e, out, w),
        }
    }
    fn rv(e: &Expr, out: &mut HashSet<u32>, w: bool) {
        match &e.kind {
            EK::Global(g) => {
                out.insert(*g);
            }
            EK::Load(l) => lv(l, out, w),
            EK::Const(_)
            | EK::FConst(_)
            | EK::EntryReg(_)
            | EK::LabelAddr(_)
            | EK::Str(_)
            | EK::Local(_)
            | EK::Func(_)
            | EK::Prev
            | EK::VlaLive(_)
            | EK::ScopeEnd(_)
            | EK::RoundEnd(_) => {}
            EK::Deref(a)
            | EK::Member(a, _)
            | EK::BitField(a, ..)
            | EK::Bits(a, ..)
            | EK::Addr(a)
            | EK::Cast(a)
            | EK::Neg(a)
            | EK::BitNot(a)
            | EK::VaStart(a)
            | EK::VaArg(a)
            | EK::Alloca(a, ..)
            | EK::LogNot(a) => rv(a, out, w),
            EK::Bin(_, a, b)
            | EK::PtrAdd(a, b, _)
            | EK::PtrDiff(a, b, _)
            | EK::LogAnd(a, b)
            | EK::LogOr(a, b)
            | EK::Comma(a, b) => {
                rv(a, out, w);
                rv(b, out, w);
            }
            EK::Assign(a, b) | EK::AssignOp(a, b, _) => {
                if w {
                    rv(a, out, w);
                } else {
                    lv(a, out, w);
                }
                rv(b, out, w);
            }
            EK::Cond(a, b, c) => {
                rv(a, out, w);
                rv(b, out, w);
                rv(c, out, w);
            }
            EK::Compound { items, .. } => items.iter().for_each(|(_, x)| rv(x, out, w)),
            EK::Call(f, args) => {
                rv(f, out, w);
                args.iter().for_each(|x| rv(x, out, w));
            }
            EK::Asm(a) => a.outputs.iter().chain(&a.inputs).for_each(|o| rv(&o.expr, out, w)),
            EK::AsmBlock(a) => a.input.iter().for_each(|x| rv(x, out, w)),
        }
    }
    let mut out = HashSet::new();
    for g in &prog.globals {
        if let Some(init) = &g.init {
            for (_, sym, _) in &init.relocs {
                if let SymRef::Global(i) = sym {
                    out.insert(*i);
                }
            }
        }
    }
    for f in &prog.funcs {
        let Some(body) = &f.body else { continue };
        for b in &body.blocks {
            for op in &b.ops {
                match &op.kind {
                    OpKind::Eval(e) => rv(e, &mut out, writes),
                    OpKind::Init { items, .. } => items.iter().for_each(|(_, x)| rv(x, &mut out, writes)),
                }
            }
            match &b.term {
                Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => rv(e, &mut out, writes),
                _ => {}
            }
        }
    }
    out
}

/// An access of `n` bytes at `a` through a pointer of unknown origin, and an object of `size`
/// bytes at `base` that the source accesses by name: an access lies within one object, so the
/// source has defined behaviour only if the access lies inside the object or entirely outside
/// it, and only outside if the object is sealed (no pointer to it can exist).  With `model`,
/// the condition is the compilers' reading rather than the standard's (see `apart_from_named`)
/// and is recorded as such (`Some(true)`: as GCC's own rule, see `CExec::in_gcc_units`).
fn inside_or_apart(ctx: &mut Ctx, a: T, n: u32, base: T, size: u32, sealed: bool, model: Option<bool>) -> R<()> {
    if n <= 1 && !sealed {
        return Ok(());
    }
    let d1 = ctx.tm.sub(a, base);
    let s1 = ctx.tm.konst(32, size as u64);
    let in1 = ctx.tm.ult(d1, s1);
    let d2 = ctx.tm.sub(base, a);
    let s2 = ctx.tm.konst(32, n as u64);
    let in2 = ctx.tm.ult(d2, s2);
    let any = ctx.tm.or(in1, in2);
    let mut ok = ctx.tm.not(any);
    if !sealed && size >= n {
        let room = ctx.tm.konst(32, (size - n) as u64);
        let inside = ctx.tm.ule(d1, room);
        ok = ctx.tm.or(ok, inside);
    }
    match model {
        Some(true) => return ctx.assume_model_backed(ok),
        Some(false) => return ctx.assume_model(ok),
        None => {}
    }
    if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
        ctx.ub.push(ok);
    }
    Ok(())
}

/// Record that a store of `size` bytes at `addr` misses every read-only range.
/// A store overlaps `[lo, hi)` when `addr - (lo - size + 1) < hi - lo + size - 1`
/// in unsigned address arithmetic.
fn exclude_read_only(ctx: &mut Ctx, addr: T, size: u32, mut ranges: &[(u32, u32)]) {
    while let Some((&(lo, hi), rest)) = ranges.split_first() {
        ranges = rest;
        let mut span = (hi - lo) as u64 + size as u64 - 1;
        let c = (lo as u64).wrapping_neg().wrapping_add(size as u64 - 1) & 0xffff_ffff;
        let off = ctx.tm.add_const(addr, c);
        // Hundreds of frozen objects can give the same pattern of exclusions
        // at every byte of an initialization loop (#74). For equal lengths at
        // a stride of 2^k, test the outer span and the low k bits of the offset.
        // This preserves every gap. When the store is wide enough to make the
        // exclusions touch or overlap, the outer span suffices.
        let mut part = None;
        if let Some(&(next, _)) = rest.first()
            && let Some(step) = next.checked_sub(lo)
            && step.is_power_of_two()
            && step > 1
            && ctx.tm.width(addr) == 32
        {
            let mut last = lo;
            let mut count = 0;
            for &(a, b) in rest {
                if a.checked_sub(last) != Some(step) || b - a != hi - lo {
                    break;
                }
                last = a;
                count += 1;
            }
            let total = span + (last - lo) as u64;
            if count >= 2 && total <= u32::MAX as u64 {
                if span < step as u64 {
                    let bits = step.trailing_zeros() as u8;
                    let low = ctx.tm.extract(addr, 0, bits);
                    let offset = ctx.tm.add_const(low, c);
                    let length = ctx.tm.konst(bits, span);
                    part = Some(ctx.tm.ult(offset, length));
                }
                span = total;
                ranges = &rest[count..];
            }
        }
        let k = ctx.tm.konst(32, span);
        let mut inside = ctx.tm.ult(off, k);
        if let Some(test) = part {
            inside = ctx.tm.and(inside, test);
        }
        let ok = ctx.tm.not(inside);
        if ctx.tm.as_const(ok).is_none() {
            // Ctx::prove_lazily must evaluate the low-bit test too. Only a
            // single interval admits the fast address-plus-constant check.
            let form = (part.is_none() && ctx.tm.width(addr) == 32 && span <= 0xffff_ffff).then_some((addr, c, span));
            ctx.mark_lazy(ok, form);
            if !ctx.ub.contains(&ok) {
                ctx.ub.push(ok);
            }
        }
    }
}

/// Addresses given to frozen objects the binary has no symbol for (the compiler folded every use).
const FROZEN_BASE: u32 = 0xf7f0_0000;

/// Addresses inside named objects, where the literal search cannot take a
/// copy. Store inclusive ends so an object reaching the last address cannot
/// wrap around or exclude that byte.
struct NamedObjectRanges(Box<[(u32, u32)]>);

impl NamedObjectRanges {
    fn new(image: &Image) -> Self {
        // Labels the compiler makes up for literals (`.L.str.12`, for example)
        // do not name objects of the program.
        let mut ranges: Vec<_> = image
            .symbols
            .iter()
            .filter(|s| s.kind == SymKind::Object && s.size != 0 && !s.name.starts_with(".L"))
            .map(|s| (s.addr, s.addr.saturating_add(s.size - 1)))
            .collect();
        ranges.sort_unstable();
        // A nested object or a shorter alias cannot hide the outer object.
        ranges.dedup_by(|next, prev| {
            if next.0 > prev.1.saturating_add(1) {
                return false;
            }
            prev.1 = prev.1.max(next.1);
            true
        });
        Self(ranges.into_boxed_slice())
    }

    fn contains(&self, a: u32) -> bool {
        let i = self.0.partition_point(|&(_, end)| end < a);
        self.0.get(i).is_some_and(|&(start, _)| start <= a)
    }
}

/// Search read-only segments in image order. For a long series of searches,
/// index possible ends of literals by the two bytes before the terminator.
/// Every candidate still has to match the full literal and pass `accept`.
struct LiteralSearch<'a> {
    image: &'a Image,
    scans: usize,
    // (Segment index, one past the terminator), or None for a full bucket.
    ends: Vec<Option<Vec<(usize, usize)>>>,
}

impl<'a> LiteralSearch<'a> {
    fn new(image: &'a Image) -> Self {
        Self {
            image,
            scans: 0,
            ends: Vec::new(),
        }
    }

    // Fold the two bytes into a little under 1024 buckets. Keep at most
    // 256 positions per bucket (under 4 MiB of positions on a 64-bit host).
    const BUCKETS: usize = 1021;
    const LIMIT: usize = 256;

    fn bucket(a: u8, b: u8) -> usize {
        u16::from_be_bytes([a, b]) as usize % Self::BUCKETS
    }

    fn index(&mut self) {
        self.ends = vec![Some(Vec::new()); Self::BUCKETS];
        for (k, seg) in self.image.segments.iter().enumerate() {
            if seg.writable {
                continue;
            }
            for (i, &[a, b, c]) in seg.data.array_windows().enumerate() {
                if c != 0 {
                    continue;
                }
                let slot = &mut self.ends[Self::bucket(a, b)];
                if let Some(ends) = slot {
                    if ends.len() == Self::LIMIT {
                        // Never rely on a partial list, e.g. in a run of zeroes.
                        *slot = None;
                    } else {
                        ends.push((k, i + 3));
                    }
                }
            }
        }
    }

    fn find(&mut self, lit: &[u8], mut accept: impl FnMut(u32) -> bool) -> Option<u32> {
        if lit.is_empty() {
            return None;
        }
        let mut check = |seg: &crate::image::Segment, off: usize, bytes: &[u8]| {
            // Avoid a variable-length comparison at every byte of a direct scan.
            if bytes[0] != lit[0] || bytes != lit {
                return None;
            }
            let addr = seg.addr + off as u32;
            accept(addr).then_some(addr)
        };
        if let [.., a, b, 0] = *lit {
            self.scans += 1;
            // A handful of lookups need no index.
            if self.scans == 8 {
                self.index();
            }
            if let Some(Some(ends)) = self.ends.get(Self::bucket(a, b)) {
                return ends.iter().find_map(|&(k, end)| {
                    let off = end.checked_sub(lit.len())?;
                    let seg = &self.image.segments[k];
                    check(seg, off, &seg.data[off..end])
                });
            }
        }
        self.image.segments.iter().filter(|seg| !seg.writable).find_map(|seg| {
            seg.data
                .windows(lit.len())
                .enumerate()
                .find_map(|(off, w)| check(seg, off, w))
        })
    }
}

/// Do the bytes at `at` make a copy of string literal `lit` (its bytes, terminator included,
/// in a read-only segment) that may be the program's: none of them in `foreign` (see
/// `Image::foreign_ranges`).  A copy inside another program's image linked in as a blob holds
/// the same bytes by coincidence of the two sources, and is no object of this program: the
/// program's literal is in storage of its own translation units (C11 6.4.5p6: an array of
/// static storage duration the implementation makes for the literal; the linker merges such
/// arrays only with each other), and a pointer to the blob's copy may point where the program
/// is not even allowed to read (an application's pointer into the kernel's flash).
pub(crate) fn holds_literal(image: &Image, foreign: &[(u32, u32)], at: u32, lit: &[u8]) -> bool {
    let end = at as u64 + lit.len() as u64;
    // A literal denotes an object, even when the image also maps
    // bytes at address zero. Its one-past pointer must not wrap.
    at != 0
        && end <= u64::from(u32::MAX)
        && image.read_const(at, lit.len() as u32) == Some(lit)
        && !(foreign.iter()).any(|&(s, e)| (s as u64) < end && (at as u64) < e as u64)
}

/// The code (address, size) of each source function whose address is its own.
/// Count source bindings, including declarations, separately from symbol
/// aliases. For aliases at a unique binding, use the size `Image::func_at`
/// would choose, in symbol-table order.
fn unique_code(image: &Image, func_addr: &[Option<u32>]) -> Vec<Option<(u32, u32)>> {
    let mut bindings: HashMap<u32, (usize, Option<&crate::image::Symbol>)> = HashMap::new();
    for &a in func_addr.iter().flatten() {
        bindings.entry(a).or_default().0 += 1;
    }
    for s in &image.symbols {
        if s.kind == SymKind::Func
            && let Some((1, chosen)) = bindings.get_mut(&s.addr)
        {
            *chosen = Some(chosen.map_or(s, |first| Image::preferred_func(first, std::iter::once(s))));
        }
    }
    func_addr
        .iter()
        .map(|&a| {
            let a = a?;
            let (1, sym) = bindings[&a] else { return None };
            Some((a, sym.map_or(0, |s| s.size)))
        })
        .collect()
}

/// The source functions whose bodies name a string literal, by the literal's bytes; and
/// those that name each literal of the source, by the literal.
#[allow(clippy::type_complexity)]
fn literal_users(prog: &Program) -> (HashMap<&[u8], Vec<usize>>, HashMap<u32, Vec<usize>>) {
    fn walk(e: &Expr, out: &mut Vec<u32>) {
        if let EK::Str(s) = e.kind {
            out.push(s);
        }
        for x in e.children() {
            walk(x, out);
        }
    }
    let mut users: HashMap<&[u8], Vec<usize>> = HashMap::new();
    let mut owners: HashMap<u32, Vec<usize>> = HashMap::new();
    for (k, f) in prog.funcs.iter().enumerate() {
        let Some(body) = f.body.as_ref() else { continue };
        let mut strs = Vec::new();
        for e in body.exprs() {
            walk(e, &mut strs);
        }
        strs.sort_unstable();
        strs.dedup();
        for s in strs {
            let v = users.entry(&prog.strings[s as usize][..]).or_default();
            if v.last() != Some(&k) {
                v.push(k);
            }
            owners.entry(s).or_default().push(k);
        }
    }
    (users, owners)
}

/// One side of a comparison of two addresses, as `CExec::by_layout` reads it.
enum Pointed<'c> {
    /// An address of the image.
    At(u32),
    /// Byte `off` of an object of `size` bytes that the image gives no address, whose
    /// address is the symbol `base` to the source (`off == size`: the address one past
    /// it): a string literal's array with the bytes `lit`, or an object that stands alone
    /// (`alone`, see `CExec::stands_alone`), or neither.
    In {
        base: T,
        off: u32,
        size: u32,
        lit: Option<&'c [u8]>,
        alone: bool,
    },
}

/// What C says of two addresses compared for equality: see `CExec::by_layout`.
enum Layout {
    /// They differ in every layout.
    Apart,
    /// Equal or not is the implementation's choice, which the image does not show: what
    /// the result is left to.
    Open(String),
    /// Two addresses of an object file that the link may make equal or not: what decides.
    Link(String),
}

/// Addresses for functions the source only declares. Index just those names, since
/// the image can contain many more functions than this program refers to.
fn declared_functions<'a>(prog: &'a Program, image: &Image) -> HashMap<&'a str, Option<u32>> {
    let mut declared: HashMap<_, _> = prog
        .funcs
        .iter()
        .filter(|f| f.body.is_none())
        .map(|f| (&*f.name, None))
        .collect();
    if declared.is_empty() {
        return declared;
    }
    // An undefined symbol of an object file has an address only if it is unique.
    let mut seen = HashSet::new();
    for (&addr, name) in &image.externals {
        if let Some(slot) = declared.get_mut(name.as_str()) {
            *slot = seen.insert(name).then_some(addr & !1);
        }
    }
    // Image::func takes the first exact function symbol in table order, even a local
    // one, in preference to any external of that name.
    for s in image.symbols.iter().rev() {
        if s.kind == SymKind::Func
            && let Some(slot) = declared.get_mut(s.name.as_str())
        {
            *slot = Some(s.addr);
        }
    }
    declared
}

impl<'a> CEnv<'a> {
    /// `holds_literal` with this environment's foreign ranges.
    pub(crate) fn holds_literal(&self, image: &Image, at: u32, lit: &[u8]) -> bool {
        holds_literal(image, &self.foreign, at, lit)
    }

    pub fn new(prog: &'a Program, image: &Image) -> CEnv<'a> {
        Self::build(prog, image, crate::timing::mark)
    }

    /// A library check or report builds its own environment. Keep this
    /// time in the enclosing phase, since even a mark on a worker thread
    /// would restart the phase timer for the whole run (#267).
    pub(crate) fn nested(prog: &'a Program, image: &Image) -> CEnv<'a> {
        Self::build(prog, image, |_| {})
    }

    fn build(prog: &'a Program, image: &Image, mark: fn(&str)) -> CEnv<'a> {
        mark("environment: start");
        let binding = bind_symbols(prog, image);
        mark("environment: bind symbols");
        let mut func_addr = Vec::new();
        let mut addr_to_func = HashMap::new();
        let mut ext_funcs = HashMap::new();
        let declared = declared_functions(prog, image);
        for (i, f) in prog.funcs.iter().enumerate() {
            let a = if f.body.is_some() {
                binding.funcs[i]
            } else {
                let a = declared[&*f.name];
                if let Some(a) = a {
                    ext_funcs.insert(a | 1, i as u32);
                }
                a
            };
            if let Some(a) = a
                && f.body.is_some()
            {
                addr_to_func.insert(a, i as u32);
            }
            func_addr.push(a);
        }
        drop(declared);
        let mut targets: Vec<(u32, u32)> = addr_to_func.iter().map(|(a, f)| (*a, *f)).collect();
        targets.sort_unstable();
        let mut ghost_funcs = HashMap::new();
        if image.relocatable {
            for (i, f) in prog.funcs.iter().enumerate() {
                let named = |s: &crate::image::Symbol| s.name == *f.name || strip_unique(&s.name, true) == &*f.name;
                if f.body.is_some()
                    && func_addr[i].is_none()
                    && !binding.ambiguous.iter().any(|(j, _)| *j as usize == i)
                    && !image.symbols.iter().any(named)
                {
                    let a = GHOST_FUNCS.start + 16 * ghost_funcs.len() as u32;
                    if GHOST_FUNCS.contains(&a) {
                        ghost_funcs.insert(i as u32, a);
                        addr_to_func.insert(a, i as u32);
                    }
                }
            }
        }
        mark("environment: functions");
        let global_addr = binding.globals;
        // Where each string literal lives.  A literal an initialised object points to is where
        // the binary's copy of that object points, provided the source's bytes are there.  Any
        // other literal is where the code of the functions that use it forms its address, if
        // that singles out one copy of its bytes; failing that, it is looked up by content,
        // outside the named objects (an object may hold the same bytes without being the
        // literal).  The comparison of pointer values later accepts any read-only copy of the
        // same bytes (equal literals may be one object or several, C11 6.4.5p7, and the
        // linker merges them), so the choice among copies is immaterial, but for two things.
        // A copy is never taken in bytes that are no object of the program
        // (`holds_literal`: another program's image linked in as a blob, which may hold the
        // same bytes, #116), and the comparison accepts no copy there either.  And a copy
        // is not taken inside another literal's copy unless the two end together (the
        // shorter is the longer's tail, as the linker merges strings).  Inside, the address
        // would hold two literals that differ after the shorter one's terminator
        // (`"\x09\x5e\xa7\xb3"` at the start of a longer literal with the same first bytes,
        // KeepKey's `zx_isZxApproveLiquid`), and a pointer there could only be compared as the
        // longer.  (So the longer literals are placed first.)
        let foreign = image.foreign_ranges();
        let mut str_addr: Vec<Option<u32>> = vec![None; prog.strings.len()];
        let mut data_notes: Vec<String> = Vec::new();
        let mut data_note_objects = Vec::new();
        for (i, g) in prog.globals.iter().enumerate() {
            let (Some(addr), Some(init), true) = (global_addr[i], &g.init, g.defined) else {
                continue;
            };
            for (off, target, add) in &init.relocs {
                let SymRef::Str(sid) = target else { continue };
                let lit = &prog.strings[*sid as usize];
                let Some(ptr) = image.read(addr.wrapping_add(*off), 4) else {
                    continue;
                };
                let at = u32::from_le_bytes([ptr[0], ptr[1], ptr[2], ptr[3]]).wrapping_sub(*add as u32);
                if holds_literal(image, &foreign, at, lit) {
                    str_addr[*sid as usize] = Some(at);
                } else {
                    data_note_objects.push(i);
                    data_notes.push(format!(
                        "{}: the pointer at offset {off} does not point to the string literal \"{}\"",
                        g.name,
                        lit.escape_ascii().to_string().trim_end_matches("\\x00")
                    ));
                }
            }
        }
        let named_objects = std::cell::LazyCell::new(|| NamedObjectRanges::new(image));
        // (The same literal occurs once per translation unit that includes its header.)
        let mut placed: HashMap<&[u8], Option<u32>> = HashMap::new();
        // The copies taken so far, by start: their ends.
        let mut spans: std::collections::BTreeMap<u32, Vec<u32>> = std::collections::BTreeMap::new();
        for (i, a) in str_addr.iter().enumerate() {
            if let Some(a) = *a {
                spans
                    .entry(a)
                    .or_default()
                    .push(a.saturating_add(prog.strings[i].len() as u32));
            }
        }
        let longest = prog.strings.iter().map(|s| s.len()).max().unwrap_or(0) as u32;
        let mut order: Vec<usize> = (0..prog.strings.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(prog.strings[i].len()));
        let (users, owners) = literal_users(prog);
        // The literals of the source with the same bytes as each, where there are several.
        let mut alike: HashMap<&[u8], Vec<usize>> = HashMap::new();
        for (i, lit) in prog.strings.iter().enumerate() {
            alike.entry(&lit[..]).or_default().push(i);
        }
        alike.retain(|_, v| v.len() > 1);
        // Both literals and split objects need the code at unique bindings.
        // Build the index only once either needs a bound function's code.
        let unique = std::cell::OnceCell::new();
        let code_for = |k: usize| {
            func_addr.get(k).copied().flatten()?;
            unique.get_or_init(|| unique_code(image, &func_addr))[k]
        };
        // The constant addresses each function's code forms (`constant_accesses`), for the
        // functions bound to code no other source function is bound to (identical code
        // folding: whose literals those are is not known); computed when first needed.
        let mut formed: HashMap<usize, Vec<u32>> = HashMap::new();
        let mut search = LiteralSearch::new(image);
        for i in order {
            let lit = &prog.strings[i];
            if str_addr[i].is_some() || lit.is_empty() {
                continue;
            }
            if let Some(a) = placed.get(&lit[..]) {
                str_addr[i] = *a;
                continue;
            }
            let n = lit.len() as u32;
            // [a, a + n) overlaps no copy taken but one that ends with it.
            let apart = |a: u32| {
                let end = a.saturating_add(n);
                (spans.range(a.saturating_sub(longest)..end))
                    .all(|(&s, ends)| ends.iter().all(|&e| e <= a || s >= end || e == end))
            };
            let fits = |a: u32| holds_literal(image, &foreign, a, lit) && !named_objects.contains(a) && apart(a);
            // Is the copy at `a` one of its own: not the tail of a longer literal's copy?
            let own = |a: u32| !(spans.range(a.saturating_sub(longest)..a)).any(|(_, ends)| ends.contains(&(a + n)));
            // The copies the code of the functions that use the literal forms the address of.
            // Only a choice among copies the comparison accepts anyway (see above): what the
            // binary's code does is evidence of where its literal is, never a reason to accept
            // a copy.
            let mut copies = |ks: &[usize]| {
                let mut hits: Vec<u32> = Vec::new();
                for &k in ks {
                    let Some((fa, len)) = code_for(k) else { continue };
                    let consts = formed.entry(k).or_insert_with(|| {
                        let (seen, passed, made) = constant_accesses(image, fa & !1, len);
                        let mut v: Vec<u32> = seen.into_iter().chain(passed).chain(made).collect();
                        v.sort_unstable();
                        v.dedup();
                        v
                    });
                    hits.extend(consts.iter().copied().filter(|&a| fits(a)));
                }
                hits.sort_unstable();
                hits.dedup();
                // Of several, the one that is not the tail of a longer literal's copy: code
                // that compares `"abc" + 1` with `"bc"` forms the address of both, and the
                // first is the longer literal's.
                if hits.len() > 1 {
                    let mut alone = hits.iter().copied().filter(|&a| own(a));
                    if let (Some(a), None) = (alone.next(), alone.next()) {
                        hits = vec![a];
                    }
                }
                hits
            };
            let hits = copies(users.get(&lit[..]).map_or(&[][..], |v| &v[..]));
            // Literals with the same bytes may be one array or several (C11 6.4.5p7), and
            // a program can tell which (`p == q`).  Where the functions that name two of
            // them each form the address of one copy, and not of the same, the image has
            // them apart: each is where its own functions have it.  (Otherwise one copy is
            // as good as another for all of them, as before.)
            let mut several: Vec<(usize, u32)> = Vec::new();
            for &j in alike.get(&lit[..]).map_or(&[][..], |v| &v[..]) {
                if str_addr[j].is_none()
                    && let [a] = copies(owners.get(&(j as u32)).map_or(&[][..], |v| &v[..]))[..]
                {
                    several.push((j, a));
                }
            }
            if !several.iter().any(|x| x.1 != several[0].1) {
                several.clear();
            }
            // (The copy for those of them that no function of their own places.)
            let any = match hits[..] {
                [a] => Some(a),
                // By its bytes: a copy of its own, before one that is the tail of a longer
                // literal's (an image that holds "a tail" and "tail" apart has them apart).
                _ => {
                    let mut tail = None;
                    let found = search.find(lit, |a| {
                        if !fits(a) {
                            return false;
                        }
                        if own(a) {
                            return true;
                        }
                        tail.get_or_insert(a);
                        false
                    });
                    found.or(tail)
                }
            };
            for &(j, a) in &several {
                str_addr[j] = Some(a);
                spans.entry(a).or_default().push(a + n);
            }
            if str_addr[i].is_none() {
                str_addr[i] = any;
            }
            if let Some(a) = any {
                spans.entry(a).or_default().push(a + n);
            }
            placed.insert(&lit[..], any);
        }
        // Release the placement indices before analysing globals and calls.
        drop((search, formed, alike, users, owners, placed, spans, named_objects));
        mark("environment: string literals");
        let mut global_addr = global_addr;
        // An object whose symbol is smaller than the source's object is stored in a
        // representation of the compiler's own (LLVM shrinks a static that only ever holds its
        // initial value and one other constant to a flag): its bytes cannot be compared.
        // For a one-byte object the flag has the object's size; it shows by its initial value
        // (the flag starts clear) or by the stores (one constant, which the flag cannot hold).
        let present: Vec<bool> = func_addr.iter().map(Option::is_some).collect();
        let hosted_said = hosted_said(prog, image);
        let hosted = hosted_said != Some(false);
        let (escaping, holders, borrowed_statics) = escapes(prog, &present, hosted);
        // Where nothing says whether the program is hosted: the statics of which the other
        // reading knows something else (whether their address goes anywhere, which locals
        // hold it), and the functions that name one (see `CEnv::hosted_funcs`).
        let hosted_funcs = if hosted_said.is_none() {
            let other = escapes(prog, &present, !hosted);
            let held = |h: &HashMap<(u32, u32), Vec<u32>>| h.values().flatten().copied().collect::<HashSet<u32>>();
            let mut differ: HashSet<u32> = escaping.symmetric_difference(&other.0).copied().collect();
            differ.extend(held(&holders).symmetric_difference(&held(&other.1)));
            differ.extend(borrowed_statics.symmetric_difference(&other.2));
            for (k, gs) in holders.iter().chain(&other.1) {
                if holders.get(k) != other.1.get(k) {
                    differ.extend(gs);
                }
            }
            fn names(e: &Expr, of: &HashSet<u32>) -> bool {
                matches!(e.kind, EK::Global(g) if of.contains(&g)) || e.children().into_iter().any(|c| names(c, of))
            }
            if differ.is_empty() {
                Vec::new()
            } else {
                (prog.funcs.iter())
                    .map(|f| f.body.as_ref().is_some_and(|b| b.exprs().any(|e| names(e, &differ))))
                    .collect()
            }
        } else {
            Vec::new()
        };
        let flag_stores = single_constant_stores(prog);
        let mut smallest = HashMap::new();
        for s in &image.symbols {
            if s.kind == SymKind::Object && s.size != 0 {
                let size = smallest.entry(s.addr).or_insert(s.size);
                *size = (*size).min(s.size);
            }
        }
        for (i, g) in prog.globals.iter().enumerate() {
            let Some(a) = global_addr[i] else { continue };
            let Some(size) = prog.size_of(g.ty) else { continue };
            let smaller = smallest.get(&a).is_some_and(|&n| n < size);
            // A linker-script boundary declared as an extern word can share
            // its address with a one-byte object at the start of a section.
            // That object's size says nothing about the boundary. Require
            // the named label itself, and keep the check for actual objects.
            let marker = smaller
                && !g.defined
                && !g.is_static
                && image
                    .symbols
                    .iter()
                    .any(|s| s.addr == a && s.global && s.name == *g.name && s.kind == SymKind::Other && s.size == 0)
                && !image
                    .symbols
                    .iter()
                    .any(|s| s.addr == a && s.name == *g.name && s.kind == SymKind::Object);
            let init = g.init.as_ref().and_then(|i| i.bytes.first().copied()).unwrap_or(0);
            let byte_flag = g.is_static
                && size == 1
                && !g.is_volatile
                && !escaping.contains(&(i as u32))
                && ((init != 0 && image.read(a, 1) == Some(&[0][..]))
                    || flag_stores.get(&(i as u32)).is_some_and(|&c| c > 1 && c != init as u64));
            if (smaller && !marker) || byte_flag {
                global_addr[i] = None;
            }
        }
        drop(smallest);
        let touched = touched_globals(prog);
        let frozen_ids: Vec<usize> = (0..prog.globals.len())
            .filter(|&i| {
                let g = &prog.globals[i];
                g.is_static && g.defined && !g.is_volatile && !touched.contains(&(i as u32))
            })
            .collect();
        // Match Image::object without scanning the symbol table for
        // every unplaced constant, including those from shared headers.
        let objects: HashSet<&str> = image
            .symbols
            .iter()
            .filter(|s| s.kind != SymKind::Func)
            .map(|s| s.name.as_str())
            .collect();
        // A frozen object without a symbol gets an address of its own: nothing but its contents matters.
        let mut next = FROZEN_BASE;
        for &i in &frozen_ids {
            if global_addr[i].is_none() && !objects.contains(&*prog.globals[i].name) {
                global_addr[i] = Some(next);
                next += prog.size_of(prog.globals[i].ty).unwrap_or(4).next_multiple_of(16) + 16;
            }
        }
        // So does a constant the binary does not contain although its address is taken (the
        // compiler folded every use, and the pointers to it with them): its contents cannot
        // change, and a pointer to it that reaches a comparison is reported as unsupported.
        let mut frozen_ids = frozen_ids;
        for (i, g) in prog.globals.iter().enumerate() {
            if g.is_const && g.defined && !g.is_volatile && global_addr[i].is_none() && !objects.contains(&*g.name) {
                global_addr[i] = Some(next);
                next += prog.size_of(g.ty).unwrap_or(4).next_multiple_of(16) + 16;
                if !frozen_ids.contains(&i) {
                    frozen_ids.push(i);
                }
            }
        }
        drop(objects);
        // A symbol can name the object directly or with a compiler-made
        // prefix or suffix (`name.N`, `function.name`).
        // For ordinary C identifiers these are exactly the components
        // between dots. A source name containing dots can span several
        // components, so retain the full boundary check for it.
        let parts = std::cell::OnceCell::<HashSet<&str>>::new();
        let may_name = |name: &str| {
            if !name.contains('.') {
                return parts
                    .get_or_init(|| image.symbols.iter().flat_map(|s| s.name.split('.')).collect())
                    .contains(name);
            }
            let middle = format!(".{name}.");
            image.symbols.iter().any(|s| {
                s.name == name
                    || s.name.strip_prefix(name).is_some_and(|r| r.starts_with('.'))
                    || s.name.strip_suffix(name).is_some_and(|r| r.ends_with('.'))
                    || s.name.contains(&middle)
            })
        };
        // In a linked image, only the statics nothing can observe (see `write_only_statics`):
        // other units' code is there too, and a static of the unit may be missing from the
        // symbols (discarded local symbols) while it is still present.  Its stores are not
        // compared either way, and that is sound only because nothing can read the object.
        // Should the binary contain it after all (unnamed), its stores to it are stores the
        // source does not make and are reported as a difference, as is a store anywhere else:
        // only the source's stores go to the object's private place.
        // (That needs the image to keep the local symbols of its units: an image without them,
        // `-Wl,-x` or stripped, may hold such an object without any symbol for it, and its
        // stores would be reported as differences that are none.  The objects are left
        // unlocated there, as before.)
        let write_only = write_only_statics(prog);
        let local_symbols = image.relocatable || !image.owners.is_empty();
        let ghosts: HashSet<u32> = (0..prog.globals.len())
            .filter(|&i| {
                let g = &prog.globals[i];
                (image.relocatable || (local_symbols && write_only.contains(&(i as u32))))
                    && g.is_static
                    && g.defined
                    && !g.is_volatile
                    && !g.is_const
                    && global_addr[i].is_none()
                    && prog.size_of(g.ty).is_some_and(|s| s > 0 && s <= 4096)
                    && !may_name(&g.name)
            })
            .map(|i| i as u32)
            .collect();
        drop(parts);
        // (In the order of the addresses, not of a hash map: each range becomes terms and a
        // precondition of every function, built in this order.)
        let mut ranges: Vec<(u32, u8, bool, i128, i128)> = static_ranges(prog, &escaping, &holders)
            .into_iter()
            .filter_map(|(g, (lo, hi))| {
                let gl = &prog.globals[g as usize];
                Some((
                    global_addr[g as usize]?,
                    prog.size_of(gl.ty)? as u8,
                    prog.is_signed(gl.ty),
                    lo,
                    hi,
                ))
            })
            .collect();
        ranges.sort_unstable();
        let sealed: HashMap<u32, (u32, u32)> = (0..prog.globals.len())
            .filter_map(|i| {
                let g = &prog.globals[i];
                let size = prog.size_of(g.ty).filter(|&s| s > 0)?;
                (g.is_static && g.defined && !escaping.contains(&(i as u32)))
                    .then_some((i as u32, (global_addr[i]?, size)))
            })
            .collect();
        let unobservable: HashSet<u32> = ghosts.intersection(&write_only).copied().collect();
        let (split, split_unsure) = split_globals(prog, image, &global_addr, code_for);
        drop(unique);
        // A guard supplied by a linker script or a relocatable object's
        // synthetic extern slot need not designate a separate word. Nor
        // does a word-sized alias inside a larger object.
        let guard_word = image
            .object("__stack_chk_guard")
            .filter(|s| {
                s.kind == SymKind::Object
                    && s.global
                    && s.size == 4
                    && image.segment_at(s.addr).is_some_and(|seg| seg.writable)
                    && image.read(s.addr, 4).is_some()
                    && !image.symbols.iter().any(|other| {
                        other.kind == SymKind::Object
                            && other.size > 4
                            && other.addr < s.addr.saturating_add(4)
                            && s.addr < other.addr.saturating_add(other.size)
                    })
            })
            .map(|s| s.addr);
        let definitions: HashSet<&str> = prog
            .funcs
            .iter()
            .filter(|f| f.body.is_some())
            .map(|f| &*f.name)
            .collect();
        let mut env = CEnv {
            prog,
            guard_word,
            ghosts,
            unobservable,
            sealed,
            borrowed_statics,
            holders,
            ranges,
            split,
            split_unsure,
            global_addr,
            func_addr,
            str_addr,
            foreign,
            rom: Vec::new(),
            rom_ranges: Vec::new(),
            rom_cover: Vec::new(),
            no_store: Vec::new(),
            ro_segments: Vec::new(),
            rw_segments: Vec::new(),
            addr_to_func,
            ext_funcs,
            targets,
            frozen: Vec::new(),
            proof_rom: None,
            ambiguous: binding.ambiguous,
            shared_callbacks: Default::default(),
            ghost_funcs,
            null_funcs: (prog.funcs.iter().enumerate())
                .filter(|(_, f)| !f.is_static && image.weak_null.iter().any(|n| **n == *f.name))
                .map(|(i, _)| i as u32)
                .collect(),
            null_globals: (prog.globals.iter().enumerate())
                .filter(|(_, g)| !g.is_static && image.weak_null.iter().any(|n| **n == *g.name))
                .map(|(i, _)| i as u32)
                .collect(),
            link: image.link_pieces(),
            copies: HashMap::new(),
            one_name: HashMap::new(),
            several: Vec::new(),
            data_notes,
            data_note_objects,
            callable: Vec::new(),
            library: Vec::new(),
            callers: Default::default(),
            clones: HashMap::new(),
            alias_of: Vec::new(),
            canon: HashMap::new(),
            borrowed: Vec::new(),
            borrowed_guessed: Vec::new(),
            borrowed_through: Vec::new(),
            borrowed_bodies: Vec::new(),
            borrowed_by_reading: Default::default(),
            nonzero_result: Vec::new(),
            result_range: Vec::new(),
            writes_nothing: Vec::new(),
            writes_through: Vec::new(),
            writes_by_reading: Default::default(),
            written_params: Vec::new(),
            replaceable: Vec::new(),
            register_use: Vec::new(),
            same_code: Vec::new(),
            follow_code: false,
            veneers: HashMap::new(),
            library_proved: Vec::new(),
            library_differs: Vec::new(),
            plain_own: PlainOwn::default(),
            hosted,
            hosted_known: hosted_said.is_some(),
            hosted_funcs,
            lib_code: (image.symbols.iter())
                .filter(|s| {
                    s.kind == crate::image::SymKind::Func
                        && !image.externals.contains_key(&s.addr)
                        && image.segment_at(s.addr & !1).is_some_and(|g| g.exec)
                        && !definitions.contains(s.name.as_str())
                })
                .map(|s| s.name.clone())
                .collect(),
            lib_unresolved: (image.externals.values())
                .filter(|n| {
                    image
                        .func(n)
                        .is_none_or(|s| !image.segment_at(s.addr & !1).is_some_and(|g| g.exec))
                })
                .cloned()
                .collect(),
            unlinked_as_library: false,
            unlinked_builtins: false,
            library_inputs: false,
            c11: C11::Exact,
            trial_allocations: false,
            trial_calloc: None,
            allocation_alignment: false,
            rust_zip_copies: false,
            aliasing: effective_aliasing(prog, Aliasing::default()),
            keeps: Default::default(),
            dividers: Default::default(),
            refutes: Default::default(),
            asm_target: asm::asm_target(image),
            profile: image.profile,
        };
        drop(definitions);
        // An object cverif placed itself whose contents cannot be built (it points to something
        // without an address) is not located after all: its contents would otherwise be
        // arbitrary memory that nothing flags.
        loop {
            let lost: Vec<usize> = frozen_ids
                .iter()
                .copied()
                .filter(|&i| {
                    env.global_addr[i].is_some_and(|a| NO_BINARY_ADDRESS.contains(&a))
                        && env.init_bytes(i as u32).is_none()
                })
                .collect();
            if lost.is_empty() {
                break;
            }
            for i in lost {
                env.global_addr[i] = None;
            }
        }
        for &i in &frozen_ids {
            if let (Some(addr), Some(bytes)) = (env.global_addr[i], env.init_bytes(i as u32)) {
                env.rom.push((addr, bytes.clone()));
                env.frozen.push((addr, bytes));
            }
        }
        for (i, s) in prog.strings.iter().enumerate() {
            if let Some(a) = env.str_addr[i] {
                env.rom.push((a, s.to_vec()));
            }
        }
        for (i, g) in prog.globals.iter().enumerate() {
            if !g.is_const || !g.defined {
                continue;
            }
            let Some(addr) = env.global_addr[i] else { continue };
            if let Some(bytes) = env.init_bytes(i as u32) {
                env.rom.push((addr, bytes));
            }
        }
        env.ro_segments = (image.segments.iter())
            .filter(|s| !s.writable)
            .map(|s| (s.addr, s.addr + s.data.len() as u32))
            .collect();
        env.rw_segments = (image.segments.iter())
            .filter(|s| s.writable)
            .map(|s| (s.addr, s.addr + s.data.len() as u32))
            .collect();
        env.merge_rom_ranges();
        mark("environment: constants");
        env
    }

    fn merge_rom_ranges(&mut self) {
        let mut ranges: Vec<(u32, u32)> = self
            .rom
            .iter()
            .filter(|(_, b)| !b.is_empty())
            .map(|(a, b)| (*a, a + b.len() as u32))
            .collect();
        ranges.sort_unstable();
        let mut cover: Vec<(u64, u64)> = (self.rom.iter())
            .filter(|(_, b)| !b.is_empty())
            .map(|(a, b)| (*a as u64, *a as u64 + b.len() as u64))
            .collect();
        cover.sort_unstable();
        self.rom_cover.clear();
        for (lo, hi) in cover {
            match self.rom_cover.last_mut() {
                Some(last) if lo <= last.1 => last.1 = last.1.max(hi),
                _ => self.rom_cover.push((lo, hi)),
            }
        }
        self.rom_ranges.clear();
        // (A gap that a writable segment meets may hold an object the program stores to: an
        // object file with a section per object can place a small one between two constants.)
        let rw = self.rw_segments.clone();
        let writable = |lo: u32, hi: u32| rw.iter().any(|&(a, b)| a < hi && lo < b);
        for (lo, hi) in ranges {
            match self.rom_ranges.last_mut() {
                // Alignment gaps between constants are not objects either: merge across small gaps.
                Some(last) if lo <= last.1 + 8 && !writable(last.1, lo) => last.1 = last.1.max(hi),
                _ => self.rom_ranges.push((lo, hi)),
            }
        }
        self.no_store.clear();
        // Nothing the program may store to lives in memory the image marks read-only: what is
        // there is code, objects defined `const`, string literals and the compiler's own
        // constants.  (Taken as a whole where that is a handful of ranges; an object file
        // with a section per function has too many to state for every store.)
        let mut ro = self.ro_segments.clone();
        ro.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::new();
        for (lo, hi) in ro {
            match merged.last_mut() {
                Some(last) if lo <= last.1 + 64 => last.1 = last.1.max(hi),
                _ => merged.push((lo, hi)),
            }
        }
        if merged.len() <= 4 {
            // (The gaps closed may hold writable sections, of objects the program stores to:
            // they are cut out again.)
            for &(a, b) in &rw {
                merged = (merged.into_iter())
                    .flat_map(|(lo, hi)| {
                        if a >= hi || b <= lo {
                            return vec![(lo, hi)];
                        }
                        [(lo, a), (b, hi)].into_iter().filter(|r| r.0 < r.1).collect()
                    })
                    .collect();
            }
            // (Constants the source has and the image does not are placed outside it.)
            let outside: Vec<(u32, u32)> = (self.rom_ranges.iter().copied())
                .filter(|r| !merged.iter().any(|s| r.0 >= s.0 && r.1 <= s.1))
                .collect();
            self.no_store = merged;
            self.no_store.extend(outside);
            self.declared_const_ranges();
            return;
        }
        for i in 0..self.rom_ranges.len() {
            let (lo, hi) = self.rom_ranges[i];
            let seg = self.ro_segments.iter().find(|s| lo >= s.0 && hi <= s.1);
            let r = seg.map_or((lo, hi), |&s| s);
            if !self.no_store.contains(&r) {
                self.no_store.push(r);
            }
        }
        self.declared_const_ranges();
    }

    /// Objects the source only declares `const` (defined in a unit not given) are no more
    /// modifiable than those it defines: a store into one is undefined (C11 6.7.3p6), and a
    /// declaration whose type is not the definition's (a `const` the definition lacks) is
    /// undefined too (6.2.7p2).  Where the symbol table places one wholly in a read-only
    /// segment of the image (a piece with no object the program may modify, see above),
    /// that segment is excluded as for a constant the source defines.  Without this, a
    /// store through a pointer could land on the constant on the source side while the
    /// binary reads the image's bytes there (#66).  Anywhere else (in a writable segment, or
    /// outside the image: the storage an unlinked object's undefined symbol is given, see
    /// `Image::with_extern_objects`) the object's own bytes are excluded, the size its
    /// declared type gives: only they are known not to be modified.  Without that, a store
    /// through a pointer the source makes after its reads of a table defined elsewhere could
    /// land in the table, so that a binary that reads the table after its stores (as it
    /// may: the table cannot change) was reported to differ.  (Not `volatile` ones: the
    /// image may change those under the program, and they are cut out of read-only memory
    /// anyway.  Not one of unknown size, `extern const char t[];`: its extent is unknown.)
    fn declared_const_ranges(&mut self) {
        let rw = self.rw_segments.clone();
        let writable = |lo: u32, hi: u32| rw.iter().any(|&(a, b)| a < hi && lo < b);
        let prog = self.prog;
        for (i, g) in prog.globals.iter().enumerate() {
            if !g.is_const || g.is_volatile || g.defined {
                continue;
            }
            let (Some(addr), Some(size)) = (self.global_addr[i], prog.size_of(g.ty)) else {
                continue;
            };
            let Some(hi) = addr.checked_add(size).filter(|_| size > 0) else {
                continue;
            };
            let r = match self.ro_segments.iter().find(|s| addr >= s.0 && hi <= s.1) {
                Some(&r) if !writable(r.0, r.1) => r,
                _ => (addr, hi),
            };
            if self.no_store.iter().any(|&(lo, up)| lo <= r.0 && r.1 <= up) {
                continue;
            }
            self.no_store.push(r);
        }
    }

    /// Place (or displace, or with `None` remove) source function `fid`, whatever the symbol
    /// table says: discovery decides by proof which code a function is.
    pub fn set_func(&mut self, fid: u32, addr: Option<u32>) {
        if let Some(old) = self.func_addr[fid as usize].take() {
            if self.addr_to_func.get(&old) == Some(&fid) {
                self.addr_to_func.remove(&old);
            }
            self.targets.retain(|t| t.1 != fid);
        }
        self.ambiguous.retain(|a| a.0 != fid);
        self.shared_callbacks.remove(&fid);
        if let Some(a) = addr {
            self.bind_func(fid, a);
        }
    }

    /// Place object `gid` at `addr`, whatever the symbol table says.  String literals its
    /// initialiser points to are then where the image's copy of the object points, as for an
    /// object placed by its symbol.
    pub fn set_global(&mut self, image: &Image, gid: u32, addr: u32) {
        self.proof_rom = None;
        let g = &self.prog.globals[gid as usize];
        let old = self.global_addr[gid as usize].replace(addr);
        let mut was_frozen = false;
        if let Some(old) = old {
            was_frozen = self.frozen.iter().any(|r| r.0 == old);
            self.rom.retain(|r| r.0 != old);
            self.frozen.retain(|r| r.0 != old);
        }
        for (off, target, add) in g.init.iter().flat_map(|i| &i.relocs) {
            let SymRef::Str(sid) = target else { continue };
            let lit = &self.prog.strings[*sid as usize];
            let Some(ptr) = image.read(addr.wrapping_add(*off), 4) else {
                continue;
            };
            let at = u32::from_le_bytes([ptr[0], ptr[1], ptr[2], ptr[3]]).wrapping_sub(*add as u32);
            if self.holds_literal(image, at, lit) && self.str_addr[*sid as usize] != Some(at) {
                self.str_addr[*sid as usize] = Some(at);
                self.rom.push((at, lit.to_vec()));
            }
        }
        if g.defined
            && (g.is_const || was_frozen)
            && let Some(bytes) = self.init_bytes(gid)
        {
            if was_frozen {
                self.frozen.push((addr, bytes.clone()));
            }
            self.rom.push((addr, bytes));
        }
        self.merge_rom_ranges();
    }

    /// Does the image hold the initial value of object `gid` at `at`?  Pointers to string
    /// literals may point to any copy of the literal.
    pub fn matches_at(&self, image: &Image, gid: u32, at: u32) -> bool {
        let g = &self.prog.globals[gid as usize];
        let Some(size) = self.prog.size_of(g.ty) else {
            return false;
        };
        let Some(have) = image.read_const(at, size) else {
            return false;
        };
        let mut want = g.init.as_ref().map(|i| i.bytes.clone()).unwrap_or_default();
        want.resize(size as usize, 0);
        let mut skip = vec![false; size as usize];
        for (off, target, add) in g.init.iter().flat_map(|i| &i.relocs) {
            let o = *off as usize;
            let Some(w) = have.get(o..o + 4) else { return false };
            let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]).wrapping_sub(*add as u32);
            let ok = match target {
                SymRef::Str(s) => {
                    let lit = &self.prog.strings[*s as usize];
                    self.holds_literal(image, w, lit)
                }
                SymRef::Global(i) if self.null_globals.contains(i) => w == 0,
                SymRef::Func(i) if self.null_funcs.contains(i) => w == 0,
                SymRef::Global(i) => self.global_addr[*i as usize] == Some(w),
                SymRef::Func(i) => self.func_addr[*i as usize].map(|a| a | 1) == Some(w),
                // (Somewhere in code: which place is not known, see `SymRef::Label`.)
                SymRef::Label(..) => image.segment_at(w & !1).is_some_and(|s| s.exec),
            };
            if !ok {
                return false;
            }
            skip[o..o + 4].fill(true);
        }
        (0..size as usize).all(|i| skip[i] || want[i] == have[i])
    }

    /// Is `addr` an address this environment invented for an object the binary does not contain?
    pub fn is_synthetic(&self, addr: u32) -> bool {
        NO_BINARY_ADDRESS.contains(&addr)
    }

    /// Record that source function `fid` is the code at `addr`.
    pub fn bind_func(&mut self, fid: u32, addr: u32) {
        self.func_addr[fid as usize] = Some(addr);
        self.addr_to_func.insert(addr, fid);
        self.targets.push((addr, fid));
        self.targets.sort_unstable();
    }

    /// Initial bytes of a defined global with relocations resolved; None if a referenced address is unknown.
    pub fn init_bytes(&self, g: u32) -> Option<Vec<u8>> {
        // (Where a label is in the code is not known: an object holding one has no known
        // contents.)
        self.init_bytes_but_labels(g).filter(|x| x.1.is_empty()).map(|x| x.0)
    }

    /// The initial contents of global `g` but for the words that hold the address of a label
    /// (left 0): those are listed as (offset, function, label).
    #[allow(clippy::type_complexity)]
    pub fn init_bytes_but_labels(&self, g: u32) -> Option<(Vec<u8>, Vec<(u32, u32, std::sync::Arc<str>)>)> {
        self.init_bytes_except(g, None, |_, _, _| false)
    }

    /// The data comparison can check a function relocation separately
    /// when the symbol table doesn't establish its address. Never use
    /// these partial contents or address-only callback facts as the
    /// source's initial memory.
    #[allow(clippy::type_complexity)]
    pub(crate) fn init_bytes_except(
        &self,
        g: u32,
        callbacks: Option<&HashMap<String, u32>>,
        mut skip_func: impl FnMut(u32, u32, i64) -> bool,
    ) -> Option<(Vec<u8>, Vec<(u32, u32, std::sync::Arc<str>)>)> {
        let gl = &self.prog.globals[g as usize];
        let size = self.prog.size_of(gl.ty)? as usize;
        let Some(init) = &gl.init else {
            return Some((vec![0; size], Vec::new()));
        };
        // Longer than the type when a flexible array member is initialised.
        let mut bytes = init.bytes.clone();
        if bytes.len() < size {
            bytes.resize(size, 0);
        }
        let mut labels = Vec::new();
        for (off, sym, add) in &init.relocs {
            let base = match sym {
                SymRef::Label(f, l) => {
                    labels.push((*off, *f, l.clone()));
                    continue;
                }
                // (An undefined weak symbol the link leaves undefined: `null_funcs`.)
                SymRef::Global(i) if self.null_globals.contains(i) => 0,
                SymRef::Func(i) if self.null_funcs.contains(i) => 0,
                SymRef::Global(i) => self.global_addr[*i as usize]?,
                SymRef::Func(i) if skip_func(*off, *i, *add) => {
                    bytes.get(*off as usize..*off as usize + 4)?;
                    continue;
                }
                SymRef::Func(i) => {
                    let fid = *i as usize;
                    if let Some(addr) = self.func_addr[fid].or_else(|| self.ghost_funcs.get(i).copied()) {
                        addr | 1
                    } else {
                        // Only an unresolved external declaration. A missing
                        // definition or a local of this name stays unplaced.
                        let f = &self.prog.funcs[fid];
                        if f.body.is_some() || f.is_static || f.builtin || f.opaque || f.unsupported.is_some() {
                            return None;
                        }
                        *callbacks?.get(&*f.name)?
                    }
                }
                SymRef::Str(i) => self.str_addr[*i as usize]?,
            };
            let v = base.wrapping_add(*add as u32);
            bytes
                .get_mut(*off as usize..*off as usize + 4)?
                .copy_from_slice(&v.to_le_bytes());
        }
        Some((bytes, labels))
    }

    fn rom_read(&self, addr: u32, size: u8) -> Option<u64> {
        for (base, bytes) in &self.rom {
            if addr >= *base && (addr - base) as usize + size as usize <= bytes.len() {
                let o = (addr - base) as usize;
                let mut v = 0u64;
                for i in (0..size as usize).rev() {
                    v = v << 8 | bytes[o + i] as u64;
                }
                return Some(v);
            }
        }
        None
    }

    /// Does any of the `size` bytes at `addr` belong to `rom` (a string literal, an object the
    /// source defines `const`, or a static object the program never writes and whose address
    /// it never takes)?
    fn in_rom(&self, addr: u32, size: u32) -> bool {
        let (lo, hi) = (addr as u64, addr as u64 + size as u64);
        let i = self.rom_cover.partition_point(|r| r.0 < hi);
        i > 0 && self.rom_cover[i - 1].1 > lo
    }

    /// The run of `rom` bytes (`rom_cover`, their union) that `addr` is one of, if any.
    fn rom_span(&self, addr: u32) -> Option<(u64, u64)> {
        let addr = addr as u64;
        let i = self.rom_cover.partition_point(|r| r.0 <= addr);
        (i > 0 && addr < self.rom_cover[i - 1].1).then(|| self.rom_cover[i - 1])
    }

    /// Do the `size` bytes at `addr` lie in [lo, hi) on this path (with the source's
    /// no-undefined-behaviour conditions)?  Bounds of the terms of the address first, the
    /// solver only when they do not settle it.
    fn surely_in(&self, ctx: &mut Ctx, addr: T, size: u8, lo: u64, hi: u64) -> bool {
        let size = size as u64;
        if hi - lo < size {
            return false;
        }
        let (terms, k) = ctx.tm.linear(addr);
        // With non-negative multiples of terms of known bound, the address is in
        // [k, k + their sum] when that does not wrap.
        let mut top = k as u128;
        for &(t, m) in terms.iter() {
            if m > u32::MAX as u64 / 2 {
                top = u128::MAX;
                break;
            }
            top += ctx.tm.ubound(t, 0) as u128 * m as u128;
        }
        if k >= lo && top <= (hi - size) as u128 {
            return true;
        }
        let off = ctx.tm.add_const(addr, lo.wrapping_neg() & 0xffff_ffff);
        let room = ctx.tm.konst(32, hi - lo - size);
        let inside = ctx.tm.ule(off, room);
        ctx.implied(inside)
    }

    /// Value of never-written memory as seen by the C program.
    pub fn initial(&self, ctx: &mut Ctx, addr: T, size: u8, epoch: u32) -> T {
        if let Some(r) = ctx.region(addr) {
            if let Some(v) = ctx.literal_initial(r, addr, size) {
                return v;
            }
            return ctx.tm.load(UNINIT_EPOCH, addr, size);
        }
        let k = ctx.tm.offset(addr);
        if let Some((lo, hi)) = self.rom_span(k as u32) {
            if let Some(a) = ctx.unique_value(addr)
                && let Some(v) = self.rom_read(a as u32, size)
            {
                return ctx.tm.konst(size * 8, v);
            }
            // Memory that never changes reads the same at every epoch: the value before any
            // call stands for it.  That needs the access to lie in that memory on this path,
            // not only the constant part of its address: `src + 4` has the constant 4, and
            // with a constant object at address 0 (a vector table) that falls in it while
            // `src` points anywhere -- reading memory from before a call then ignores what
            // the call may have stored there (a false difference with a binary that reads it
            // again, and a wrong proof of one that kept the old value in a register).
            // Before any call the two readings are the same term.
            if epoch == 0 || self.surely_in(ctx, addr, size, lo, hi) {
                return ctx.input_load(0, addr, size);
            }
        }
        // At a fixed address the image may supply the bytes even though
        // no named source object does (#225). Keep the source load symbolic
        // but check the completed path against those bytes before crediting it.
        if !ctx.symbolic_rom_read
            && ctx.tm.as_const(addr).is_some()
            && self
                .ro_segments
                .iter()
                .any(|&(lo, hi)| u64::from(lo) <= k && k < u64::from(hi))
        {
            ctx.symbolic_rom_read = true;
        }
        ctx.input_load(epoch, addr, size)
    }
}

/// Result of comparing two constant byte strings with `strcmp`/`memcmp`: zero when equal, otherwise
/// a symbol of which only the sign is known.  The symbol is named after the operands so that the
/// machine side, should it make the same library call, obtains the same value.
pub fn compare_result(ctx: &mut Ctx, a: &[u8], b: &[u8]) -> T {
    let zero = ctx.tm.konst(32, 0);
    if a == b {
        return zero;
    }
    let hex = |s: &[u8]| s.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let v = ctx.named_sym(&format!("cmp:{}:{}", hex(a), hex(b)), 32);
    ctx.unspecified.insert(v);
    let sign = if a < b {
        ctx.tm.slt(v, zero)
    } else {
        ctx.tm.slt(zero, v)
    };
    // A fact about the library function, recorded with the path's side conditions.
    if !ctx.ub.contains(&sign) {
        ctx.ub.push(sign);
    }
    v
}

/// The bytes before the first NUL in `s`, as `strcmp` sees them.
pub fn c_str(s: &[u8]) -> Option<&[u8]> {
    s.iter().position(|&b| b == 0).map(|n| &s[..n])
}

/// Locate the first NUL in a short string, only if the preceding bytes
/// are all known to be nonzero. Read the source and machine independently
/// so an append to a different offset is still a difference (#221).
pub(crate) fn known_strlen(ctx: &mut Ctx, ptr: T, mut read: impl FnMut(&mut Ctx, T) -> T) -> Option<u64> {
    for i in 0..MAX_MEM_INLINE {
        let addr = ctx.tm.add_const(ptr, i);
        let byte = read(ctx, addr);
        let nonzero = ctx.tm.nonzero(byte);
        if ctx.tm.as_const(nonzero)? == 0 {
            return Some(i);
        }
    }
    None
}

/// The length the event `ev` names of the string at `s` as it was when the event was made:
/// the value of a call of `strlen(s)`, or the length a call of `strcat(s, literal)` found at
/// its destination (`Event::appends`, see `CExec::literal_append`).
fn length_named(ev: &Event, s: T) -> Option<T> {
    if ev.asm.is_some() || ev.args.first().map(|a| a.0) != Some(s) {
        return None;
    }
    match (ev.name.as_str(), ev.args.len()) {
        ("strlen", 1) => ev.ret.map(|r| r.0),
        ("strcat", 2) => ev.appends.as_ref().map(|a| a.0),
        _ => None,
    }
}

/// Leading zeros of a 64-bit value as a 32-bit count.
fn clz64(ctx: &mut Ctx, v: T) -> T {
    let hi = ctx.tm.extract(v, 32, 32);
    let lo = ctx.tm.extract(v, 0, 32);
    let hz = ctx.tm.nonzero(hi);
    let a = ctx.tm.clz(hi);
    let b = ctx.tm.clz(lo);
    let b = ctx.tm.add_const(b, 32);
    ctx.tm.ite(hz, a, b)
}

/// The operands that stand beside the old value (`EK::Prev`) in the new value of a compound
/// assignment, from left to right.  False if the old value is not reached through
/// conversions, unary and binary operators only (nothing is then evaluated ahead).
/// In the assignment `lv = rv`: the object `rv` reads, where `rv` reads a scalar through a
/// pointer that is itself read from memory (`q->t[i].v`), and finding the object `lv`
/// assigned to calls a function (`f(...)->v`); None otherwise.
///
/// The call may then come between the reads that find the object `rv` reads and the read
/// of it: the compilers read `q->t` before the call, to keep it across the call in a
/// register, and `v` after.  C allows that order (C11 6.5.2.2p10: every evaluation in the
/// caller that is not otherwise sequenced with the call is indeterminately sequenced with
/// the execution of its body, each evaluation on its own; 6.5.16p3: the operands of an
/// assignment are unsequenced, the store comes after both), so the source runs either
/// way (`sym::ORDER_SPLIT`): one of the source's behaviours, as each order of `Ctx::order_point`.
fn split_read<'e>(p: &Program, lv: &Expr, rv: &'e Expr) -> Option<&'e Expr> {
    fn has(e: &Expr, f: &dyn Fn(&Expr) -> bool) -> bool {
        f(e) || e.children().into_iter().any(|c| has(c, f))
    }
    fn through_pointer(e: &Expr) -> bool {
        match &e.kind {
            EK::Deref(ptr) => has(ptr, &|x| matches!(x.kind, EK::Load(_))),
            EK::Member(b, _) => through_pointer(b),
            _ => false,
        }
    }
    let EK::Load(rlv) = &rv.kind else { return None };
    let scalar = |e: &Expr| p.is_scalar(e.ty) && !p.is_volatile(e.ty);
    (scalar(lv)
        && scalar(rlv)
        && !matches!(lv.kind, EK::BitField(..))
        && through_pointer(rlv)
        && has(lv, &|x| matches!(x.kind, EK::Call(..)))
        && !has(rv, &|x| matches!(x.kind, EK::Call(..))))
    .then_some(&**rlv)
}

/// Evaluating `e` does something besides computing a value: it stores (an assignment, an
/// increment), calls a function or reads a volatile object.  Where one of two operands that
/// the language does not sequence does, the order of the two may matter.
fn effectful(p: &Program, e: &Expr) -> bool {
    match &e.kind {
        EK::Assign(..)
        | EK::AssignOp(..)
        | EK::Call(..)
        | EK::VaStart(_)
        | EK::VaArg(_)
        | EK::Alloca(..)
        | EK::Asm(_)
        | EK::AsmBlock(_)
        | EK::Compound { .. } => true,
        EK::Load(lv) => p.is_volatile(lv.ty) || effectful(p, lv),
        // (The usual operands of a subscript or an increment, without collecting them.)
        EK::Deref(a) | EK::Member(a, _) | EK::BitField(a, ..) | EK::Addr(a) | EK::Cast(a) => effectful(p, a),
        EK::Bin(_, a, b) | EK::PtrAdd(a, b, _) => effectful(p, a) || effectful(p, b),
        _ => e.children().into_iter().any(|c| effectful(p, c)),
    }
}

/// What a comma operator sequences before the value of `e` (of `(a, b, c)`: `a, b`; through
/// conversions, and of a comma operator that the value is in turn), in the order C gives
/// them, onto `out`.  The first such operator, if there is one.
fn comma_prefix<'e>(mut e: &'e Expr, out: &mut Vec<&'e Expr>) -> Option<&'e Expr> {
    let mut first = None;
    loop {
        match &e.kind {
            EK::Cast(x) => e = x,
            EK::Comma(a, b) => {
                first = first.or(Some(e));
                out.push(a);
                e = b;
            }
            _ => return first,
        }
    }
}

fn beside_prev<'e>(e: &'e Expr, out: &mut Vec<&'e Expr>) -> bool {
    fn has_prev(e: &Expr) -> bool {
        match &e.kind {
            EK::Prev => true,
            // (The `Prev` in the new value of another `a op= b` inside, `x += (*i)++`, is
            // that one's own.)
            EK::AssignOp(lv, ..) => has_prev(lv),
            _ => e.children().into_iter().any(has_prev),
        }
    }
    match &e.kind {
        EK::Prev => true,
        EK::Bin(_, a, b) => match (has_prev(a), has_prev(b)) {
            (true, false) => {
                let ok = beside_prev(a, out);
                out.push(b);
                ok
            }
            (false, true) => {
                out.push(a);
                beside_prev(b, out)
            }
            _ => false,
        },
        _ => {
            let kids = e.children();
            kids.len() == 1 && beside_prev(kids[0], out)
        }
    }
}

/// Library functions of one `int` whose value a compiler of a hosted program computes itself
/// (GCC and clang treat them as built-in): the value, as both sides of a proof see it.
/// `isdigit` and `isascii` are specified to return "non-zero"; the value here is the one the
/// compilers produce, 1 (see `Ctx::library_values` for a binary that calls the library).
pub fn library_value(ctx: &mut Ctx, name: &str, v: T) -> Option<T> {
    if ctx.tm.width(v) != 32 {
        return None;
    }
    let tm = &mut ctx.tm;
    Some(match name {
        "isdigit" => {
            let d = tm.add_const(v, (-48i64) as u64);
            let ten = tm.konst(32, 10);
            let b = tm.ult(d, ten);
            tm.zext(b, 32)
        }
        "isascii" => {
            let lim = tm.konst(32, 128);
            let b = tm.ult(v, lim);
            tm.zext(b, 32)
        }
        "toascii" => {
            let m = tm.konst(32, 0x7f);
            tm.and(v, m)
        }
        "abs" | "labs" => {
            let z = tm.konst(32, 0);
            let neg = tm.slt(v, z);
            let n = tm.neg(v);
            tm.ite(neg, n, v)
        }
        "ffs" | "ffsl" => {
            let nz = tm.nonzero(v);
            let t = ctz(ctx, v);
            let t1 = ctx.tm.add_const(t, 1);
            let zero = ctx.tm.konst(32, 0);
            ctx.tm.ite(nz, t1, zero)
        }
        _ => return None,
    })
}

/// One plus the index of the lowest set bit, zero for zero, as a 32-bit count.
pub fn ffs(tm: &mut crate::term::Terms, v: T) -> T {
    let nz = tm.nonzero(v);
    let c = tm.ctz(v);
    let c = tm.resize(c, 32, false);
    let c1 = tm.add_const(c, 1);
    let zero = tm.konst(32, 0);
    tm.ite(nz, c1, zero)
}

/// The number of leading bits equal to the sign bit, less the sign bit itself, as a 32-bit
/// count.
pub fn clrsb(tm: &mut crate::term::Terms, v: T) -> T {
    let w = tm.width(v);
    let sign = tm.ashr_c(v, w as u32 - 1);
    let y = tm.xor(v, sign);
    let nz = tm.nonzero(y);
    let lz = tm.clz(y);
    let lz = tm.resize(lz, 32, false);
    let lz1 = tm.add_const(lz, u32::MAX as u64);
    let all = tm.konst(32, w as u64 - 1);
    tm.ite(nz, lz1, all)
}

/// Where `strchr(s, c)` finds `c` in the string `s` (given without its terminator, which is
/// part of what is searched).
pub fn strchr_index(s: &[u8], c: u64) -> Option<usize> {
    let c = c as u8;
    if c == 0 {
        Some(s.len())
    } else {
        s.iter().position(|&b| b == c)
    }
}

/// `memcmp` of one byte, as the compilers expand it: the difference of the two bytes.
pub fn byte_difference(ctx: &mut Ctx, a: T, b: T) -> T {
    let (a, b) = (ctx.tm.zext(a, 32), ctx.tm.zext(b, 32));
    ctx.tm.sub(a, b)
}

/// Trailing zeros (of a non-zero 32- or 64-bit value) as a 32-bit count: the lowest set bit
/// `v & -v` has `width - 1 - ctz` leading zeros.
fn ctz(ctx: &mut Ctx, v: T) -> T {
    let w = ctx.tm.width(v);
    let n = ctx.tm.neg(v);
    let low = ctx.tm.and(v, n);
    let lz = if w == 64 { clz64(ctx, low) } else { ctx.tm.clz(low) };
    let k = ctx.tm.konst(32, w as u64 - 1);
    ctx.tm.sub(k, lz)
}

/// Number of set bits as a 32-bit count.
fn popcount(ctx: &mut Ctx, v: T) -> T {
    let w = ctx.tm.width(v);
    let mut terms = Vec::with_capacity(w as usize);
    for i in 0..w {
        let b = ctx.tm.extract(v, i, 1);
        terms.push((ctx.tm.zext(b, 32), 1u64));
    }
    ctx.tm.mk_sum(32, terms, 0)
}

/// Whether an object of type `outer` may hold an object of type `inner`: the same type, an
/// array or structure with such a member, or a large enough character array or a union,
/// which are routinely reused as storage for anything.
fn may_contain(p: &Program, outer: TypeId, inner: TypeId) -> bool {
    let outer = p.unqual(outer);
    // (A typedef's variant of a type with another alignment is that type, see
    // `Program::aligned_of`.)
    if outer == inner || p.unaligned(outer) == p.unaligned(inner) {
        return true;
    }
    match p.ty(outer) {
        Type::Array(el, _) if matches!(p.ty(p.unqual(*el)), Type::Int { size: 1, .. }) => {
            p.size_of(outer).is_none_or(|n| n >= p.size_of(inner).unwrap_or(0))
        }
        Type::Array(el, _) => may_contain(p, *el, inner),
        Type::Record(r) => {
            // A header's record has a distinct type ID in each translation
            // unit. A pointer in one can still name an object in another.
            if let Type::Record(other) = p.ty(inner)
                && p.records_may_match(*r, *other)
            {
                return true;
            }
            let r = &p.records[*r as usize];
            r.is_union || r.fields.iter().any(|f| may_contain(p, f.ty, inner))
        }
        _ => false,
    }
}

/// The least number of characters `printf` produces for a format: the literal characters
/// plus what each conversion cannot go below.  Anything not understood counts as nothing.
fn printf_min_len(fmt: &[u8]) -> u32 {
    let fmt = &fmt[..fmt.iter().position(|&c| c == 0).unwrap_or(fmt.len())];
    let (mut n, mut i) = (0u32, 0);
    while i < fmt.len() {
        if fmt[i] != b'%' {
            n += 1;
            i += 1;
            continue;
        }
        i += 1;
        while i < fmt.len() && b"-+ #0".contains(&fmt[i]) {
            i += 1;
        }
        let mut width = 0u32;
        while i < fmt.len() && fmt[i].is_ascii_digit() {
            width = width.saturating_mul(10).saturating_add((fmt[i] - b'0') as u32);
            i += 1;
        }
        let mut plain = true;
        if i < fmt.len() && fmt[i] == b'*' {
            i += 1;
        }
        if i < fmt.len() && fmt[i] == b'.' {
            plain = false;
            i += 1;
            while i < fmt.len() && (fmt[i].is_ascii_digit() || fmt[i] == b'*') {
                i += 1;
            }
        }
        while i < fmt.len() && b"hljztL".contains(&fmt[i]) {
            i += 1;
        }
        let least = match fmt.get(i) {
            Some(b'%') => 1,
            Some(b'd' | b'i' | b'u' | b'x' | b'X' | b'o' | b'c') if plain => 1,
            _ => 0,
        };
        n += least.max(width.min(4095));
        i += 1;
    }
    n.min(i32::MAX as u32)
}

/// Does a `printf` format write nothing but the characters it produces?  Every conversion
/// is one of `d i u o x X c s p %` (with flags, width, precision and an integer length
/// modifier), so none writes through its argument (`%n` does: C11 7.21.6.1p8) and none
/// converts a wide character or string (`%lc`, `%ls`, which may fail with `EILSEQ`) or a
/// floating-point value (which a C library may format with memory it allocates).  A format
/// that is cut short, or a conversion of any other kind, is not.
fn printf_writes_output_only(fmt: &[u8]) -> bool {
    let Some(fmt) = c_str(fmt) else { return false };
    let mut i = 0;
    while i < fmt.len() {
        if fmt[i] != b'%' {
            i += 1;
            continue;
        }
        i += 1;
        while i < fmt.len() && b"-+ #0123456789.*".contains(&fmt[i]) {
            i += 1;
        }
        let mut long = false;
        while i < fmt.len() && b"hljzt".contains(&fmt[i]) {
            long |= fmt[i] == b'l';
            i += 1;
        }
        match fmt.get(i) {
            Some(b'c' | b's') if long => return false,
            Some(b'd' | b'i' | b'u' | b'o' | b'x' | b'X' | b'c' | b's' | b'p' | b'%') => i += 1,
            _ => return false,
        }
    }
    true
}

/// What a result that relies on a `sprintf` or `snprintf` into a local writing nothing else
/// says it assumes (see `CExec::string_into_local`).
pub(crate) const PRINTF_INTO_LOCAL: &str = "sprintf and snprintf with a format without %n, wide or floating-point conversions write nothing but their destination, errno included";

/// Typed accesses require natural alignment, including when a Rust
/// slice operation is lowered directly to memory effects.
/// Return false if the address is certainly misaligned.
fn typed_alignment(ctx: &mut Ctx, a: T, align: u32) -> bool {
    if align > 1 && align.is_power_of_two() {
        let low = ctx.tm.extract(a, 0, align.trailing_zeros() as u8);
        let zero = ctx.tm.konst(align.trailing_zeros() as u8, 0);
        let ok = ctx.tm.eq(low, zero);
        if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
            ctx.ub.push(ok);
        }
        return !ctx.tm.is_false(ok);
    }
    true
}

/// A C assignment (C11 6.5.16.1p3) or memcpy requires no partial overlap.
/// Record that the two blocks are identical or disjoint when this depends
/// on the input. Return false if they definitely overlap in part.
fn no_partial_overlap(ctx: &mut Ctx, dst: T, src: T, size: u32) -> bool {
    if dst == src || size == 0 {
        return true;
    }
    let n = ctx.tm.konst(32, size as u64);
    let d1 = ctx.tm.sub(dst, src);
    let d2 = ctx.tm.sub(src, dst);
    let a = ctx.tm.ult(d1, n);
    let b = ctx.tm.ult(d2, n);
    let same = ctx.tm.eq(dst, src);
    let far = ctx.tm.or(a, b);
    let far = ctx.tm.not(far);
    let ok = ctx.tm.or(same, far);
    if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
        ctx.ub.push(ok);
    }
    !ctx.tm.is_false(ok)
}

/// Largest `alloca` block or variable-length array, in bytes: a program that allocates more
/// than its stack can hold has no defined behaviour, and no stack of a microcontroller holds
/// this much.  (The bound also keeps a frame well inside the megabyte below the entry stack
/// pointer that the machine model takes to be the function's own.)
pub const MAX_DYN: u32 = 0x1_0000;

/// Most objects of dynamic size created on one path.
const MAX_DYN_OBJECTS: u32 = 8;

/// Longest memset/memcpy that is modelled as individual memory writes.
pub const MAX_MEM_INLINE: u64 = 1024;

/// The same for a block at a constant address (and from one, for a copy): start-up code
/// clears and copies whole sections, as loops with constant bounds or as calls, and the two
/// are the same stores.
pub const MAX_MEM_FIXED: u64 = 1 << 16;

/// The address `off` bytes after `base`, made directly as the constant it is where `base` is
/// one (`add_const` would make the constant `off` too).
pub(crate) fn const_at(ctx: &mut Ctx, base: T, off: u32) -> T {
    match ctx.tm.as_const(base) {
        Some(c) => {
            let w = ctx.tm.width(base);
            let mask = if w >= 64 { u64::MAX } else { (1u64 << w) - 1 };
            ctx.tm.konst(w, c.wrapping_add(off as u64) & mask)
        }
        None => ctx.tm.add_const(base, off as u64),
    }
}

/// Fill `n` bytes at `dst` with `byte` (an 8-bit term).
pub fn mem_fill(ctx: &mut Ctx, mem: &mut Mem, dst: T, byte: T, n: u32) {
    let b2 = ctx.tm.concat(byte, byte);
    let b4 = ctx.tm.concat(b2, b2);
    let mut off = 0;
    // (A block at a fixed address, as long as `MAX_MEM_FIXED`: its stores made at once,
    // in time linear in its length, #97.)
    if ctx.tm.as_const(dst).is_some() {
        // (In words of eight bytes, at addresses made as the constants they are: one term
        // for each eight bytes.)
        let b8 = ctx.tm.concat(b4, b4);
        let mut writes = Vec::with_capacity(n.div_ceil(8) as usize);
        while off < n {
            let (sz, v) = if n - off >= 8 {
                (8, b8)
            } else if n - off >= 4 {
                (4, b4)
            } else if n - off >= 2 {
                (2, b2)
            } else {
                (1, byte)
            };
            writes.push((const_at(ctx, dst, off), sz, v));
            off += sz as u32;
        }
        ctx.mem_write_consts(mem, &writes);
        return;
    }
    while off < n {
        let (sz, v) = if n - off >= 4 {
            (4, b4)
        } else if n - off >= 2 {
            (2, b2)
        } else {
            (1, byte)
        };
        let a = ctx.tm.add_const(dst, off as u64);
        ctx.mem_write(mem, a, sz, v);
        off += sz as u32;
    }
}

// Original shared byte inputs protected for this call. Reassigning
// a parameter local does not transfer this protection.
#[derive(Clone, Copy, PartialEq)]
enum BorrowedBytes {
    Array(T, u32),
    Slice(T, T),
}

#[derive(Clone, PartialEq)]
struct Frame {
    func: u32,
    borrowed_bytes: Box<[BorrowedBytes]>,
    locals: Vec<T>,
    /// Objects allocated with `alloca` or for variable-length arrays; they die with the frame.
    allocas: Vec<T>,
    /// Live variable-length arrays: (declaration, object).
    vlas: Vec<(u32, T)>,
    /// Base of the variable-argument area of a variadic function.
    va: Option<T>,
    /// The call stack of this activation, as an index into `CExec::cut_chains`, where it is
    /// one of those (see `Site`).
    chain: Option<usize>,
    /// Number of live `restrict` pointers when the activation began.
    restricts: usize,
}

/// A call of the source: the `call`-th call expression (in the order `site_calls` lists them)
/// of operation `op` of block `block` of the calling function, `op` being the number of
/// operations of the block for a call in its terminator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Site {
    pub block: usize,
    pub op: usize,
    pub call: usize,
}

/// Loop cut points inside functions the source follows into (the binary has them inline)
/// are identified as `block | chain << CHAIN_SHIFT`, where `chain` indexes `CExec::cut_chains`.
pub const CHAIN_SHIFT: u32 = 20;

/// Why a path that went round a loop without a cut point a third time was stopped (see
/// `CExec::revisited`).
pub const UNROLLED: &str = "a loop without a cut point gone round again";

/// Why a path that arrived at a loop given a cut point earlier in the same round was stopped
/// (see `CExec::pending_stop`).
pub const PENDING: &str = "a loop whose cut point the round has added";

/// The call stack (index into `CExec::cut_chains`) of cut point `at`: 0 for a point of the
/// outermost function.  (A point inside a block, `point`, has its statement above the block
/// and the call stack.)
pub fn cut_chain(at: usize) -> usize {
    point_parts(at).0 >> CHAIN_SHIFT
}

/// The roots of the expressions of operation `op` of block `b` (the terminator when `op` is
/// the number of operations).
pub fn op_exprs(blk: &crate::c::ast::Block, op: usize) -> Vec<&Expr> {
    match blk.ops.get(op) {
        Some(o) => match &o.kind {
            OpKind::Eval(e) => vec![e],
            OpKind::Init { items, .. } => items.iter().map(|i| &i.1).collect(),
        },
        None => match &blk.term {
            Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => vec![e],
            _ => Vec::new(),
        },
    }
}

/// The call expressions of operation `op` of block `blk`, outermost first, left to right.
pub fn site_calls(blk: &crate::c::ast::Block, op: usize) -> Vec<&Expr> {
    fn walk<'e>(e: &'e Expr, out: &mut Vec<&'e Expr>) {
        if matches!(e.kind, EK::Call(..)) {
            out.push(e);
        }
        for c in e.children() {
            walk(c, out);
        }
    }
    let mut out = Vec::new();
    for e in op_exprs(blk, op) {
        walk(e, &mut out);
    }
    out
}

/// Position, in the AAPCS argument word sequence (r0-r3 are words 0-3, the stack follows), of
/// the first variable argument of a function whose named parameters have the given shapes.
pub fn va_start_word(shapes: &[(u32, bool)], first_reg: u8) -> u32 {
    let mut next = first_reg as u32;
    for locs in crate::sym::arg_words(shapes, first_reg) {
        for l in locs {
            next = next.max(match l {
                crate::sym::WordLoc::Reg(n) => n as u32 + 1,
                crate::sym::WordLoc::Stack(off) => 4 + off / 4 + 1,
            });
        }
    }
    next
}

/// The part of a previous segment's access record relevant to a
/// subsequent store under GCC's strict aliasing rules. It implies
/// neither the value read nor the value now in the cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Prior {
    addr: T,
    base: TypeId,
    ty: TypeId,
    off: u32,
}
impl Prior {
    pub(crate) fn member(p: &Program, e: &Expr, addr: T) -> Option<Self> {
        let mut path = e;
        while let EK::Member(b, _) = &path.kind {
            let Type::Record(r) = p.ty(p.unqual(b.ty)) else {
                return None;
            };
            if p.records[*r as usize].is_union || p.records[*r as usize].anon.iter().any(|a| a.union) {
                return None;
            }
            path = b;
        }
        if !matches!(path.kind, EK::Deref(_)) {
            return None;
        }
        Some(Self {
            addr,
            base: access_base(e),
            ty: e.ty,
            off: access_offset(e)?,
        })
    }
}

/// What `CExec::activity` counts.
type Activity = (usize, u64, u64, usize, u64);

/// Most pairs of a store and another access that `CExec::parts_meet` looks at one by one.
const MEET_PAIRS: usize = 1 << 12;

/// The index `CExec::order_point` gives where the order of the two parts is not open (a
/// Rust function): no point of `Ctx::order_trail`.
const NO_ORDER_POINT: usize = usize::MAX;

/// One access to world memory through a typed lvalue (or an untyped copy), for the aliasing
/// rules of the language.
#[derive(Clone, Debug)]
struct Access {
    event: usize,
    seq: u64,
    addr: T,
    size: u32,
    /// Type of the object the access path starts from (what the dereferenced pointer points
    /// to, or the declared type), and type of the lvalue itself.
    base: TypeId,
    refty: TypeId,
    /// Where in that object the lvalue is, for a path of members only (`p->a.b`).
    off: Option<u32>,
    /// The union the access path goes through, if any (see `access_union`).
    union: Option<TypeId>,
    /// How the path was walked, as far as the rules between two accesses need it.
    via: Via,
    store: bool,
    /// Number of sequence points passed when the access was made.
    sp: u64,
    /// A store made again after the store of an assignment (`CExec::stores_again`): the
    /// number (`seq`) it was first made with.  It is unsequenced with every store made
    /// since then, and comes before or after each of them.
    again: Option<u64>,
    /// The access was made in an arm of a merged region: only where this condition holds.
    guard: Option<T>,
    /// Made in code of a unit whose options are not recorded (see `CExec::in_guessed_unit`).
    guessed: bool,
    /// Made in code held to no type-based rule (see `CExec::in_untyped_unit`): it may meet
    /// an access of any type.
    untyped: bool,
    /// Made in code of units GCC is known to have built with strict aliasing only (see
    /// `CExec::in_gcc_units`).  Not so for an access to a structure or union that holds an
    /// array of `char` made where the version of GCC does not tell how it reads one (see
    /// `CExec::typeless_units`): of such an access nothing is taken as GCC's own rule.
    gcc: bool,
    /// Made in code some of which a GCC built that gives a structure or union that holds
    /// an array of `char` the alias set of a character type (`CExec::typeless_units`).
    typeless: bool,
    /// Made in code of such units only, to a structure or union that holds an array of
    /// `char`, where the version of GCC does not tell how it reads one: `gcc` is not set,
    /// and the reading of the earlier versions is taken as a compiler's may be, to be
    /// verified again under ISO C's rules alone (`types_may_alias_unsure`).
    unsure: bool,
}

/// What an access path says beyond its types (see `Access`).
///
/// The compilers tell two accesses apart by what each of them is, never by what other
/// accesses the program makes through the same pointer: GCC compares the alias sets and
/// the component paths of the two references, clang the type tags of the two instructions.
/// So every type-based condition is one between two accesses, one of them a store, and
/// says that those two do not overlap.
#[derive(Clone, Copy, Debug, Default)]
struct Via {
    /// The address of the object of type `Access::base` the path starts from, where that
    /// object is reached by dereferencing a pointer (`p->a.b`: the value of `p`).
    at: Option<T>,
    /// The declared object the path starts from by name: its address, size and type.
    named: Option<(T, u32, TypeId)>,
    /// The bytes of the object the path starts from that the lvalue lies within, from the
    /// start of that object: its own bytes where its place is known, the extent of the
    /// array member it is an element of otherwise (see `access_span`).
    span: Option<(u32, u32)>,
    /// A bit-field.  clang gives such an access no type; GCC the alias set of the
    /// structure that holds it.
    bits: bool,
    /// Where the path has a subscript: the type of the element subscripted last and the
    /// place of the lvalue in it (`p->v[i].a`: the type of `p->v[i]`, the offset of `a`;
    /// `p->a[i]`: the element's own type).  clang's type tag of an access starts there: an
    /// element of an array of scalars has the type of the element alone, with no path.
    inner: Option<(TypeId, Option<u32>)>,
}

#[derive(Clone, Copy, Debug)]
enum Class {
    /// Character types: may be used to access any object.
    Char,
    Bool,
    /// Size, and whether it is `long` (distinct from `int` of the same size).
    Int(u8, bool),
    Float(u8),
    /// A pointer, with what tells its type from other pointer types (see `Pointee`).
    Ptr(Pointee),
    Other,
}

/// What tells a pointer type from another one, as far as ISO C, GCC and clang all do: two
/// pointer types that are compatible (C11 6.7.6.1p2), or that one of the compilers gives
/// one alias set, never differ here, so an lvalue of one pointer type is taken not to
/// designate an object of another only where the access is undefined (C11 6.5p7) and the
/// compilers rely on it.  Measured with GCC 16.2.1 (`-std=gnu11` and `gnu23`) and clang 22:
/// GCC keeps a `struct s *` object across a store through an lvalue of type
/// `unsigned char *` (as it keeps an `int` across a store to a `float`), and a pointer to
/// `int` across a store to a pointer to `long`, to `int *` or to another structure; it
/// reads it again after a store through `void *` (which it lets conflict with every
/// pointer type), through a pointer whose pointed-to types differ in qualifiers at any
/// level, through a pointer to an array of the same elements, and with `-std=gnu23`
/// through a pointer to a structure that is incomplete, and across pointers to two
/// structures without a tag (never across one with a tag and one without).  clang also
/// reads again across pointers to functions, to structures without a tag and to signed and
/// unsigned variants: there only the standard's rule for a load after a store applies.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pointee {
    /// Not told from any other pointer type: a pointer to `void`, to a function, to a
    /// structure that is incomplete, to a GNU vector, or to anything in a
    /// program where a type is declared `may_alias` or that has Rust code (where a pointer
    /// may be read as one to another type).
    Any,
    /// The number of pointers down to what is no pointer nor array, qualifiers dropped at
    /// every level (`const char *const *`: 2, `int (*)[4]`: 1), and what that is: a
    /// scalar by its `Class` (signedness, and an enumeration and its integer type, not
    /// told apart), a structure or union by its tag (`Program::records_may_match`: each
    /// unit has records of its own for the types it shares with the others; those without
    /// a tag are not told from each other, which two units may share as well, C11 6.2.7p1).
    To(u8, Base),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Base {
    Char,
    Bool,
    Int(u8, bool),
    Float(u8),
    /// A hash of the tag, and whether it is a union.
    Record(u64, bool),
}

/// Two classes are equal where an lvalue of one may designate an object of the other as
/// far as the two types go: the same class, or two pointer types one of which is not told
/// from the others (`Pointee::Any`).  (So not an equivalence: a pointer to `void` equals a
/// pointer to `int` and one to `float`, which differ.)
impl PartialEq for Class {
    fn eq(&self, other: &Class) -> bool {
        match (*self, *other) {
            (Class::Char, Class::Char) | (Class::Bool, Class::Bool) | (Class::Other, Class::Other) => true,
            (Class::Int(a, l), Class::Int(b, m)) => a == b && l == m,
            (Class::Float(a), Class::Float(b)) => a == b,
            (Class::Ptr(a), Class::Ptr(b)) => a == Pointee::Any || b == Pointee::Any || a == b,
            _ => false,
        }
    }
}

fn class(p: &Program, t: TypeId) -> Class {
    match p.ty(p.unqual(t)) {
        Type::Int { size: 1, .. } => Class::Char,
        Type::Bool => Class::Bool,
        Type::Int { size, long, .. } => Class::Int(*size, *long),
        Type::Float { size } => Class::Float(*size),
        Type::Ptr(to) => Class::Ptr(pointee(p, *to)),
        _ => Class::Other,
    }
}

/// What tells a pointer to `to` from other pointer types (see `Pointee`).
fn pointee(p: &Program, mut to: TypeId) -> Pointee {
    if p.may_alias || !p.rust.is_empty() {
        return Pointee::Any;
    }
    let mut depth = 1u8;
    loop {
        match p.ty(p.unqual(to)) {
            Type::Ptr(t) if depth < 8 => {
                depth += 1;
                to = *t;
            }
            Type::Array(t, _) => to = *t,
            _ => break,
        }
    }
    let base = match p.ty(p.unqual(to)) {
        Type::Int { size: 1, .. } => Base::Char,
        Type::Bool => Base::Bool,
        Type::Int { size, long, .. } => Base::Int(*size, *long),
        Type::Float { size } => Base::Float(*size),
        Type::Record(r) => {
            let r = &p.records[*r as usize];
            if !r.complete || r.vector {
                return Pointee::Any;
            }
            // (FNV-1a: two tags of one hash are one tag here, which tells less apart.  The
            // structures without a tag are one more.)
            let hash = r.name.as_ref().map_or(0, |name| {
                name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                    (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
                })
            });
            Base::Record(hash, r.is_union)
        }
        _ => return Pointee::Any,
    };
    Pointee::To(depth, base)
}

fn strip_arrays(p: &Program, mut t: TypeId) -> TypeId {
    while let Type::Array(e, _) = p.ty(p.unqual(t)) {
        t = *e;
    }
    p.unqual(t)
}

fn record_of(p: &Program, t: TypeId) -> Option<u32> {
    match p.ty(strip_arrays(p, t)) {
        Type::Record(r) => Some(*r),
        _ => None,
    }
}

/// Could the access `y` through record `b` overlap `x` through `a` if
/// `b` is a subobject of `a`? Check every compatible member, including
/// records from other translation units. A nested structure starts at its
/// member offset, so matching types alone do not permit a one-field shift
/// (#137). Keep the type-only test for arrays, unions and unknown offsets.
///
/// Where `b` is in an array inside `a` (`struct { int k; struct b v[2]; }`), `y` lies
/// somewhere in that array, whose extent the place carries: (start, extent of the array;
/// None for one structure at exactly that place).  The compilers follow the same paths: GCC
/// and clang keep `o->k` across a store to `i->a` whether `o` holds one `*i` or an array.
fn record_access_may_overlap(
    p: &Program,
    (a, x): (u32, &Access),
    (b, y): (u32, &Access),
    at: Option<(u32, Option<u32>)>,
) -> bool {
    // (The bytes of its structure each lies within: its own, or its array's.)
    let range = |v: &Access| v.via.span.or_else(|| v.off.map(|o| (o, o.saturating_add(v.size))));
    let overlaps = |place: Option<(u32, Option<u32>)>| {
        let (Some((start, extent)), Some((xl, xh))) = (place, range(x)) else {
            return true;
        };
        let (yl, yh) = match (extent, range(y)) {
            (Some(n), _) => (u64::from(start), u64::from(start) + u64::from(n)),
            (None, Some((l, h))) => (u64::from(start) + u64::from(l), u64::from(start) + u64::from(h)),
            (None, None) => return true,
        };
        u64::from(xl) < yh && yl < u64::from(xh)
    };
    type Place = Option<(u32, Option<u32>)>;
    fn walk(p: &Program, a: u32, b: u32, at: Place, depth: u32, overlaps: &impl Fn(Place) -> bool) -> bool {
        let r = &p.records[a as usize];
        if p.records_may_match(a, b) {
            return depth == 0 || r.is_union || !r.complete || !p.records[b as usize].complete || overlaps(at);
        }
        r.fields.iter().any(|f| {
            let Some(inner) = record_of(p, f.ty) else { return false };
            // At the recursion limit an unexamined subobject can still alias.
            if depth >= 16 {
                return true;
            }
            let start = at.filter(|_| !r.is_union).and_then(|(o, extent)| match extent {
                // (Already somewhere in an array above.)
                Some(n) => Some((o, Some(n))),
                None if matches!(p.ty(p.unqual(f.ty)), Type::Record(_)) => Some((o.checked_add(f.offset)?, None)),
                // An array of structures: anywhere in it (to the end of everything for
                // one of unknown length, which may run on).
                None => Some((
                    o.checked_add(f.offset)?,
                    Some(p.size_of(f.ty).filter(|&n| n > 0).unwrap_or(u32::MAX)),
                )),
            });
            walk(p, inner, b, start, depth + 1, overlaps)
        })
    }
    walk(p, a, b, at, 0, &overlaps)
}

/// Does record `r` contain a scalar of class `c` (or a character, which stands for anything)?
fn record_contains_class(p: &Program, r: u32, c: Class, depth: u32) -> bool {
    p.records[r as usize].fields.iter().any(|f| match record_of(p, f.ty) {
        Some(inner) => depth >= 16 || record_contains_class(p, inner, c, depth + 1),
        None => {
            let fc = class(p, strip_arrays(p, f.ty));
            fc == c || fc == Class::Char || fc == Class::Other
        }
    })
}

/// Is the access made through an lvalue of a type declared `may_alias`, or along a path
/// that starts at an object of such a type or of one that holds one (see
/// `Program::aliases_all`)?  It may then alias an access of any type.
///
/// `gcc`: as GCC reads the types, for two accesses made in code it is known to have built
/// with strict aliasing; otherwise whatever GCC or clang takes to alias everything counts.
fn through_may_alias(p: &Program, x: &Access, gcc: bool) -> bool {
    if !p.may_alias {
        return false;
    }
    // (Where the path is one of members only, what counts is what it goes through.)
    let base = match x.off {
        Some(off) => p.aliases_all_within(x.base, (off, off.saturating_add(x.size.max(1))), gcc),
        None => p.aliases_all_for(x.base, gcc),
    };
    // (A member of a marked scalar type in an ordinary structure is reached by that
    // structure's path: `access_class` makes it a member of character type.)
    base || (record_of(p, x.base).is_none() && p.aliases_all_for(x.refty, gcc))
}

/// `class` of the type `t` of an lvalue an access is made through: a scalar or pointer
/// type declared `may_alias` is a character type there (what the attribute means).  As a
/// member's type in the walks below it keeps the class of the type it is a variant of,
/// which is what a pointer to that plain type may point to.
/// Are two lvalues of the scalar types `a` and `b` at one address lvalues for one scalar
/// object, whatever the unit was built with?  That is what C11 6.5p2 makes two unsequenced
/// side effects undefined for ("the same scalar object"), and what is assumed not to
/// happen (`CExec::unsequenced`, `CExec::effects_apart`).
///
/// An object is a region of storage with an effective type (6.5p6), and 6.5p7 names the
/// lvalue types through which the stored value of that one object may be accessed: a type
/// compatible with it, a qualified version, the signed or unsigned type that corresponds
/// to it, a character type.  So two lvalues whose types are the same but for qualifiers,
/// or the signed and the unsigned version of one integer type (the character types among
/// them: all of one byte), designate one object where they are at one address, and a store
/// through each is a side effect on it: in a unit built with the type-based rule and in
/// one built without, the rule being about other types.
///
/// Two scalar types of one size that are neither (an `int` and a `long`, an integer and a
/// pointer, two pointer types, a `_Bool` and a `char`) are not taken so.  ISO C has no
/// defined execution in which an lvalue of one accesses an object declared with the
/// other, which is what a unit built with the rule is held to where the accesses are made
/// (`note_via`); storage with no declared type is given a new effective type by each such
/// store (6.5p6), and a unit built with `-fno-strict-aliasing` defines every such access,
/// as one to the same bytes.  Whether the two lvalues are then one scalar object, or two
/// objects that share their storage as a `char` and the `int` it is a byte of do (GCC's
/// manual has "an object of one type" residing "at the same address as an object of a
/// different type"), can be argued both ways, and what holds in both readings is that the
/// two stores are made in one order or in the other: nothing is assumed.
///
/// Nor of two lvalues whose types read alike here though they may be two types of C
/// (`reads_as_two_types`).  (An enumerated type is read as the integer type it is
/// compatible with, C11 6.7.2.2p4: an object of that type is one that lvalues of both
/// access.)
fn one_scalar_object(p: &Program, a: TypeId, b: TypeId) -> bool {
    let (a, b) = (p.unqual(a), p.unqual(b));
    if reads_as_two_types(p, a) || reads_as_two_types(p, b) {
        return false;
    }
    a == b
        || matches!(
            (p.ty(a), p.ty(b)),
            (Type::Int { size: x, long: l, .. }, Type::Int { size: y, long: m, .. }) if x == y && l == m
        )
}

/// Whether the type `t` is, or is made of (through pointers, arrays and function types), a
/// type that two types of C are read as: `double` and `long double`, of one representation
/// here, and `int` and `long` where the program does not tell them apart
/// (`Program::long_not_told`: the compiler of some unit is not known).  Two lvalues of such
/// a type are not known to be of one type.
fn reads_as_two_types(p: &Program, t: TypeId) -> bool {
    if p.long_not_told(t) {
        return true;
    }
    let (mut todo, mut seen) = (vec![t], 0);
    while let Some(t) = todo.pop() {
        seen += 1;
        match p.ty(p.unqual(t)) {
            _ if seen > 64 => return true,
            Type::Float { size: 8 } => return true,
            Type::Ptr(to) | Type::Array(to, _) => todo.push(*to),
            Type::Func(f) => {
                todo.push(f.ret);
                todo.extend(f.params.iter().copied());
            }
            _ => {}
        }
    }
    false
}

fn access_class(p: &Program, t: TypeId) -> Class {
    if p.may_alias && p.char_like(t) {
        Class::Char
    } else {
        class(p, t)
    }
}

/// The access `x` as GCC's alias sets see it: a GNU vector has the alias set of its lanes,
/// so an access to a vector or to one of its lanes is one to an object of the lane type,
/// at no known place in a structure.  (A vector that is a member of a structure is reached
/// through that structure, whose members of the lane type the rules then find.)
fn vector_as_lanes(p: &Program, x: &Access) -> Access {
    let mut x = x.clone();
    if let Some(lane) = p.vector_lane(x.base) {
        x.base = lane;
        x.off = None;
    }
    if let Some(lane) = p.vector_lane(x.refty) {
        x.refty = lane;
    }
    x
}

/// May two lvalues designate overlapping memory as far as their types are concerned
/// (C11 6.5p7, read the way GCC and clang implement it)?  `gcc`: both accesses were made
/// in code GCC is known to have built with strict aliasing, and its reading alone counts.
fn types_may_alias(p: &Program, x: &Access, y: &Access, gcc: bool) -> bool {
    types_may_alias_as(p, x, y, gcc, false)
}

/// `types_may_alias` for the compilers' model (`Aliasing::Compiler`), between two accesses
/// as they were made.  Where one is to a structure or union that holds an array of `char`
/// and the version of GCC does not tell how it reads one (`Access::unsure`), the reading of
/// the versions before 14.3 is taken, which tells more apart: an access through a union is
/// compared with the types of the union's members.  Such a pair is not one of code known
/// to be GCC's (`Access::gcc`), so what this lets a proof assume is verified again under
/// ISO C's rules alone, where an access through a union may alias any other, and a member
/// of character type too, which is at least what the later versions take to alias: a
/// binary that needs the earlier reading is then neither proved nor reported as different.
fn types_may_alias_unsure(p: &Program, x: &Access, y: &Access) -> bool {
    let gcc = x.gcc && y.gcc;
    let unsure = !gcc && (x.unsure || y.unsure) && (x.gcc || x.unsure) && (y.gcc || y.unsure);
    types_may_alias_as(p, x, y, gcc, unsure)
}

/// `types_may_alias`; `union_as_gcc`: an access through a union is read as GCC reads it
/// though `gcc` is not set (see `types_may_alias_unsure`).
fn types_may_alias_as(p: &Program, x: &Access, y: &Access, gcc: bool, union_as_gcc: bool) -> bool {
    // GCC 14.3 and later give a structure or union that holds an array of `char` the alias
    // set of a character type (`Program::typeless`); earlier ones tell it from other types
    // as they do any structure.  Where either access was made in code of the later kind the
    // wider reading is taken.
    let typeless = |t: TypeId| gcc && (x.typeless || y.typeless) && p.typeless(t);
    if through_may_alias(p, x, gcc) || through_may_alias(p, y, gcc) {
        // An lvalue of a `may_alias` type is treated as one of character type, and more
        // widely here: no rule tells such an access apart from another, a member's included.
        // clang reads an access to a GNU vector, or to one of its lanes, the same way.
        return true;
    }
    let (vx, vy);
    let (x, y) = if gcc && p.may_alias {
        (vx, vy) = (vector_as_lanes(p, x), vector_as_lanes(p, y));
        (&vx, &vy)
    } else {
        (x, y)
    };
    let (rx, ry) = (access_class(p, x.refty), access_class(p, y.refty));
    // An access through a union (`access_union`).  clang gives it no type: it may alias any
    // other.  GCC gives it the alias set of the union, which conflicts with the type of
    // every member the union holds, whatever member the access names: `u->i = 1; *f = 0;
    // return u->i;` reads `u->i` again where the union has a `float` member.  A union GCC
    // gives the alias set of a character type conflicts with everything.
    if x.union.is_some() || y.union.is_some() {
        if !(gcc || union_as_gcc) || [x.union, y.union].iter().flatten().any(|&u| typeless(u)) {
            return true;
        }
        if let (Some(u), None, other) | (None, Some(u), other) =
            (x.union, y.union, if x.union.is_some() { y } else { x })
            && let Some(r) = record_of(p, u)
        {
            let c = access_class(p, other.refty);
            if !matches!(c, Class::Char | Class::Other) && !union_holds_class(p, r, c, 0) {
                // (No member of that type: GCC's alias sets tell the two apart.)
                return false;
            }
            if record_of(p, other.base).is_none() {
                return true;
            }
        }
        // (Both through structures: the structure types decide, below.)
    }
    // Members of two structure types neither of which is part of the other: GCC tells them
    // apart by the structure types alone, whatever the type of the members (a `uint8_t`
    // member included).
    if let (Some(a), Some(b)) = (record_of(p, x.base), record_of(p, y.base)) {
        // Two members of two scalar types that are no character types: the types of the
        // two lvalues tell them apart whatever the structures (GCC compares the alias sets
        // of the two references too, clang the types its tags end with).  Not through a
        // union, where GCC reads the access with the alias set of the union.
        let scalar = |c: Class| !matches!(c, Class::Char | Class::Other);
        if scalar(rx) && scalar(ry) && rx != ry && x.union.is_none() && y.union.is_none() {
            return false;
        }
        if a == b {
            return true;
        }
        // Compare two scalars of one class, or a scalar with a whole structure read or
        // assigned.  A copy to *out may replace any
        // compatible member, but cannot spill into a sibling field (#137).
        let plain = |v: &Access| matches!(p.ty(p.unqual(v.base)), Type::Record(_)) && v.size > 0;
        let whole = |v: &Access| matches!(p.ty(p.unqual(v.refty)), Type::Record(r) if !p.records[*r as usize].is_union);
        let at = (((rx == ry && scalar(rx)) || (whole(x) && scalar(ry)) || (whole(y) && scalar(rx)))
            && plain(x)
            && plain(y))
        .then_some((0, None));
        // A structure that holds an array of `char` has, for GCC, the alias set of a
        // character type (`Program::typeless`): the structure types then tell nothing
        // apart, and only the types of the two lvalues do.
        if (typeless(x.base) || typeless(y.base))
            && !record_access_may_overlap(p, (a, x), (b, y), None)
            && !record_access_may_overlap(p, (b, y), (a, x), None)
        {
            return rx == ry || [rx, ry].iter().any(|c| matches!(c, Class::Char | Class::Other));
        }
        return record_access_may_overlap(p, (a, x), (b, y), at) || record_access_may_overlap(p, (b, y), (a, x), at);
    }
    // A whole structure or union read or stored (`*p = *q`) and a scalar reached through
    // no structure.  GCC gives the first the alias set of the structure, which conflicts
    // with the types of the members the structure holds, at any depth, and with a
    // character type: it keeps an `int` across a copy of a structure of `long`s.  (clang
    // copies the bytes with no type: see `clang_may_alias`.)
    if gcc {
        let whole = |t: TypeId| match p.ty(p.unqual(t)) {
            Type::Record(r) if !typeless(t) => Some(*r),
            _ => None,
        };
        match (whole(x.refty), whole(y.refty)) {
            (Some(r), None) if ry != Class::Other => return ry == Class::Char || union_holds_class(p, r, ry, 0),
            (None, Some(r)) if rx != Class::Other => return rx == Class::Char || union_holds_class(p, r, rx, 0),
            _ => {}
        }
    }
    if rx == Class::Other || ry == Class::Other {
        return true;
    }
    // (And a member of character type of such a structure may be any object.)
    if (rx == Class::Char && typeless(x.base)) || (ry == Class::Char && typeless(y.base)) {
        return true;
    }
    // A member accessed through a structure (`p->c`) implies an object of that structure type,
    // also when the member is a character: an access of another scalar type overlaps it only if
    // the structure has a member of that type (GCC's alias sets and clang's TBAA agree).
    //
    // Where the member's place in the structure is known (a path of members only), the
    // other access overlaps it only if a member of its type covers one of the member's bytes:
    // an lvalue of a non-character scalar type designates an object of that type, an object
    // that overlaps the structure object is one of its subobjects (two objects nest or are
    // apart, which is what both compilers' type-based rules rest on), and the subobjects of
    // that type are the structure's members of that type (or members of its nested structures
    // and unions, and elements of its arrays).  So a `uint32_t` store does not change a
    // `uint8_t` member that no `uint32_t` member of the structure covers, even where the
    // structure has other `uint32_t` members.  GCC's access paths go further (a `uint32_t`
    // access is apart from `p->c` unless `uint32_t` is one of the types on the path
    // `p->c` takes) and clang's structure-path TBAA likewise looks only at the subobject at
    // the member's offset, so a binary either compiler builds from a defined program agrees.
    // (An element of an array of bytes lies in its array, as GCC has it: `Via::span`.  A
    // bit-field is read with the alias set of its structure, wherever it lies.)
    let place = |r: u32, v: &Access, c: Class| match (v.off, v.via.span.filter(|_| gcc && !v.via.bits)) {
        (Some(o), _) => member_of_class_at(p, r, c, o, o + v.size.max(1), 0),
        (None, Some((lo, hi))) if matches!(p.ty(p.unqual(v.base)), Type::Record(_)) => {
            member_of_class_at(p, r, c, lo, hi.max(lo + 1), 0)
        }
        _ => member_of_class(p, r, c, 0),
    };
    match (record_of(p, x.base), record_of(p, y.base)) {
        (Some(a), None) if rx == Class::Char && ry != Class::Char => return place(a, x, ry),
        (None, Some(b)) if ry == Class::Char && rx != Class::Char => return place(b, y, rx),
        _ => {}
    }
    if rx == Class::Char || ry == Class::Char {
        return true;
    }
    match (record_of(p, x.base), record_of(p, y.base)) {
        (Some(a), _) => rx == ry && record_contains_class(p, a, ry, 0),
        (_, Some(b)) => rx == ry && record_contains_class(p, b, rx, 0),
        (None, None) => rx == ry,
    }
}

/// Does record `r` have an addressable member (at any depth) of class `c`?  Unlike
/// `record_contains_class`, a character member does not stand for every class, and bit-fields,
/// which no pointer can point to, do not count.
fn member_of_class(p: &Program, r: u32, c: Class, depth: u32) -> bool {
    p.records[r as usize]
        .fields
        .iter()
        .filter(|f| f.bits.is_none())
        .any(|f| match record_of(p, f.ty) {
            Some(inner) => depth >= 16 || member_of_class(p, inner, c, depth + 1),
            None => {
                let fc = class(p, strip_arrays(p, f.ty));
                fc == c || fc == Class::Other
            }
        })
}

/// Like `member_of_class`, for the members of record `r` that cover a byte of `lo..hi` (in
/// bytes from the start of the record).  Unknown sizes and deep nesting count as covering.
fn member_of_class_at(p: &Program, r: u32, c: Class, lo: u32, hi: u32, depth: u32) -> bool {
    p.records[r as usize]
        .fields
        .iter()
        .filter(|f| f.bits.is_none())
        .any(|f| {
            let end = match p.size_of(f.ty) {
                Some(n) if n > 0 => f.offset.saturating_add(n),
                // A flexible array member (or a size not known): to the end of everything.
                _ => u32::MAX,
            };
            if end <= lo || f.offset >= hi {
                return false;
            }
            let elem = strip_arrays(p, f.ty);
            match record_of(p, elem) {
                // A single nested record: look inside it at the bytes it shares with the range.
                Some(inner) if elem == p.unqual(f.ty) && depth < 16 => {
                    member_of_class_at(p, inner, c, lo.saturating_sub(f.offset), hi - f.offset, depth + 1)
                }
                // An array of records: any element may be the one overlapped.
                Some(inner) => depth >= 16 || member_of_class(p, inner, c, depth + 1),
                None => {
                    let fc = class(p, elem);
                    fc == c || fc == Class::Other
                }
            }
        })
}

/// The places, in an object of type `ty`, of the members (scalars, in nested records and
/// arrays) of class `c` and size `n`: (offset of the first, stride, how many).  None where
/// that is not known (a bit-field of this class, an array of unknown length, a member of another kind
/// that could hold it, too many runs): the caller then assumes nothing of where in the
/// object an access lies.
fn scalar_places(p: &Program, ty: TypeId, c: Class, n: u32) -> Option<Vec<(u32, u32, u32)>> {
    fn walk(
        p: &Program,
        ty: TypeId,
        c: Class,
        n: u32,
        at: u32,
        out: &mut Vec<(u32, u32, u32)>,
        depth: u32,
    ) -> Option<()> {
        if depth > 16 || out.len() > 16 {
            return None;
        }
        match p.ty(p.unqual(ty)) {
            Type::Record(r) => {
                for f in &p.records[*r as usize].fields {
                    // A differently typed bit-field cannot be the scalar
                    // designated by the pointer. For matching storage keep
                    // the existing conservative fallback.
                    if f.bits.is_some() {
                        if matches!(class(p, f.ty), Class::Other) || class(p, f.ty) == c {
                            return None;
                        }
                        continue;
                    }
                    walk(p, f.ty, c, n, at.checked_add(f.offset)?, out, depth + 1)?;
                }
                Some(())
            }
            Type::Array(e, Some(k)) => {
                let es = p.size_of(*e)?;
                if *k == 0 || es == 0 {
                    return Some(());
                }
                match p.ty(p.unqual(*e)) {
                    Type::Record(_) | Type::Array(..) => {
                        if *k > 8 {
                            return None;
                        }
                        for i in 0..*k {
                            walk(p, *e, c, n, at.checked_add(i.checked_mul(es)?)?, out, depth + 1)?;
                        }
                        Some(())
                    }
                    _ => {
                        let fc = class(p, *e);
                        if fc == Class::Other {
                            return None;
                        }
                        if fc == c && es == n {
                            out.push((at, es, *k));
                        }
                        Some(())
                    }
                }
            }
            Type::Array(_, None) => None,
            _ => {
                let fc = class(p, ty);
                if fc == Class::Other {
                    return None;
                }
                if fc == c && p.size_of(ty) == Some(n) {
                    out.push((at, n, 1));
                }
                Some(())
            }
        }
    }
    let mut out = Vec::new();
    walk(p, ty, c, n, 0, &mut out, 0)?;
    (out.len() <= 16).then_some(out)
}

/// May an object declared with type `obj` be accessed, in whole or in part, through an lvalue
/// of type `lv` (C11 6.5p7, the effective type of a declared object being its declared type)?
/// Character lvalues may access anything; a structure or union may be accessed through the
/// type of one of its members (a character member does not make every type allowed: the bytes
/// of the other members keep their own types).
fn may_hold(p: &Program, obj: TypeId, lv: TypeId) -> bool {
    let c = class(p, strip_arrays(p, lv));
    if matches!(c, Class::Char | Class::Other) {
        return true;
    }
    match record_of(p, obj) {
        Some(r) => member_of_class(p, r, c, 0),
        None => {
            let oc = class(p, strip_arrays(p, obj));
            oc == c || oc == Class::Other
        }
    }
}

/// The same by the letter of C11 6.5p7 alone: only the types of the two lvalues count.  A
/// member of character type, or two members of the same scalar type in two structure types,
/// may be the same bytes (telling them apart by the structure types is the compilers'
/// reading, see `types_may_alias`).
fn lvalues_may_alias(p: &Program, x: &Access, y: &Access, gcc: bool) -> bool {
    // (A GNU vector, which ISO C does not know: GCC's lanes, see `vector_as_lanes`.)
    let lane = |t: TypeId| p.vector_lane(t).filter(|_| gcc && p.may_alias).unwrap_or(t);
    let (rx, ry) = (access_class(p, lane(x.refty)), access_class(p, lane(y.refty)));
    // (Whatever the compilers' reading lets overlap does here too: unions, related types.)
    types_may_alias(p, x, y, gcc)
        || rx == Class::Char
        || ry == Class::Char
        || rx == Class::Other
        || ry == Class::Other
        || rx == ry
}

/// May the two accesses overlap as clang's type tags have it?  An access to a bit-field,
/// through a union, or to a whole structure or array has no tag, and may alias any other.
/// The tag of any other access starts at the element subscripted last (`Via::inner`): an
/// element of an array of scalars is an access of the element's type with no path, which
/// may be a member of that type of any structure, and `p->v[i].a` is a member of the
/// structure `p->v[i]`, whatever holds that.  (Measured with clang 22: it reads `p->z`
/// again after `q->a[1] = 0` where `p` and `q` point to the same structure type, and
/// `g.a[i]` again after a store to an `int` member of an unrelated structure.)
fn clang_may_alias(p: &Program, x: &Access, y: &Access) -> bool {
    let untyped = |a: &Access| {
        a.via.bits || a.union.is_some() || matches!(p.ty(p.unqual(a.refty)), Type::Record(_) | Type::Array(..))
    };
    if untyped(x) || untyped(y) {
        return true;
    }
    types_may_alias(p, &clang_path(x), &clang_path(y), false)
}

/// The access `x` with the path clang's type tag has (see `clang_may_alias`).
fn clang_path(x: &Access) -> Access {
    match x.via.inner {
        Some((base, off)) => Access {
            base,
            off,
            // (Its place in the element is `off`, not what was known of the whole path.)
            via: Via {
                span: None,
                inner: None,
                ..x.via
            },
            ..x.clone()
        },
        None => x.clone(),
    }
}

/// May the two accesses overlap as GCC's alias sets and component paths have it?  What
/// `types_may_alias` says of the two whole paths, and of what is left of each after its
/// last subscript too (`Via::inner`): GCC compares the paths of the two from the type
/// they share, and keeps `g[3].a` across a store to `o->k` where `*o` holds a structure
/// of the type of `g[3]` elsewhere.  (Not where a structure holds an array of `char`,
/// whose path tells GCC 14.3 and later nothing: see `Program::typeless`.)
///
/// `wide`: as a GCC that reads such a structure so (`Access::typeless`), which takes more
/// to alias; otherwise as the earlier versions do.
fn gcc_may_alias(p: &Program, x: &Access, y: &Access, wide: bool) -> bool {
    let (x, y) = (
        &Access {
            typeless: wide,
            ..x.clone()
        },
        &Access {
            typeless: wide,
            ..y.clone()
        },
    );
    types_may_alias(p, x, y, true)
        && ((wide && (p.typeless(x.base) || p.typeless(y.base)))
            || (x.via.inner.is_none() && y.via.inner.is_none())
            || types_may_alias(p, &clang_path(x), &clang_path(y), true))
}

/// Do the paths of two accesses, one of them a store, tell them apart for the compilers
/// where the types of the two lvalues alone do not?  For GCC and clang both, so that it
/// holds whatever built the code, or for GCC alone between two accesses made in code GCC
/// built with strict aliasing, where its reading is the rule.  What one of them alone
/// assumes anywhere else is not taken: a binary that relies on it there is not what
/// either compiler is known to have made.
///
/// Some(false): a condition for defined behaviour, as the declared type of an object and
/// the identity of two structures of one type have always been read; Some(true): part of
/// the compilers' reading beyond that (`Aliasing::Compiler`), which a proof says it rests
/// on: what GCC alone assumes, and what follows from the places of members in two
/// structure types one of which holds the other.
///
/// An object the source accesses by name, and an access through a structure reached by a
/// pointer.  A declared object has its declared type, and both compilers go by it:
///
/// * GCC takes the access not to touch an object smaller than the structure the pointer
///   points to, nor one whose alias set does not conflict with that structure's (it
///   reads `g` again in `g = 1; b->m = 0; return g;` for `long g` and a structure of one
///   `long`, and keeps it where the structure has a second member, or no `long`);
/// * clang goes by the type tags of the two (`clang_may_alias`), whatever the sizes (it
///   reads an `int` object again after a store to the first `int` member of a larger
///   structure, and after a store to an element of an array of `int` in any structure).
///
/// Two accesses through two pointers to one structure type, to bytes of it that do not
/// overlap: two structures of a type are one object or do not overlap.
///
/// * GCC compares the places of the two in the structure, an element of an array being
///   anywhere in its array (`Via::span`), unless the structure holds an array of `char`
///   (`Program::typeless`: it reads `p->y` again after `q->z = 0` there);
/// * clang compares the paths of the two tags: members only, so not where one is an
///   element of an array of scalars, a bit-field or a member of a union.
fn path_rule(p: &Program, x: &Access, y: &Access) -> Option<bool> {
    let gcc = x.gcc && y.gcc;
    // A structure that holds an array of `char` is read as GCC 14.3 and later read it
    // (`Program::typeless`) unless both accesses were made in code an earlier GCC is known
    // to have built: that reading takes more to alias.
    if let Some(v) = path_rule_as(p, x, y, gcc, !gcc || x.typeless || y.typeless) {
        return Some(v);
    }
    // Where the version of GCC does not tell (`Access::unsure`), what the earlier reading
    // alone tells apart is a compiler's may be: verified again under ISO C's rules alone
    // (see `types_may_alias_unsure`).
    let unsure = !gcc && (x.unsure || y.unsure) && (x.gcc || x.unsure) && (y.gcc || y.unsure);
    (unsure && path_rule_as(p, x, y, true, false).is_some()).then_some(true)
}

/// `path_rule` for two accesses read as GCC's own (`gcc`) or not, a structure that holds
/// an array of `char` being read as GCC 14.3 and later do (`wide`) or as any other.
fn path_rule_as(p: &Program, x: &Access, y: &Access, gcc: bool, wide: bool) -> Option<bool> {
    let typeless = |t: TypeId| wide && p.typeless(t);
    let verdict = |g: bool, c: bool, plain: bool| match (gcc, g, c) {
        (_, true, true) => Some(!plain),
        (true, true, false) => Some(true),
        _ => None,
    };
    if through_may_alias(p, x, false) || through_may_alias(p, y, false) {
        return None;
    }
    // Two members of one structure type, each at its place in a structure of that type
    // (`p->a`, `q[i].b`, `g.v[i].a`, `r->v[j].b`): both compilers compare the places
    // from the type the two paths share, which is where clang's tags start.
    let tag = |a: &Access| {
        if a.via.bits || a.union.is_some() || (a.via.at.is_none() && a.via.named.is_none()) {
            return None;
        }
        let a = clang_path(a);
        match (p.ty(p.unqual(a.base)), p.ty(p.unqual(a.refty))) {
            // (A whole structure or array has no tag.)
            (_, Type::Record(_) | Type::Array(..)) => None,
            (Type::Record(r), _) if !p.records[*r as usize].is_union => Some((*r, a.off?, a.size)),
            _ => None,
        }
    };
    // (Against a member of a declared structure itself, `g.a` and `p->b`, that the two
    // structures are one or apart has always been part of the compilers' reading only.)
    let model = |a: &Access| a.via.named.is_some() && a.via.inner.is_none();
    if let (Some((r, a, n)), Some((s, b, m))) = (tag(x), tag(y))
        && r == s
        && (a + n <= b || b + m <= a)
        && let Some(v) = verdict(!typeless(x.base) && !typeless(y.base), true, !model(x) && !model(y))
    {
        return Some(v);
    }
    // An object accessed by name, and an access through a structure a pointer points to.
    if let (Some((_, dsize, dty)), None, other) | (None, Some((_, dsize, dty)), other) =
        (x.via.named, y.via.named, if x.via.named.is_some() { y } else { x })
    {
        if other.via.at.is_none() || record_of(p, other.base).is_none() {
            return None;
        }
        // (GCC: a structure larger than the object, or a member that begins, with what
        // lies before it in its structure, past the object's size, an element of an
        // array being at or after its array's start.)
        let past = other
            .via
            .span
            .is_some_and(|(lo, _)| lo.saturating_add(other.size) > dsize);
        let g = p.size_of(other.base).is_some_and(|n| n > dsize) || past || !gcc_may_alias(p, x, y, wide);
        let c = !clang_may_alias(p, x, y);
        // (An object that could hold such a structure: told apart by the places only.)
        return verdict(g, c, !may_contain(p, dty, p.unqual(other.base)));
    }
    // Two accesses through two pointers to one structure type.
    let record = |a: &Access| match p.ty(p.unqual(a.base)) {
        Type::Record(r) if !p.records[*r as usize].is_union && a.union.is_none() && a.via.at.is_some() => Some(*r),
        _ => None,
    };
    let apart =
        |a: Option<(u32, u32)>, b: Option<(u32, u32)>| matches!((a, b), (Some(a), Some(b)) if a.1 <= b.0 || b.1 <= a.0);
    if let (Some(a), Some(b)) = (record(x), record(y))
        && a == b
        && apart(x.via.span, y.via.span)
    {
        // (Through one pointer GCC compares the places whatever the structure holds.)
        let g = !typeless(x.base) || x.via.at == y.via.at;
        let place = |a: &Access| {
            let a = clang_path(a);
            let r = match (p.ty(p.unqual(a.base)), p.ty(p.unqual(a.refty))) {
                // (A whole structure or array has no tag.)
                (_, Type::Record(_) | Type::Array(..)) => return None,
                (Type::Record(r), _) => *r,
                _ => return None,
            };
            Some((r, a.off?, a.size))
        };
        let c = !x.via.bits
            && !y.via.bits
            && (matches!((place(x), place(y)), (Some((r, a, n)), Some((s, b, m))) if r == s && (a + n <= b || b + m <= a))
                || !clang_may_alias(p, x, y));
        return verdict(g, c, true);
    }
    None
}

/// The scalar types of the array elements a structure holds, at any depth: what the
/// accesses to it that clang gives no path are made with (see `Via::inner`).
fn element_types(p: &Program, t: TypeId, in_array: bool, depth: u32, out: &mut Vec<TypeId>) {
    let u = p.unqual(t);
    match p.ty(u) {
        Type::Array(e, _) => element_types(p, *e, true, depth, out),
        Type::Record(r) if depth < 16 => {
            for f in p.records[*r as usize].fields.iter().filter(|f| f.bits.is_none()) {
                element_types(p, f.ty, false, depth + 1, out);
            }
        }
        Type::Record(_) => {}
        _ if in_array && !out.contains(&u) => out.push(u),
        _ => {}
    }
}

/// Does an object of type `t` hold a bit-field or a union, at any depth?  clang gives an
/// access to either no type.
fn holds_untyped(p: &Program, t: TypeId, depth: u32) -> bool {
    let Some(r) = record_of(p, t) else { return false };
    let rec = &p.records[r as usize];
    rec.is_union
        || rec.anon.iter().any(|a| a.union)
        || depth >= 16
        || rec
            .fields
            .iter()
            .any(|f| f.bits.is_some() || holds_untyped(p, f.ty, depth + 1))
}

/// May the access `x`, made through a pointer, touch an object declared with type `d`
/// that the program accesses by its name, as far as the types of the two go?  `gcc`: as
/// GCC reads them (the alias sets of the two bases must conflict, and those of the two
/// lvalues); otherwise as clang's type tags have it.  For an object whose accesses by
/// name are not recorded one by one (a local whose address was given away): a scalar or
/// an array of scalars is accessed with its element type, a structure through the paths
/// to its members, and for clang its array elements with their own types.
fn may_reach_object(p: &Program, x: &Access, d: TypeId, gcc: bool) -> bool {
    // (A structure that holds an array of `char`: as GCC 14.3 and later read it unless
    // every GCC in sight is known to be an earlier one.)
    let wide = !x.gcc || x.typeless || p.typeless_somewhere();
    let named = |refty: TypeId, base: TypeId| Access {
        base,
        refty,
        size: p.size_of(refty).unwrap_or(0),
        off: None,
        union: None,
        via: Via::default(),
        ..x.clone()
    };
    let Some(r) = record_of(p, d) else {
        let y = named(strip_arrays(p, d), d);
        return if gcc {
            gcc_may_alias(p, x, &y, wide)
        } else {
            clang_may_alias(p, x, &y)
        };
    };
    // (Where the structure holds one of the object's type: at a place the access covers.)
    let whole = Access {
        off: Some(0),
        ..named(strip_arrays(p, d), strip_arrays(p, d))
    };
    let related = |a: &Access| {
        may_contain(p, d, p.unqual(a.base))
            || record_of(p, a.base).is_some_and(|t| {
                p.records_may_match(t, r)
                    || (record_holds_record(p, t, r, 0)
                        && record_access_may_overlap(p, (t, a), (r, &whole), Some((0, None))))
            })
    };
    if gcc {
        return related(x)
            || (wide && (p.typeless(x.base) || p.typeless(d)))
            || x.union.is_some_and(|u| union_reaches(p, u, d));
    }
    let path = clang_path(x);
    if x.via.bits
        || x.union.is_some()
        || matches!(p.ty(p.unqual(x.refty)), Type::Record(_) | Type::Array(..))
        || holds_untyped(p, d, 0)
        || related(x)
        || related(&path)
    {
        return true;
    }
    if record_of(p, path.base).is_none() {
        // (No path: a member of that type of any structure.)
        let c = access_class(p, x.refty);
        return matches!(c, Class::Char | Class::Other) || member_of_class(p, r, c, 0);
    }
    let mut elems = Vec::new();
    element_types(p, d, false, 0, &mut elems);
    elems.iter().any(|&e| clang_may_alias(p, x, &named(e, e)))
}

/// May an object declared with the type `ty` hold more bytes than the type's size says?  One
/// with a member, at any depth, that is an array of no stated length or of none: a flexible
/// array member (C11 6.7.2.1p18), which GCC lets an initializer of a static object extend,
/// or GNU C's array of zero length used as one.  (An incomplete type, or one nested too deep
/// to follow, counts as one.)
fn open_ended(p: &Program, ty: TypeId, depth: u32) -> bool {
    match *p.ty(p.unqual(ty)) {
        Type::Array(_, None | Some(0)) => true,
        Type::Array(elem, _) => depth > 16 || open_ended(p, elem, depth + 1),
        Type::Record(r) => {
            let rec = &p.records[r as usize];
            !rec.complete || depth > 16 || rec.fields.iter().any(|f| open_ended(p, f.ty, depth + 1))
        }
        _ => false,
    }
}

/// The size in bytes of the array `arr` (the operand of the `&` an array decays through),
/// where it is a member of a structure that some other member follows and `es` is the size
/// of its elements: an element of it that is accessed (`s.a[i]`, `p->a[i].m`) lies within
/// it.  `a[i]` is `*(a + i)`, and pointer arithmetic on a pointer to an element of an array
/// object stays within that array or one past its end, the result one past the end not to
/// be dereferenced (C11 6.5.6p8); "an array subscript is out of range, even if an object is
/// apparently accessible with the given subscript" is undefined (J.2).  So where the access
/// is defined it is within the array, which is what `check_bounds` then assumes, a condition
/// for defined behaviour (it restricts the executions compared, never what the binary must
/// do in one).  GCC relies on it: in `s.a[s.n].x = v; s.n++;` it keeps `s.n` in a register
/// across the store, `s.a[s.n]` being no part of `s.n` (#98).
///
/// Not for a trailing array (no member after it), which GCC and clang treat as possibly
/// flexible (`-fstrict-flex-arrays=0`, their default: the struct hack), nor for a member of
/// a union, nor for an array of unknown size; nor where the pointer does not step by whole
/// elements (a cast between: `(char *)s.a + k` is left as it was).
fn inner_array_size(p: &Program, arr: &Expr, es: u32) -> Option<u32> {
    let EK::Member(rec, off) = &arr.kind else { return None };
    let Type::Array(elem, Some(n)) = *p.ty(p.unqual(arr.ty)) else {
        return None;
    };
    let size = p.size_of(arr.ty)?;
    if es == 0 || p.size_of(elem)? != es || n.checked_mul(es)? != size || size == 0 {
        return None;
    }
    let Type::Record(r) = *p.ty(p.unqual(rec.ty)) else {
        return None;
    };
    let rec = &p.records[r as usize];
    // (A member after the array: one at or past its end that has storage.)
    let end = off.checked_add(size)?;
    let followed = rec
        .fields
        .iter()
        .any(|f| f.offset >= end && (f.bits.is_some_and(|(_, w)| w > 0) || p.size_of(f.ty).is_some_and(|s| s > 0)));
    // (The lanes of a GNU vector are never a flexible array: a subscript out of range
    // is undefined, as GCC documents.)
    (!rec.is_union && rec.complete && (followed || rec.vector)).then_some(size)
}

/// The type an access path starts from: for `p->a.b[i]` the type `p` points to, for a
/// declared object its declared type.
pub(crate) fn access_base(e: &Expr) -> TypeId {
    match &e.kind {
        EK::Member(b, _) | EK::BitField(b, ..) => access_base(b),
        EK::Deref(ptr) => {
            let mut q: &Expr = ptr;
            while let EK::PtrAdd(inner, ..) = &q.kind {
                q = inner;
            }
            match &q.kind {
                EK::Addr(inner) => access_base(inner),
                _ => e.ty,
            }
        }
        _ => e.ty,
    }
}

/// Where the lvalue lies in the object its access path starts from (see `access_base`), if
/// the path is made of members only.
fn access_offset(e: &Expr) -> Option<u32> {
    match &e.kind {
        EK::Member(b, off) => Some(access_offset(b)? + off),
        EK::BitField(..) => None,
        EK::Deref(ptr) => match &ptr.kind {
            // (`a[i].m` for a pointer `a`: the path starts at `a[i]`.  An element of an
            // array that is itself on the path, `p->a[i]`, is at no known place.)
            EK::PtrAdd(..) => access_base_deref(e).is_some_and(|d| std::ptr::eq(d, e)).then_some(0),
            EK::Addr(inner) => access_offset(inner),
            _ => Some(0),
        },
        _ => Some(0),
    }
}

/// The dereference an access path starts from (the expression whose type `access_base`
/// gives), if it starts from one: for `p->a.b[i]`, `*p`.
fn access_base_deref(e: &Expr) -> Option<&Expr> {
    match &e.kind {
        EK::Member(b, _) | EK::BitField(b, ..) => access_base_deref(b),
        EK::Deref(ptr) => {
            let mut q: &Expr = ptr;
            while let EK::PtrAdd(inner, ..) = &q.kind {
                q = inner;
            }
            match &q.kind {
                EK::Addr(inner) => access_base_deref(inner),
                _ => Some(e),
            }
        }
        _ => None,
    }
}

/// The global an access path starts from by name, if it starts from one (`g.a.b[i]`).
fn access_global(e: &Expr) -> Option<u32> {
    match &e.kind {
        EK::Member(b, _) | EK::BitField(b, ..) => access_global(b),
        EK::Deref(ptr) => {
            let mut q: &Expr = ptr;
            while let EK::PtrAdd(inner, ..) = &q.kind {
                q = inner;
            }
            match &q.kind {
                EK::Addr(inner) => access_global(inner),
                _ => None,
            }
        }
        EK::Global(g) => Some(*g),
        _ => None,
    }
}

/// The bytes of the object an access path starts from (see `access_base`) within which
/// the lvalue lies, counted from the start of that object: its own bytes for a path of
/// members only, and for an element of an array member the extent of that array (GCC
/// takes a subscript to stay within an array that another member follows, and never to
/// reach below the array's start; an array at the end of its structure may run on).
fn access_span(p: &Program, e: &Expr) -> Option<(u32, u32)> {
    let whole = |t: TypeId| p.size_of(t).filter(|&n| n > 0).unwrap_or(u32::MAX);
    match &e.kind {
        EK::Member(b, off) => {
            let (lo, _) = access_span(p, b)?;
            let lo = lo.checked_add(*off)?;
            Some((lo, lo.saturating_add(whole(e.ty))))
        }
        EK::BitField(b, off, bit, w) => {
            let (lo, _) = access_span(p, b)?;
            let lo = lo.checked_add(*off)?;
            Some((lo, lo.saturating_add((*bit as u32 + *w as u32).div_ceil(8))))
        }
        EK::Deref(ptr) => match &ptr.kind {
            EK::PtrAdd(..) => {
                let mut q: &Expr = ptr;
                while let EK::PtrAdd(inner, ..) = &q.kind {
                    q = inner;
                }
                match &q.kind {
                    EK::Addr(arr) => {
                        let (lo, hi) = access_span(p, arr)?;
                        let es = p.size_of(e.ty).unwrap_or(0);
                        // (A row of an array of arrays lies in that array, with its elements.)
                        let row = matches!(&arr.kind, EK::Deref(q) if matches!(q.kind, EK::PtrAdd(..)));
                        let bounded = matches!(ptr.kind, EK::PtrAdd(ref inner, ..) if matches!(inner.kind, EK::Addr(_)))
                            && (row || inner_array_size(p, arr, es).is_some());
                        Some((lo, if bounded { hi } else { u32::MAX }))
                    }
                    _ => Some((0, whole(e.ty))),
                }
            }
            EK::Addr(inner) => access_span(p, inner),
            _ => Some((0, whole(e.ty))),
        },
        _ => Some((0, whole(e.ty))),
    }
}

/// Where the path of the lvalue has a subscript of an array on it (`p->v[i].a`,
/// `g.a[i]`): the type of the element subscripted last, and the place of the lvalue in it
/// if members only lead there (see `Via::inner`).
fn access_inner(e: &Expr) -> Option<(TypeId, Option<u32>)> {
    match &e.kind {
        EK::Member(b, off) => access_inner(b).map(|(t, o)| (t, o.map(|o| o + off))),
        EK::BitField(b, ..) => access_inner(b).map(|(t, _)| (t, None)),
        EK::Deref(ptr) => {
            let mut q: &Expr = ptr;
            let mut stepped = false;
            while let EK::PtrAdd(inner, ..) = &q.kind {
                (q, stepped) = (inner, true);
            }
            match &q.kind {
                EK::Addr(_) if stepped => Some((e.ty, Some(0))),
                EK::Addr(inner) => access_inner(inner),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The union an access path goes through: the type of the union one of whose members the
/// lvalue is or lies in (`u->m`, `s->u.m.k`, `u->a[i]`, a member of an anonymous union).
/// Of several, the one nearest the start of the path, which holds the others.
///
/// GCC gives such an access the alias set of that union (its documented extension: a
/// union may be read through another member than the one last stored, where the access
/// is made through the union type), so it conflicts with an access of the type of any
/// member the union holds, at any depth.  clang gives it no type at all.  An access
/// through a pointer to a member (`int *q = &u->i; *q`) goes through no union: both
/// compilers read it by its own type.
pub(crate) fn access_union(p: &Program, e: &Expr) -> Option<TypeId> {
    match &e.kind {
        EK::Member(b, off) | EK::BitField(b, off, ..) => access_union(p, b).or_else(|| {
            let t = p.unqual(b.ty);
            let Type::Record(r) = p.ty(t) else { return None };
            let rec = &p.records[*r as usize];
            if rec.is_union {
                return Some(t);
            }
            // A member of an anonymous union of the structure (the outermost such union).
            let mut found = None;
            for (i, f) in rec.fields.iter().enumerate() {
                if f.offset != *off {
                    continue;
                }
                let mut at = rec.anon.iter().rposition(|a| (a.start..a.end).contains(&i));
                while let Some(k) = at {
                    if rec.anon[k].union {
                        found = Some(p.unqual(rec.anon[k].ty));
                    }
                    at = rec.anon[k].parent;
                }
            }
            found
        }),
        EK::Deref(ptr) => {
            let mut q: &Expr = ptr;
            while let EK::PtrAdd(inner, ..) = &q.kind {
                q = inner;
            }
            match &q.kind {
                EK::Addr(inner) => access_union(p, inner),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Does the union (or structure) `r` hold, at any depth, a member of class `c`, an
/// element of an array member included?  Such a member's type is in the alias set GCC
/// gives the union.  A bit-field is not (GCC keeps an `unsigned *` apart from a union
/// whose only `unsigned` member is a bit-field, whatever its width), and a member of
/// character type does not stand for every type (`typeless` says where one does).
fn union_holds_class(p: &Program, r: u32, c: Class, depth: u32) -> bool {
    p.records[r as usize]
        .fields
        .iter()
        .filter(|f| f.bits.is_none())
        .any(|f| match record_of(p, f.ty) {
            Some(inner) => depth >= 16 || union_holds_class(p, inner, c, depth + 1),
            None => {
                let fc = class(p, strip_arrays(p, f.ty));
                fc == c || fc == Class::Other
            }
        })
}

/// Does the record `r` hold, at any depth, a member of the structure or union type `inner`?
fn record_holds_record(p: &Program, r: u32, inner: u32, depth: u32) -> bool {
    p.records[r as usize].fields.iter().any(|f| {
        record_of(p, f.ty).is_some_and(|x| {
            p.records_may_match(x, inner) || depth >= 16 || record_holds_record(p, x, inner, depth + 1)
        })
    })
}

/// May an access GCC reads with the alias set of the union `u` (see `access_union`) touch
/// a declared object of type `d`, as GCC's alias sets have it?  Yes where the union holds
/// a member of the object's type (for a scalar or an array of scalars, of its class), where
/// the object holds the union, and where the union is one GCC gives the alias set of a
/// character type (GCC 14.3 and later, in any unit: `Program::typeless_somewhere`).
/// (Measured with GCC 16: `g = 1; u->f = 0; return g;` reads `g` again
/// for `long g` and a union of a `long` and a `float`, and not for `int g`, nor for a
/// structure `g` the union has no member of.)
fn union_reaches(p: &Program, u: TypeId, d: TypeId) -> bool {
    let Some(r) = record_of(p, u) else { return true };
    if (p.typeless_somewhere() && p.typeless(u)) || may_contain(p, d, p.unqual(u)) {
        return true;
    }
    match record_of(p, d) {
        Some(inner) => record_holds_record(p, r, inner, 0),
        None => {
            let c = class(p, strip_arrays(p, d));
            matches!(c, Class::Char | Class::Other) || union_holds_class(p, r, c, 0)
        }
    }
}

/// The unions an object of type `t` holds, at any depth (`t` itself if it is one).
fn unions_in(p: &Program, t: TypeId, depth: u32, out: &mut Vec<TypeId>) {
    let t = strip_arrays(p, t);
    let Type::Record(r) = p.ty(t) else { return };
    let rec = &p.records[*r as usize];
    if rec.is_union && !out.contains(&t) {
        out.push(t);
    }
    for a in rec.anon.iter().filter(|a| a.union) {
        let t = p.unqual(a.ty);
        if !out.contains(&t) {
            out.push(t);
        }
    }
    if depth < 16 {
        for f in &rec.fields {
            unions_in(p, f.ty, depth + 1, out);
        }
    }
}

/// A member access through a pointer implies a structure of type `t` there (a claim, see
/// `CExec::lvalue`).  May an access through one of the unions it holds touch a declared
/// object of type `d` all the same?  `gcc`: as GCC reads it (`union_reaches`); otherwise
/// as clang does too, which gives an access through a union no type, so that it may touch
/// an object of any type.
fn claim_reaches(p: &Program, t: TypeId, d: TypeId, gcc: bool) -> bool {
    let mut unions = Vec::new();
    unions_in(p, t, 0, &mut unions);
    unions.iter().any(|&u| !gcc || union_reaches(p, u, d))
}

/// Does a declared object of type `d` hold a union, where clang's reading counts
/// (`!gcc`)?  clang gives an access through a union no type, so an access of any type
/// may touch such an object as far as the types go (`gu.i = 1; *p = 0; return gu.i;`
/// reads `gu.i` again whatever `p` points to; GCC does so only for the types of the
/// union's members, which `may_hold` already lets in).
fn open_union(p: &Program, d: TypeId, gcc: bool) -> bool {
    // (And a bit-field, which clang gives no type either.)
    !gcc && holds_untyped(p, d, 0)
}

/// Is every unit of the program one GCC is known to have built with strict aliasing (see
/// `CExec::in_gcc_units`)?  For rules about a declared object and an access, which may be
/// made in two units.
fn gcc_everywhere(p: &Program) -> bool {
    !p.unit_gcc_aliasing.is_empty() && p.unit_gcc_aliasing.iter().all(|&g| g)
}

/// Functions of the C library that compute a value from their arguments and the memory they
/// read, and change nothing (what GCC declares them with, `pure` or `const`; clang knows
/// them as `readonly`), each with what a result that relies on it says it assumes.
///
/// A hosted program's compiler calls such a function once where the source calls it twice
/// with the same arguments over the same memory (`n = strlen(w); ... memcpy(b, w,
/// strlen(w))` makes one call), and the source is read the same way: a second call is given
/// the value of the first when the arguments are the same terms, nothing has been stored to
/// memory since the first returned (by either side's count of stores, `Mem::stores`, which a
/// join of two arms that stored anything raises), and every event since is such a call.
/// Sound because the C standard specifies each of these as a function of those inputs
/// alone (C11 7.24 for the string functions: none of them writes, and only their arguments
/// and the bytes they read determine the result; 7.4 for the character functions, whose
/// result also depends on the locale, which only a call can change): two calls between
/// which none of their inputs can have changed return the same value.  The first call is
/// still compared as a call; only the program's own definition of one of these names is not
/// the library's, and its calls are always compared one for one, but for a `strlen` that
/// callers compiled for a hosted program take for the library's (`CEnv::is_library`, an
/// assumption the result names unless the definition is proved to be the library's).  (The
/// binary that does call
/// twice is given the first value for the second call on the same terms: see
/// `verify::pure_repeat`.)
/// Does the C side give a call of the library's function `name` a meaning of its own where
/// the call is read as the library's (`CEnv::library_here`): its effects on memory, its
/// value, a second call taken for the first?  (What a hosted program's compiler may rely
/// on, whether or not the call is read so.)
pub(crate) fn library_meaning_known(name: &str) -> bool {
    PURE_LIBRARY.iter().any(|p| p.0 == name)
        || matches!(
            name,
            "memcpy" | "memmove" | "memset" | "strncpy" | "strncat" | "strcpy" | "strcat" | "sprintf" | "snprintf"
        )
}

pub const PURE_LIBRARY: &[(&str, &str)] = &[
    ("strlen", "strlen: the same length for the same unchanged string"),
    ("strnlen", "strnlen: the same length for the same unchanged string"),
    ("strcmp", "strcmp: the same result for the same unchanged strings"),
    ("strncmp", "strncmp: the same result for the same unchanged strings"),
    (
        "strcasecmp",
        "strcasecmp: the same result for the same unchanged strings",
    ),
    (
        "strncasecmp",
        "strncasecmp: the same result for the same unchanged strings",
    ),
    ("memcmp", "memcmp: the same result for the same unchanged bytes"),
    ("bcmp", "bcmp: the same result for the same unchanged bytes"),
    ("strchr", "strchr: the same result for the same unchanged string"),
    ("strrchr", "strrchr: the same result for the same unchanged string"),
    ("memchr", "memchr: the same result for the same unchanged bytes"),
    ("strstr", "strstr: the same result for the same unchanged strings"),
    ("strspn", "strspn: the same result for the same unchanged strings"),
    ("strcspn", "strcspn: the same result for the same unchanged strings"),
    ("strpbrk", "strpbrk: the same result for the same unchanged strings"),
    ("isalnum", "isalnum: the same result for the same character"),
    ("isalpha", "isalpha: the same result for the same character"),
    ("iscntrl", "iscntrl: the same result for the same character"),
    ("isdigit", "isdigit: the same result for the same character"),
    ("isgraph", "isgraph: the same result for the same character"),
    ("islower", "islower: the same result for the same character"),
    ("isprint", "isprint: the same result for the same character"),
    ("ispunct", "ispunct: the same result for the same character"),
    ("isspace", "isspace: the same result for the same character"),
    ("isupper", "isupper: the same result for the same character"),
    ("isxdigit", "isxdigit: the same result for the same character"),
    ("tolower", "tolower: the same result for the same character"),
    ("toupper", "toupper: the same result for the same character"),
];

/// What a result that relies on the library's `strcmp` with an empty string returning the
/// difference of the first bytes says it assumes (see `CExec::call`'s `strcmp`).
pub const STRCMP_EMPTY: &str =
    "strcmp with an empty string returns the first byte of the other, negated when the empty one comes first";

/// What a result of a freestanding program that relies on `memcpy`, `memmove` or `memset`
/// returning its destination says it assumes (see `CExec::call`'s `returns_dest`).
/// The name an `inline_mem` entry has for an object an initialiser clears or gives constants
/// (see `CExec::init_object`): a binary call of `memset` with its length may be it.
pub(crate) const ZERO_INIT: &str = "<zero init>";

/// The name an `inline_mem` entry has for a local GCC fills under
/// `-ftrivial-auto-var-init=` where the source does not (`Func::auto_filled`, see
/// `CExec::enter`): a binary call of `memset` with its length, made at any time after
/// the function is entered, may be that fill.
pub(crate) const AUTO_FILL: &str = "<auto fill>";

/// Is `name` that of an `inline_mem` entry for a fill of a local, not a call the source
/// made (`ZERO_INIT`, `AUTO_FILL`)?
pub(crate) fn is_local_fill(name: &str) -> bool {
    name == ZERO_INIT || name == AUTO_FILL
}

const FREESTANDING_MEMCPY: &str = "memcpy returns its destination (freestanding)";
const FREESTANDING_MEMMOVE: &str = "memmove returns its destination (freestanding)";
const FREESTANDING_MEMSET: &str = "memset returns its destination (freestanding)";

/// The argument of a call of the C library's `name` with `n` arguments that the function
/// converts to a character before it uses it, so that only its low byte makes a difference.
///
/// C11 7.24.6.1 (`memset`), 7.24.5.1 (`memchr`) and K.3.7.4.1 (`memset_s`) convert `c` to
/// `unsigned char`; 7.24.5.2 and 7.24.5.5 (`strchr`, `strrchr`) convert it to `char`, an
/// 8-bit type whose value the low byte decides (unsigned under the AAPCS, and GCC and clang
/// convert to a signed one modulo 256 as well); the run-time ABI's `__aeabi_memset(dest, n,
/// c)` is `memset` with its last two arguments swapped.  Two values with the same low byte are therefore the same argument
/// to each of these functions: the call does the same thing and returns the same value for
/// either, so comparing the low byte alone at the call (`Event::arg_masks`) proves no binary
/// equal that a full comparison would reject for a reason the callee could observe.  Clang
/// passes `(unsigned char)c` (`uxtb`) and GCC and clang fold `memset(p, 0x100, n)` to a fill
/// of zero.  A binary that passes another byte is still compared on that byte and rejected.
/// Only for the library function of a hosted program (C11 7.1.3: the names are reserved),
/// never one the program defines (other than `CEnv::is_library`'s), whose code may read
/// every bit; a freestanding compiler makes no such conversion (`-ffreestanding` implies
/// `-fno-builtin`), so a freestanding call keeps the full comparison.
pub(crate) fn byte_arg(name: &str, n: usize) -> Option<usize> {
    match (name, n) {
        ("memset" | "memchr", 3) | ("strchr" | "strrchr", 2) => Some(1),
        ("memset_s", 4) | ("__aeabi_memset" | "__aeabi_memset4" | "__aeabi_memset8", 3) => Some(2),
        _ => None,
    }
}

/// The barrier before the write of a compare-and-exchange (made only where it exchanges): the
/// binary may make it there (clang) or before the read of the object (GCC, which then makes
/// it whatever the comparison finds), see `verify`.
pub const FLEXIBLE_FENCE: &str = "asm:dmb~";

/// The functions of `PURE_LIBRARY` again, with what a result that relies on their writing no
/// memory says it assumes.
///
/// A call of one of them in a hosted program that does not define it leaves world memory,
/// and every byte of the locals it can reach, as they were (`Event::keeps_world`): a value
/// the binary loaded before the call may be used after it (GCC keeps `webusb_https_url` in a
/// register across `strlen(webusb_https_url)`, where the source reads it again).  Sound for
/// the reason `PURE_LIBRARY` is: the C standard gives none of these functions a side effect
/// (C11 7.24.4, 7.24.5, 7.24.6.3 and 7.4: they compute a value from their arguments and the
/// bytes they read, and write nothing), and GCC and clang declare them so (`pure`).  The call
/// is still compared as a call, with its arguments; a function the program defines itself
/// under one of these names is a call to that code, which may write anything, and is never
/// read this way (`as_library`), but for one its callers take for the library's
/// (`CEnv::is_library`).
pub(crate) const PURE_WRITES_NOTHING: &[(&str, &str)] = &[
    ("strlen", "strlen writes no memory"),
    ("strnlen", "strnlen writes no memory"),
    ("strcmp", "strcmp writes no memory"),
    ("strncmp", "strncmp writes no memory"),
    ("strcasecmp", "strcasecmp writes no memory"),
    ("strncasecmp", "strncasecmp writes no memory"),
    ("memcmp", "memcmp writes no memory"),
    ("bcmp", "bcmp writes no memory"),
    ("strchr", "strchr writes no memory"),
    ("strrchr", "strrchr writes no memory"),
    ("memchr", "memchr writes no memory"),
    ("strstr", "strstr writes no memory"),
    ("strspn", "strspn writes no memory"),
    ("strcspn", "strcspn writes no memory"),
    ("strpbrk", "strpbrk writes no memory"),
    ("isalnum", "isalnum writes no memory"),
    ("isalpha", "isalpha writes no memory"),
    ("iscntrl", "iscntrl writes no memory"),
    ("isdigit", "isdigit writes no memory"),
    ("isgraph", "isgraph writes no memory"),
    ("islower", "islower writes no memory"),
    ("isprint", "isprint writes no memory"),
    ("ispunct", "ispunct writes no memory"),
    ("isspace", "isspace writes no memory"),
    ("isupper", "isupper writes no memory"),
    ("isxdigit", "isxdigit writes no memory"),
    ("tolower", "tolower writes no memory"),
    ("toupper", "toupper writes no memory"),
];

/// The name of the unknown a call leaves in `n` bytes at offset `off` of the local `name`
/// (event `k`).  The width is part of the name: the same bytes may be one word on one path
/// and single bytes on another (a call that writes only part of the object, bytes the
/// program left indeterminate), and one name stands for one unknown of one width.
fn esc_name(k: usize, name: &str, off: u32, n: u8) -> String {
    if n == 4 {
        format!("esc{k}:{name}+{off}")
    } else {
        format!("esc{k}:{name}+{off}:{n}")
    }
}

/// Most steps forward `CExec::forward` remembers.
const MAX_FORWARD: usize = 16;
/// How many byte ranges known to lie in one object a path keeps (`CExec::spans`): each costs
/// a condition per object the path names.
const MAX_SPANS: usize = 64;

/// Most pieces of world memory `CExec::world_outside` keeps across a copy into the world.
const MAX_OUTSIDE: usize = 32;

/// Most loads of world memory `CExec::loaded` remembers.
const MAX_LOADED: usize = 16;

/// What the `size` bytes at `a` hold after a call of `memcpy`, `memmove` or `memset` that
/// writes the range [dst, dst + n), given what they held before it (`before`) and what
/// memory after the call holds there (`after`): each byte the range covers is `after`'s,
/// every other one `before`'s.  The test is exact for every value of the operands (none is
/// assumed): the byte at `x` is in the range when `x - dst < n`, addresses taken modulo 2^32
/// as the range is (an empty range covers nothing).  See `CExec::world_outside`.
pub(crate) fn outside_value(ctx: &mut Ctx, a: T, size: u8, before: T, after: T, dst: T, n: T) -> T {
    let dst = ctx.tm.resize(dst, 32, false);
    let n = ctx.tm.resize(n, 32, false);
    let mut v: Option<T> = None;
    for i in 0..size {
        let x = ctx.tm.add_const(a, i as u64);
        let d = ctx.tm.sub(x, dst);
        let hit = ctx.tm.ult(d, n);
        let b0 = ctx.tm.extract(before, i * 8, 8);
        let b1 = ctx.tm.extract(after, i * 8, 8);
        let b = ctx.tm.ite(hit, b1, b0);
        v = Some(match v {
            None => b,
            Some(lo) => ctx.tm.concat(b, lo),
        });
    }
    v.expect("a piece of at least one byte")
}

/// Accesses remembered per path for the aliasing rules.
const MAX_ACCESSES: usize = 96;
/// The most ordinary accesses `CExec::plain_terms` keeps.
const MAX_PLAIN_TERMS: usize = 64;

/// Does one of the ordinary accesses `plain` (see `CExec::plain_terms`) cover the `size` bytes
/// at `addr`?  Decided on the terms: the same base at a constant offset.
pub(crate) fn covers(ctx: &mut Ctx, plain: &[(T, u32, bool)], addr: T, size: u32) -> bool {
    (plain.iter()).any(|&(pa, ps, _)| {
        ctx.tm.const_diff(addr, pa).is_some_and(|d| {
            let d = d as u32 as i32 as i64;
            d >= 0 && d + size as i64 <= ps as i64
        })
    })
}

/// Bounds of the object an lvalue belongs to: (base address, size in bytes).
type Bounds = Option<(T, u32)>;

/// Slot numbers below `first` are the function's own local indices. The remaining
/// numbers name individual volatile scalar members, even at offset zero. Keep
/// them distinct both from their enclosing object and from each other.
#[derive(Clone, Default)]
pub(crate) struct RtMembers {
    first: u32,
    fields: std::rc::Rc<[(u32, u32)]>,
}

impl RtMembers {
    /// A direct scalar member of a local structure. A union (including an
    /// anonymous one flattened by the parser) can have overlapping members.
    fn member(p: &Program, mut lv: &Expr) -> Option<(u32, u32)> {
        if !matches!(lv.kind, EK::Member(..)) || !p.is_scalar(lv.ty) {
            return None;
        }
        let size = p.size_of(lv.ty)?;
        let mut off = 0u32;
        while let EK::Member(base, at) = &lv.kind {
            let Type::Record(r) = *p.ty(base.ty) else { return None };
            let r = &p.records[r as usize];
            if r.is_union || r.anon.iter().any(|a| a.union) {
                return None;
            }
            off = off.checked_add(*at)?;
            lv = base;
        }
        let EK::Local(i) = lv.kind else { return None };
        if p.align_of(lv.ty) < size || !off.is_multiple_of(size) || off.checked_add(size)? > p.size_of(lv.ty)? {
            return None;
        }
        Some((i, off))
    }

    /// Add members only for objects used exclusively through direct scalar
    /// member accesses. In particular, taking the address of *any* part of the
    /// object excludes all of it, even if it only escapes after the first return.
    pub(crate) fn collect(p: &Program, f: &Func, cands: &mut Vec<(u32, u8)>) -> Self {
        fn walk(p: &Program, e: &Expr, fields: &mut Vec<((u32, u32), u8)>, other: &mut HashSet<u32>) {
            if let EK::Load(lv) | EK::Assign(lv, _) | EK::AssignOp(lv, ..) = &e.kind
                && let Some(place) = RtMembers::member(p, lv)
            {
                if p.is_volatile(lv.ty)
                    && let Some(n @ (1 | 2 | 4)) = p.size_of(lv.ty)
                {
                    fields.push((place, n as u8));
                }
                if let EK::Assign(_, rhs) | EK::AssignOp(_, rhs, _) = &e.kind {
                    walk(p, rhs, fields, other);
                }
                return;
            }
            if let EK::Local(i) = e.kind {
                other.insert(i);
            }
            for c in e.children() {
                walk(p, c, fields, other);
            }
        }
        let mut fields = Vec::new();
        let mut other = HashSet::new();
        for e in f.body.iter().flat_map(Body::exprs) {
            walk(p, e, &mut fields, &mut other);
        }
        fields.retain(|&((i, _), _)| !other.contains(&i));
        fields.sort_unstable();
        fields.dedup();
        let first = f.locals.len() as u32;
        let mut places = Vec::new();
        for (place, size) in fields {
            cands.push((first + places.len() as u32, size));
            places.push(place);
        }
        Self {
            first,
            fields: places.into(),
        }
    }

    /// A slot's source local and byte offset into that local.
    pub(crate) fn place(&self, slot: u32) -> (u32, u32) {
        slot.checked_sub(self.first)
            .and_then(|j| self.fields.get(j as usize).copied())
            .unwrap_or((slot, 0))
    }

    fn slot(&self, p: &Program, lv: &Expr) -> Option<u32> {
        if let EK::Local(i) = lv.kind {
            return Some(i);
        }
        let place = Self::member(p, lv)?;
        self.fields.binary_search(&place).ok().map(|j| self.first + j as u32)
    }

    pub(crate) fn name(&self, f: &Func, slot: u32) -> String {
        let (i, off) = self.place(slot);
        let name = f.locals.get(i as usize).map_or("?", |l| &*l.name);
        if i == slot {
            name.to_string()
        } else {
            format!("{name}+{off}")
        }
    }
}

/// A local of the function under verification at a call that may return twice:
/// (slot, size in bytes, value at the call, value after the return).
pub type RtLocal = (u32, u8, T, T);

/// Bits of `CExec::divides`.
pub(crate) const DIV_UNSIGNED: u8 = 1;
pub(crate) const DIV_SIGNED: u8 = 2;
pub(crate) const DIV_WIDE: u8 = 4;
/// A division wider than 32 bits (`DIV_WIDE`), unsigned and signed.
pub(crate) const DIV_WIDE_UNSIGNED: u8 = 8;
pub(crate) const DIV_WIDE_SIGNED: u8 = 16;

pub(crate) fn division_kind(w: u8, signed: bool) -> u8 {
    match (w > 32, signed) {
        (true, true) => DIV_WIDE | DIV_WIDE_SIGNED,
        (true, false) => DIV_WIDE | DIV_WIDE_UNSIGNED,
        (false, true) => DIV_SIGNED,
        (false, false) => DIV_UNSIGNED,
    }
}

/// Follow only the projections of this place. Loads in its operands
/// (including the initializer of a compound literal) are separate accesses.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PlaceUse {
    Access,
    Address,
    RawAddress,
}

#[derive(Clone)]
pub struct CExec<'a> {
    pub env: &'a CEnv<'a>,
    /// Values of r4-r11 at the entry of the function under verification.
    pub(crate) register_inputs: Option<[T; 8]>,
    /// The file-scope register variables read while that function runs hold those values at
    /// every point of its run, in the functions it calls too (`results::RegUse::held`).
    pub(crate) registers_held: bool,
    /// The registers the unit of that function keeps for file-scope register variables
    /// (`Func::file_regs`), with their values at its entry: what every call it makes is
    /// made with (`Event::regs`).
    pub(crate) reserved: Vec<(u8, T)>,
    /// Value of LR at the entry of the function under verification.
    pub(crate) return_address: Option<T>,
    pub mem: Mem,
    pub events: Vec<Event>,
    /// The final event on this path is a failed Rust runtime check.
    pub(crate) rust_panicked: bool,
    /// Values the path declassifies (`__cverif_declassify`, the `DECLASSIFY` of `cverif.h`),
    /// each with the path condition where it does (see `ct::Checker::declassify`).
    pub declassified: Vec<(T, Vec<T>)>,
    /// Calls that may return twice, made from an activation that has since ended: (index of
    /// the event, number of events made when the activation ended).  A second return after
    /// that is undefined (C11 7.13.2.1p2).
    pub rt_ended: Vec<(usize, usize)>,
    /// The path ended by running off the end of a `naked` function.
    pub fell_off: bool,
    /// A call of the library's `strchr`, `strrchr` or `memchr` is given its two outcomes as
    /// two paths (see `searched_at`).  Not in a constant-time check, where which outcome
    /// the call has is a decision on what it read, made by the binary's branch on its value:
    /// with the outcomes on paths of their own, that branch would be on no unknown.
    pub(crate) search_split: bool,
    /// Such calls made from activations still running: (index of the event, depth).
    rt_open: Vec<(usize, usize)>,
    /// After such a call the path reads (`false`) or writes (`true`) a volatile local.
    /// Unlike other locals it has, after the second return, the value last stored: not the
    /// one of the first return. Some(slot) if modelled (see `rt_model`), None otherwise.
    pub rt_volatile: Vec<(Option<u32>, bool)>,
    /// Locals of the function under verification whose value at a second return is the value
    /// they have when the later call jumps back, on both sides (see `verify::RtPath`):
    /// (slot, size in bytes). Set by the verifier before the path runs.
    pub rt_model: std::rc::Rc<[(u32, u8)]>,
    /// Locals that may be worth modelling so (volatile, or assigned somewhere besides their
    /// declaration): their values are recorded at the calls that may return twice.
    pub rt_cands: std::rc::Rc<[(u32, u8)]>,
    pub(crate) rt_members: RtMembers,
    /// The values of the modelled locals are recorded at every call, not only after a call
    /// that may return twice on this path: the path starts inside a loop, after such a call
    /// made in an earlier iteration.
    pub rt_watch_all: bool,
    /// A call that may return twice was made by the function under verification itself.
    rt_seen: bool,
    /// The kinds of integer division (`/`, `%`) the path made: `DIV_UNSIGNED` and
    /// `DIV_SIGNED` for operands of at most 32 bits, `DIV_WIDE` for wider ones.  (Only says
    /// which contracts a routine the binary calls for it is tried against: see
    /// `verify::division_call`.)
    pub(crate) divides: u8,
    /// The path only needs to reach the first such call (see `verify::rt_probe`): it stops
    /// there.
    pub rt_probe: bool,
    /// Locals of the function under verification assigned since the last such call.  One
    /// that is not volatile has an indeterminate value after a second return to that call
    /// or to an earlier one (C11 7.13.2.1p3): its frame cell need not hold its value then.
    rt_dirty: Vec<u32>,
    /// Calls of the C library's pure functions made on this path (see `PURE_LIBRARY`): the
    /// index of the event and the counts of stores to memory when it returned (world memory,
    /// private objects).
    pure_calls: Vec<(usize, u64, HashMap<T, u64>)>,
    /// Values of calls of the C library's pure functions this segment starts with (see
    /// `carry_pure`): name, arguments, value, and the counts of stores to memory when the
    /// segment started.
    #[allow(clippy::type_complexity)]
    pure_carried: Vec<(String, Vec<T>, T, u64, HashMap<T, u64>)>,
    /// The next event is a call of a library function that writes only this range of a local
    /// (see `Event::keeps_world`): (destination, length), with no length for one that writes
    /// from the destination on to at most the end of the local (see `string_into_local`).
    pending_range: Option<(T, Option<T>)>,
    /// The next event is a call of one of the C library's pure functions (see
    /// `PURE_WRITES_NOTHING`): it writes no memory at all.
    pending_pure: bool,
    /// The next event is a call of a function of the program whose source stores only in
    /// these locals of the caller, besides its own objects (see `written_locals`): world
    /// memory and every other local it can reach are as they were after it.
    pending_locals: Option<Vec<T>>,
    /// The call being made has a meaning the C library gives its name (see
    /// `CEnv::library_here`): `Event::library`.
    pending_library: bool,
    /// A call of the hosted `free`, with whether its build options are unknown (#293).
    pending_free: Option<bool>,
    /// The next event is a call of `memcpy`, `memmove`, `memset` or `strncpy` whose
    /// destination is not in a local (see `keep_statics`): (destination, length).
    pending_world: Option<(T, T)>,
    /// The next event is a call of a string copy, concatenation or formatting function into
    /// memory of the world that writes only bytes of the range [start, start + length) (see
    /// `string_into_world`): (start, length).
    pending_string: Option<(T, T)>,
    /// Pieces of world memory this path loaded through ordinary lvalues (see `note_access`):
    /// (epoch of world memory at the load, address, size), the most recent `MAX_LOADED`.  A
    /// copy into the world keeps those of the current epoch outside its range (see
    /// `world_outside`), as it keeps the pieces stored to.
    loaded: Vec<(u32, T, u8)>,
    /// In a trial under the allocator contracts: fresh objects and the
    /// incoming pointers whose accesses must be apart from them.
    allocations: Vec<alloc::Allocation>,
    /// The fixed-size malloc block being initialized in an allocator
    /// trial. Every event ends this tracking unless explicitly renewed.
    private_malloc: Option<(T, u32)>,
    pointer_inputs: Vec<T>,
    /// Memory and call counts immediately after a malloc that the binary
    /// may have combined with a memset. See fold_zero_fill.
    pending_malloc: Option<(Observed, u64)>,
    /// Pointers formed on this path by a step forward of a constant from another (`p + 3`,
    /// `&p->m`): (the operand, the result), the most recent `MAX_FORWARD`.  Pointer
    /// arithmetic stays within an object that does not wrap around the end of the address
    /// space (C11 6.5.6p8, see `no_wrap`), so the result lies above the operand (a step of
    /// PTRDIFF_MAX bytes or more leaves every object, whatever is assumed of it); that is
    /// assumed, as a condition for defined behaviour, only where a copy into the world or a
    /// comparison needs it (see `world_outside`, `forward_compared`), not at every step,
    /// where the solver would carry it.
    forward: Vec<(T, T)>,
    /// Pointers formed on this path, as values, by pointer arithmetic on another (`p + 36`,
    /// `p - 8`, `p + n`): (the operand, the result), the most recent `MAX_FORWARD`.  The
    /// result is null exactly when the operand is (see `forward_compared`).
    steps: Vec<(T, T)>,
    /// Calls of `memcpy`, `memmove` and `memset` of a known length that the source made as
    /// the memory effect they are, instead of events: (number of events made before it,
    /// name, length). Also Rust byte comparisons that may call memcmp,
    /// and objects an initialiser clears, named `ZERO_INIT` (the
    /// stores are counted where calls are reordered, see `commute_pure`).
    pub(crate) inline_mem: Vec<(usize, &'static str, u64)>,
    /// Calls of the C library's `strlen`, `strcmp` and `memcmp` on string literals whose
    /// value the source computed itself instead of making the call (see `CExec::call`):
    /// (name, value).  A binary that does make such a call, on the same literals, gets the
    /// same value (see `verify::folded_string_call`).
    pub(crate) folded: Vec<(&'static str, T)>,
    /// Values of the modelled locals when a call is made: (event, [(local, value)]).
    pub rt_snaps: Vec<(usize, Vec<(u32, T)>)>,
    /// At each call that may return twice made by the function under verification:
    /// (event, [(local, size, value at the call, value after the return)]).  The candidates
    /// (`rt_cands`) are listed with both values the same; the modelled locals, on the path
    /// where the call returns a second time, with an unknown for the second.
    pub rt_locals: Vec<(usize, Vec<RtLocal>)>,
    /// Coverage points reached on this path.
    pub cov: Vec<u32>,
    frames: Vec<Frame>,
    prev: Vec<T>,
    activations: u32,
    /// Live variable-argument areas: base -> (position of the first word, number of words).
    va_areas: HashMap<T, (u32, u32)>,
    /// Constants without storage in the binary whose private copy has been initialised.
    consts_ready: HashSet<u32>,
    /// Private objects holding string literals that were not located in the image: base -> string index.
    pub str_bases: HashMap<T, u32>,
    /// Every local variable created on this path, live or not: base -> (size, alignment, name).
    pub local_shapes: HashMap<T, (u32, u32, String)>,
    /// Live local objects: base -> (size, name).
    objs: HashMap<T, (u32, String)>,
    /// Declared types of the local variables among them.
    obj_types: HashMap<T, TypeId>,
    /// Alignment of the objects that have one other than a word's: the binary must give an
    /// object whose address a callee receives a place aligned for its type.
    obj_aligns: HashMap<T, u32>,
    /// Those among them whose size is not a constant: base -> size in bytes.
    dyn_objs: HashMap<T, T>,
    /// Number of objects of dynamic size created on this path.
    dyn_count: u32,
    /// Objects of dynamic size the outermost activation starts with (a step from a cut point
    /// at which they are live).
    start_dyns: Vec<DynObj>,
    /// Live local objects whose address has been passed to an external function.
    escaped: Vec<T>,
    /// Targets of calls through pointers to unknown code: (index into `events`, pointer value).
    pub indirect: Vec<(usize, T)>,
    /// Functions (by index) whose calls are observable events although the source defines
    /// them: the binary calls their code, which is verified on its own (and, in a proof by
    /// induction over recursion, the function itself).
    pub opaque: std::sync::Arc<Vec<bool>>,
    /// Functions (by index) compared as calls that the binary's code enters past the test
    /// they make first (a piece of the function after the test, see `thumb::exec::entry_test`):
    /// where that test returns at once, their calls are followed (see `call`).
    pub entered_past: std::sync::Arc<Vec<bool>>,
    /// A call the compiler may have expanded even though other calls of
    /// the same function remain. This only chooses where to follow it.
    pub(crate) inline_at: Option<(u32, crate::c::lex::Loc)>,
    /// A call through a pointer that is not pinned to one function is an event (with the
    /// pointer as its target) instead of a case split over every function of the program.
    pub modular: bool,
    /// Accesses to volatile objects, in order.
    pub volatile: Vec<VolAccess>,
    temps: u32,
    /// Structure objects accessed through references on this path, in Rust code: (address,
    /// type). Only used when type-based alias reasoning applies. Two views
    /// of the same type can overlap, even at different addresses.
    claims: Vec<(T, TypeId)>,
    /// Structures dereferenced on this path by C code that stores to no memory (see
    /// `reads_only`): (address, type).
    read_structs: Vec<(T, TypeId)>,
    /// One of `claims` was made in code not known to be built by GCC with strict aliasing
    /// (see `in_gcc_units`): what they tie is not GCC's rule alone.
    claims_outside_gcc: bool,
    /// Some claim was made in code a GCC built that tells a structure that holds an array
    /// of `char` from nothing by its type (see `typeless_units`).
    claims_typeless: bool,
    /// Code held to no type-based rule has run on this path (`in_untyped_unit`): what was
    /// noted of the accesses and the objects met so far (`named`, `unknown_derefs`,
    /// `claims`...) may be of that code, and nothing more is taken from the types of what
    /// those lists hold (see `aliasing`).
    untyped_ran: bool,
    /// Code of a unit whose options are not recorded has run on this path
    /// (`in_guessed_unit`): what those lists hold may be of that code, and what is taken
    /// from the types of it rests on that unit's having been built with strict aliasing
    /// (see `typed_rule`).
    guessed_ran: bool,
    /// Locals whose address the outside world knew and whose lifetime has ended on this
    /// path (the latest few, see `retire`): an access through a pointer of unknown target
    /// does not touch one (`whole_object_access`).
    dead_exposed: Vec<crate::sym::Exposed>,
    /// Block locals between lifetimes. Their bases remain in `objs` for
    /// the next entry into the block. Saved expressions can mention those
    /// bases without giving a callee access to the old storage (#307).
    ended_locals: HashSet<T>,
    /// Global variables accessed by name on this path.
    touched: Vec<u32>,
    /// Objects accessed by name on this path: (address, size, sealed: see `CEnv::sealed`,
    /// declared type, global id).
    named: Vec<(T, u32, bool, TypeId, u32)>,
    /// Accesses through pointers of unknown origin on this path: (address, size).
    /// With the sealed objects the pointer may hold (`CEnv::holders`), if any.
    unknown_derefs: Vec<(T, u32, TypeId, Holder)>,
    /// Bytes of world memory that lie in one object each, by the pointer arithmetic that led
    /// from a pointer to an access made on this path (see `same_object`): (first byte,
    /// length), the first `MAX_SPANS`.
    spans: Vec<(T, u32)>,
    /// Pointers that the lvalue being evaluated dereferences; the access itself makes a null
    /// pointer among them undefined.
    deref_roots: Vec<T>,
    /// The pointer that the last pointer-valued expression `pointer` evaluated was computed
    /// from by pointer arithmetic (its base operand, through casts and additions).
    ptr_root: Option<T>,
    /// The floating-point product or quotient evaluated last, where it is a product of
    /// its own operands: its value without the sign and the operands (see `note_product`).
    last_product: Option<Product>,
    /// The address of the lvalue `*p` (or a member of it) evaluated last and the value `p` was
    /// computed from by pointer arithmetic: the access about to be made lies in the object that
    /// value points into (see `whole_object_access`).  Taken by the access.
    access_root: Option<(T, T)>,
    /// The access noted last (`note_lvalue`), for the load or store about to be made of
    /// it.  Taken by the access.
    noted: Option<Access>,
    /// The dereferences of C code evaluated and not accessed yet: the expression (its
    /// address, the syntax tree being fixed while a program is verified), the address it
    /// gave, the local pointer it was read from, and whether nothing is known of what the
    /// pointer points into.  `note_lvalue` finds there where the path of its lvalue starts
    /// (`Via::at`) and takes it.
    derefs: Vec<(usize, T, Holder, bool)>,
    /// The ones taken last, for a second access to the same lvalue (`p->n += q->n`, whose
    /// store comes after the accesses of its operand); one is dropped when the same
    /// expression is evaluated again.
    deref_taken: Vec<(usize, T, Holder, bool)>,
    /// Earlier accesses to world memory on this path.
    accesses: Vec<Access>,
    pub(crate) prior: Vec<Prior>,
    /// Value-bit masks of the arguments collected for the call being made.
    pending_masks: Vec<(usize, u64)>,
    /// Hard-float signature of the call whose arguments `event_args` evaluated last.
    pending_fp: crate::sym::FpSig,
    /// For the next event: the arguments that the callee only borrows.
    pending_borrow: Vec<bool>,
    /// While an event's escapes are collected: locals handed over by a borrowed pointer and
    /// by nothing else so far.
    borrowing: Vec<T>,
    plain: Vec<(T, u32)>,
    /// Accesses through ordinary (non-volatile) lvalues to world memory on this path, at any
    /// address: (address, size, a store).  At most `MAX_PLAIN_TERMS` (see `plain_terms`).
    plain_terms: Vec<(T, u32, bool)>,
    /// The last volatile store, if it was not made in memory, with `world_mark` right after
    /// it (see `catch_up_volatile`).
    vol_pending: Option<(usize, (u64, u64, u64, usize))>,
    /// Loads made so far from memory outside the locals.
    world_loads: u64,
    access_seq: u64,
    /// Loads made so far (see `activity`).
    loads: u64,
    /// What the expressions read and stored through lvalues, in the order they did, since
    /// the outermost function's full expression began: (address, size, a store).  For the
    /// orders of evaluation the language leaves open (see `parts_meet`).
    rw: Vec<(T, u32, bool)>,
    /// Where the stores are in `rw`.
    rw_stores: Vec<usize>,
    /// The loads of `rw` made before stores that precede them there (`load_first`): (the
    /// load, the first store it was made before).
    rw_early: Vec<(usize, usize)>,
    /// Lvalues of loads being found, in a run where a load may be made before the side
    /// effects of finding it (`sym::ORDER_STORES`, see `read_first`); and memory as it was
    /// before each store made to world memory meanwhile: (the store in `rw`, memory).
    finding: u32,
    before: Vec<(usize, crate::sym::Mem)>,
    /// Values of expressions evaluated ahead of their turn (see `Ctx::order`): the next
    /// evaluation of the expression is that value.
    pre: Vec<(*const Expr, T)>,
    /// Sequence points passed so far inside expressions (C11 6.5p2, Annex C).
    seq_points: u64,
    /// Live `restrict` pointers: (the pointer's value, number of the first access made while it is live).
    restricts: Vec<(T, u64)>,
    /// Points at which a proof segment may end (loop cut points, and statements where paths
    /// join: see `point`): of the outermost function, or `block | chain << CHAIN_SHIFT` at the
    /// start of a block of a function followed from it (see `cut_chains`).
    pub cut_blocks: Vec<usize>,
    /// Some of `cut_blocks` are statements inside a block (set with `cut_blocks`).
    pub cut_points: bool,
    /// The statement of the start block a segment starts at (see `run_segment`).
    start_op: usize,
    /// The block of the outermost function executed before the current one.
    came_from: Option<usize>,
    /// Call stacks of the cut points inside followed functions, closed under prefixes; the
    /// first is the empty one (the outermost function).  An activation with one of these call
    /// stacks names its locals after it and not after the count of activations: arrivals at
    /// the cut point by different paths then see the same objects (see `run_segment`).
    pub cut_chains: Vec<Vec<Site>>,
    /// Where each live activation is: (block, operation).
    at: Vec<(usize, usize)>,
    /// Set when the segment stopped at a cut point inside a followed function: the error that
    /// unwinds the callers then leaves their activations live.
    pub stopped_inside: bool,
    /// The call whose value the operation a resumed activation starts at (`start_op`) takes
    /// from `pre` (see `resume_at`).
    resume_call: Option<*const Expr>,
    /// Number of arrivals at cut blocks after which execution stops.
    pub cut_stop: usize,
    /// Only arrivals at this block count towards `cut_stop` (the others are recorded).
    pub cut_only: Option<usize>,
    /// Where not empty (and `cut_stop` is 1): the source stops at an arrival at a cut block
    /// once it has arrived at that block as many times as listed here (once for a block not
    /// listed). Used when entering loops with different leads, from the base
    /// case or from another loop (see `verify::loops::Cut::lead`).
    pub cut_leads: Vec<(usize, usize)>,
    /// State at each arrival at a cut block.
    pub cut_snaps: Vec<CutSnap>,
    /// Blocks of loops without a cut point, named as `cut_blocks` (see `loops::attempt`): the
    /// first of them the path arrives at a second time is recorded in `revisited`.
    pub revisit_watch: Vec<usize>,
    pub(crate) revisit_seen: Vec<usize>,
    /// (block, branch decisions made before that second arrival)
    pub revisited: Option<(usize, usize)>,
    /// Blocks of loops given a cut point in the current round of `loops::attempt`, named as
    /// `cut_blocks`: a path that arrives at one a second time stops there (`PENDING`).
    pub pending_stop: Vec<usize>,
    pending_seen: Vec<usize>,
    /// A directed sample: the cut points the path is steered to (see `Steer`).
    pub steer: Option<Steer>,
    /// The truth value a directed sample wants the condition being evaluated to have: what the
    /// operands of `&&`, `||` and `!` in it are steered by.
    want: Option<bool>,
    /// The conditional branch that led directly into the current block: (block, taken).
    pub last_br: Option<(usize, bool)>,
    /// Number of events through which the inline assembler has tracked
    /// privileged MSP execution, or None if the stack is unknown.
    pub(crate) msp_events: Option<usize>,
    /// `asm` statements executed on this path.
    asm_runs: u32,
    /// A function whose calls give the value the binary's code for it computes on the
    /// arguments (the induction hypothesis of a proof over the depth of recursion, when the
    /// binary computes the function without recursion): (function, the binary's value).
    pub machine_model: Option<(u32, MachineModel<'a>)>,
    /// The depth of the activation that branched there.
    last_br_depth: usize,
    /// The condition of the last conditional branch of the source since its last arrival at
    /// a cut point (as a term, whichever way it went) that the path had not decided before
    /// (a branch on a condition it had decided may well have its test in the binary at that
    /// earlier place: see `verify::loops::Lazy::add_copy`).  A branch the path had decided
    /// leaves it as it was: after the last test the source made of something new, what is
    /// left of its iteration (`q = 1 - q` under `q == 0 || q == 1`, with `q == 0` known) is
    /// decided, and the binary's own test of the same thing is where it has made the
    /// source's decisions for the iteration.
    pub last_cond: Option<T>,
    /// The other conditions of that kind the source branched on since its last arrival at a
    /// cut point (at most `ITER_CONDS`).
    pub iter_conds: Vec<T>,
    /// The literals that hold of the conditions the source decided since its last arrival at
    /// a cut point, where the path had not decided them before (as the prover tells: a
    /// condition the relation implies is no decision): its branches, the left operands of
    /// `&&` and `||`, `?:`, and of a `switch` the case taken (`v == k`) or for the default
    /// that the value is none of the cases' (`v != k` for each), not the places where the
    /// cases were halved, which the binary need not test.  At most `ITER_LITS` (see
    /// `thumb::exec::Machine::need` and `verify::loops`, "Segments that end where the
    /// binary has made the source's decisions").
    pub iter_lits: Vec<T>,
    /// Record each return of a function the source follows (not the outermost one) in
    /// `returns` (set where the image has a stack protector's guard).
    pub(crate) note_returns: bool,
    /// The returns of followed functions, in the order they happened (see `Returned`).
    pub(crate) returns: Vec<Returned>,
    /// The last call the outermost function made, where `note_returns` is set (see
    /// `TailCall`), and the number of such calls made so far.
    pub(crate) tail_call: Option<TailCall>,
    tail_seq: u64,
    /// The last call each function the source follows made itself, by the depth of its
    /// activation (index 0 unused: the outermost one's is `tail_call`), where `note_returns`
    /// is set: kept in `Returned::tail` as the function returns.  And the number of such
    /// calls made so far (see `TailCall`).
    inner_tails: Vec<Option<TailCall>>,
    inner_seq: u64,
    /// How many calls are being evaluated (`call`), one inside the arguments of another.
    call_nest: u32,
    /// What had been observably done (`observed`) as the outermost function returned, its
    /// locals still live.
    pub(crate) end_observed: Option<Observed>,
}

/// A call the function verified made itself (not one made by a function it follows), as it
/// was about to be made, its arguments evaluated: what the stack protector's check made
/// before a sibling call sees, if the binary has one there (see `verify::tail_abort`).
#[derive(Clone, Debug)]
pub(crate) struct TailCall {
    /// The number of events and volatile accesses made before the call.
    pub(crate) event: usize,
    pub(crate) volatile: usize,
    /// World memory before the call: the writes since the snapshot, the snapshot, and the
    /// objects exposed then.
    pub(crate) writes: Vec<crate::sym::Write>,
    pub(crate) epoch: u32,
    pub(crate) exposed: Vec<crate::sym::Exposed>,
    /// What had been observably done once the call returned (`CExec::observed`); None until
    /// it returns, for one that made a call that may return twice, and for one whose callee
    /// may reach an object of the function's frame (`reach`, or a call it made that was
    /// given one: `Event::escaped`), which the frame cannot be released before.
    pub(crate) after: Option<Observed>,
    /// An argument may point into an object of the frame, or a nested call is
    /// followed where the address of one was given away.  (The frame of the function that
    /// made the call: an object of the frame of one of its callers, where the source follows
    /// it, is none of it, and a callee the source follows must not find the address of one
    /// of its own in memory either.  See `CExec::of_a_caller` and `CExec::frame_kept`.)
    reach: bool,
    /// Access count on entry when a followed call must be checked for
    /// access to earlier escaped frame objects.
    exposed_accesses: Option<u64>,
    /// `CExec::call_nest` and `CExec::tail_seq` when it was made.
    nest: u32,
    seq: u64,
}

/// What a path has done so far that the outside may see, as far as the stack protector's
/// check before a sibling call needs it (see `CExec::observed`): two points of a path with
/// the same `Observed` have the same calls, volatile accesses, world memory, exposed
/// objects and stores to them.
pub(crate) type Observed = (usize, usize, u64, u32, usize, u64);

/// A function the source followed (a call it did not compare as a call) as it returned on
/// the path: what the stack protector's check at its end sees, if the binary has one there
/// (see `verify::protector_abort`).
#[derive(Clone, Debug)]
pub(crate) struct Returned {
    /// The function.
    pub(crate) fid: u32,
    /// The number of events made before it was entered, and before it returned.
    pub(crate) entered: usize,
    pub(crate) event: usize,
    /// World memory when it was entered: the writes since the snapshot, and the snapshot.
    pub(crate) entry: (Vec<crate::sym::Write>, u32),
    /// World memory when it returned, likewise, and the objects exposed then.
    pub(crate) writes: Vec<crate::sym::Write>,
    pub(crate) epoch: u32,
    pub(crate) exposed: Vec<crate::sym::Exposed>,
    /// The number of volatile accesses made before it returned.
    pub(crate) volatile: usize,
    /// The last call the function made itself, where nothing observable was done after it
    /// returned until the function returned (`TailCall::after`), the call not reaching an
    /// object of the function's own frame (one of the frame of a function it was followed
    /// from outlives it): what the stack protector's check before a sibling call that ends
    /// the function sees (see `verify::followed_tail_abort`).  None otherwise.
    pub(crate) tail: Option<TailCall>,
}

/// Most literals kept in `CExec::iter_lits`.
const ITER_LITS: usize = 32;

/// Most conditions kept in `CExec::iter_conds`.
const ITER_CONDS: usize = 16;

/// The value the binary's code for a function returns, on the given argument registers.
pub type MachineModel<'a> = std::rc::Rc<dyn Fn(&mut Ctx, &[T]) -> R<T> + 'a>;

/// A point of a function body where a proof segment may start or end: before statement `op`
/// of block `block` (0: at the start of the block; the number of statements: before its
/// terminator).  A point at the start of a block is the block's own number.
pub fn point(block: usize, op: usize) -> usize {
    block | op << POINT_SHIFT
}

/// The block and the statement of a point.
pub fn point_parts(at: usize) -> (usize, usize) {
    (at & ((1 << POINT_SHIFT) - 1), at >> POINT_SHIFT)
}

const POINT_SHIFT: u32 = usize::BITS / 2;

/// Where a directed sample of the function goes (`verify::loops::joins`): to each of `goals`
/// in turn, a cut point of the outermost function with the distance of every block of its
/// body to the point's block (`u32::MAX`: the point cannot be reached from it), then on by
/// `after` until the first arrival at a cut point after one more event, where the source
/// stops.  At a conditional branch of the outermost function the side nearer the goal is
/// preferred (see `Ctx::steer`); for a goal inside a function the source follows, the call
/// that leads there is gone to the same way, in every activation on the way (`inner`).  It
/// only chooses among the paths; a sample proves nothing.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Steer {
    /// (point, distances, whether the goal is only to enter the point's block: a block that
    /// need not be a cut point, such as one way into a join)
    pub goals: Vec<(usize, std::rc::Rc<Vec<u32>>, bool)>,
    pub after: std::rc::Rc<Vec<u32>>,
    /// Goals reached so far.
    pub next: usize,
    /// Events done when the last goal was reached.
    pub done: Option<u32>,
    /// The source stopped there.
    pub stopped: bool,
    /// Positions in `Ctx::decisions` of the decisions made on the way to a goal where the
    /// other way could have led there as well: where to try again from when a path does not
    /// get there; with the block whose branch it was.
    pub open: Vec<(usize, usize)>,
    /// The source does not stop after the last goal: it goes on by `after` to the end of the
    /// path (a whole path through the function, see `verify::loops::search`).
    pub whole: bool,
    /// Arrivals at a cut point beyond as many as the goals want at any one block after which
    /// the path is given up (it goes round a loop the way out of which steering does not find;
    /// 0: no limit).
    pub spin: usize,
    /// For each goal inside a followed function (`block | chain << CHAIN_SHIFT`), by the call
    /// stack of an activation on the way there other than the outermost (an index into
    /// `CExec::cut_chains`): the distance of every block of that activation's function to the
    /// block of the call that leads on, or to the goal's own block.  (The goal's distances
    /// are those of the outermost function, to the block of the first call on the way.)
    pub inner: Vec<std::collections::HashMap<usize, std::rc::Rc<Vec<u32>>>>,
}

impl Steer {
    pub fn new(goals: Vec<(usize, std::rc::Rc<Vec<u32>>, bool)>, after: std::rc::Rc<Vec<u32>>) -> Steer {
        Steer {
            goals,
            after,
            next: 0,
            done: None,
            stopped: false,
            open: Vec::new(),
            whole: false,
            spin: 0,
            inner: Vec::new(),
        }
    }

    /// The same, going on to the end of the path once the goals are reached.
    pub fn whole(mut self) -> Steer {
        self.whole = true;
        self
    }

    /// The distances the path goes by now, in an activation with call stack `chain` (see
    /// `CExec::cut_chains`; 0 for the outermost function).  None where it has none.
    fn map(&self, chain: Option<usize>) -> Option<&[u32]> {
        match (self.goals.get(self.next), chain) {
            (Some(g), Some(0)) => Some(&g.1),
            (Some(_), Some(c)) => self.inner.get(self.next)?.get(&c).map(|m| &m[..]),
            (None, Some(0)) => Some(&self.after),
            _ => None,
        }
    }

    /// The goal reached by entering block `b`, if the next goal is to enter it.
    fn enter(&mut self, b: usize) {
        if self.goals.get(self.next).is_some_and(|g| g.2 && g.0 == b) {
            self.next += 1;
        }
    }

    /// Whether a goal is still to be reached and both blocks `t` and `f` lead to it.
    fn both_lead(&self, chain: Option<usize>, t: usize, f: usize) -> bool {
        let Some(m) = self.map(chain) else { return false };
        self.next < self.goals.len() && [t, f].iter().all(|&b| m.get(b).is_some_and(|&d| d != u32::MAX))
    }

    /// Note the decision at position `p0`, at a branch in block `b`, as open if one was made
    /// (`ctx.pos` moved on).
    fn note_open(&mut self, open: bool, p0: usize, pos: usize, b: usize) {
        if open && pos > p0 {
            self.open.push((p0, b));
        }
    }

    /// The preferred way at a branch between blocks `t` (taken) and `f`.
    fn prefer(&self, chain: Option<usize>, t: usize, f: usize) -> Option<bool> {
        let m = self.map(chain)?;
        let (dt, df) = (
            m.get(t).copied().unwrap_or(u32::MAX),
            m.get(f).copied().unwrap_or(u32::MAX),
        );
        (dt != df).then_some(dt < df)
    }
}

/// The C-side state when control reached a cut block.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct CutSnap {
    pub block: usize,
    /// The block executed before the one this point is in (None at the start of a segment).
    pub from: Option<usize>,
    pub mem: Mem,
    pub last_br: Option<(usize, bool)>,
    /// Events performed before this arrival.
    pub nev: u32,
    /// The objects of dynamic size live at this arrival, in the order they were created.
    pub dyns: Vec<DynObj>,
    /// How many conditions the path condition and the assumptions of the path held at this
    /// arrival (`Ctx::pc`, `Ctx::ub`).
    pub known: (usize, usize),
    /// The calls of the C library's pure functions whose value a call with the same arguments
    /// would have here (name, arguments, value): see `CExec::pure_values`.
    pub pure: Vec<(String, Vec<T>, T)>,
}

/// An object of dynamic size (a variable-length array, an `alloca` block) of the outermost
/// activation, live at a cut point.  A step from the cut point starts with it already there
/// (see `CExec::set_start_dyns`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct DynObj {
    pub base: T,
    /// Size in bytes.
    pub size: T,
    pub align: u32,
    pub name: String,
    /// The declaration of a variable-length array (None: an `alloca` block, which lives
    /// until the function returns).
    pub vla: Option<u32>,
}

/// Why a directed sample was given up when it went round a loop too often (`Steer::spin`).
pub const SPIN: &str = "a steered path goes round a loop too often";

/// The error that unwinds the activations live when the segment stops at a cut point inside
/// a followed function (`CExec::stopped_inside` tells it from a limit).
pub const AT_CUT: &str = "stopped at a loop cut point";

/// The call `site` of function `fid` as a cut point inside the callee may stop at and resume
/// from (see `CExec::resume_at`): a direct call of a function the source defines, returning an
/// integer, a pointer or nothing, whose value the operation only converts, negates, compares
/// with or combines with constants, passes to a direct call whose other arguments are
/// constants, or stores in a non-volatile local variable or in an object whose address the
/// call cannot change (`t->len = f(...)`, see `fixed_place`), or adds to a local (`len +=
/// f(...)`) whose address the function never takes.  Returns the call and the callee.
pub fn resumable<'p>(p: &'p Program, fid: u32, site: &Site) -> Option<(&'p Expr, u32)> {
    // (Does the body take the address of local `v`, or of a part of it, anywhere?)
    fn addressed(body: &Body, v: u32) -> bool {
        fn mentions(e: &Expr, v: u32) -> bool {
            matches!(e.kind, EK::Local(x) if x == v) || e.children().into_iter().any(|c| mentions(c, v))
        }
        fn walk(e: &Expr, v: u32) -> bool {
            match &e.kind {
                EK::Addr(x) if mentions(x, v) => true,
                EK::Asm(_) => true,
                _ => e.children().into_iter().any(|c| walk(c, v)),
            }
        }
        body.blocks
            .iter()
            .any(|b| (0..=b.ops.len()).any(|op| op_exprs(b, op).into_iter().any(|e| walk(e, v))))
    }
    // Is `l` an lvalue whose address the call cannot change: a local or global object, a
    // member of one, or what a pointer computed from constants and from locals whose address
    // the function never takes points to (`t->len`, `buf[i]`)?  Nothing of the address reads
    // memory the callee could write (each local read is a non-volatile one no other code can
    // reach), so it is the same whether it is computed before the call or after it (the order
    // is open, C11 6.5p3), and storing the call's value there in the resumed operation is the
    // store the source makes (which comes after the call either way).
    fn fixed_place(p: &Program, body: &Body, l: &Expr) -> bool {
        fn stable(p: &Program, body: &Body, e: &Expr) -> bool {
            match &e.kind {
                EK::Const(_) => true,
                EK::Load(x) => matches!(x.kind, EK::Local(v) if !addressed(body, v)) && !p.is_volatile(x.ty),
                EK::Cast(x) => stable(p, body, x),
                EK::Addr(x) => fixed_place(p, body, x),
                EK::PtrAdd(a, i, _) => stable(p, body, a) && stable(p, body, i),
                EK::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Shl, a, b) => {
                    stable(p, body, a) && stable(p, body, b)
                }
                _ => false,
            }
        }
        match &l.kind {
            EK::Local(_) | EK::Global(_) => true,
            EK::Member(x, _) => fixed_place(p, body, x),
            EK::Deref(a) => stable(p, body, a),
            _ => false,
        }
    }
    // `within`, where the old value of the operand of a compound assignment counts as a
    // constant (`EK::Prev`).
    fn within_prev(p: &Program, body: &Body, e: &Expr, call: &Expr) -> bool {
        match &e.kind {
            EK::Bin(_, a, b) if matches!(b.kind, EK::Prev) => within(p, body, a, call),
            EK::Bin(_, a, b) if matches!(a.kind, EK::Prev) => within(p, body, b, call),
            EK::Cast(x) => within_prev(p, body, x, call),
            _ => false,
        }
    }
    fn within(p: &Program, body: &Body, e: &Expr, call: &Expr) -> bool {
        if std::ptr::eq(e, call) {
            return true;
        }
        // (a null pointer constant, `(void *)0` converted to the other operand's type, is a
        // constant too)
        fn konst(x: &Expr) -> bool {
            match &x.kind {
                EK::Const(_) => true,
                EK::Cast(y) => konst(y),
                _ => false,
            }
        }
        match &e.kind {
            EK::Cast(x) | EK::LogNot(x) | EK::Neg(x) | EK::BitNot(x) => within(p, body, x, call),
            EK::Bin(_, a, b) if konst(b) => within(p, body, a, call),
            EK::Bin(_, a, b) if konst(a) => within(p, body, b, call),
            // The right operand of `&&` or `||`: the left one was evaluated, and decided that the
            // right one is, before the call was made; a resumed operation takes it as it was
            // (see `resumed_operand`).
            EK::LogAnd(_, b) | EK::LogOr(_, b) => within(p, body, b, call),
            EK::Assign(l, r) => {
                (matches!(l.kind, EK::Local(_)) || fixed_place(p, body, l))
                    && !p.is_volatile(l.ty)
                    && within(p, body, r, call)
            }
            // `len += f(...)` into a local whose address the function never takes: the old
            // value is read before the call or after it (the order is open), and the call
            // cannot change it either way, so the resumed operation reads what the source
            // read (`EK::Prev`, see `stable`).
            EK::AssignOp(l, r, _) => {
                matches!(l.kind, EK::Local(v) if !addressed(body, v))
                    && !p.is_volatile(l.ty)
                    && within_prev(p, body, r, call)
            }
            // An argument of a direct call whose other arguments are constants
            // (`mp_obj_new_bool(find(...) != NULL)`): the outer call is made after the inner
            // one returns, as the source makes it, with arguments that evaluating again
            // changes nothing of.
            EK::Call(f, args) => {
                matches!(&f.kind, EK::Addr(g) if matches!(g.kind, EK::Func(_)))
                    && args.iter().filter(|a| !konst(a)).count() == 1
                    && args.iter().any(|a| within(p, body, a, call))
            }
            _ => false,
        }
    }
    let body = p.funcs.get(fid as usize)?.body.as_ref()?;
    let blk = body.blocks.get(site.block)?;
    let call = *site_calls(blk, site.op).get(site.call)?;
    let EK::Call(callee, _) = &call.kind else { return None };
    let EK::Addr(f) = &callee.kind else { return None };
    let EK::Func(g) = f.kind else { return None };
    let gf = p.funcs.get(g as usize)?;
    if gf.body.is_none() || gf.variadic_def || !(gf.ty.ret == VOID || p.is_scalar(gf.ty.ret)) {
        return None;
    }
    let roots = op_exprs(blk, site.op);
    let ok = match blk.ops.get(site.op).map(|o| &o.kind) {
        Some(OpKind::Init {
            var,
            zero: false,
            items,
        }) => {
            items.len() == 1
                && p.is_scalar(p.funcs[fid as usize].locals[*var as usize].ty)
                && !p.is_volatile(p.funcs[fid as usize].locals[*var as usize].ty)
                && within(p, body, &items[0].1, call)
        }
        Some(OpKind::Init { .. }) => false,
        _ => roots.len() == 1 && within(p, body, roots[0], call),
    };
    ok.then_some((call, g))
}

/// How the execution of a function body ended.
#[non_exhaustive]
pub enum BodyEnd {
    Ret(Option<T>),
    /// Stopped on arrival at a cut block; the frame is still live.
    Cut(usize),
    /// An arm of a region being merged reached the block where the arms meet.
    Join,
}

/// How an arm of a conditional region ended, and how the merged region does.
#[derive(Clone, Copy)]
enum ArmEnd {
    /// The value of an expression.
    Val(T),
    /// At the block where the arms meet.
    Join,
    /// By returning from the function.
    Ret(Option<T>),
}

/// Most blocks in a conditional region of the source that is merged.
const MAX_REGION_BLOCKS: usize = 12;

/// Can evaluating the expression be one arm of a merged region?  Not if it calls anything
/// or allocates.
fn mergeable(e: &Expr) -> bool {
    !matches!(
        e.kind,
        EK::Call(..)
            | EK::VaStart(_)
            | EK::VaArg(_)
            | EK::Alloca(..)
            | EK::VlaLive(_)
            | EK::ScopeEnd(_)
            | EK::RoundEnd(_)
            | EK::Asm(_)
            | EK::AsmBlock(_)
            | EK::Compound { .. }
    ) && e.children().into_iter().all(mergeable)
}

/// The block at which the sides of the conditional branch or `switch` ending block `b` meet
/// again, if what lies between is a few blocks (for a `switch`, a few more than it has
/// targets) without loops, calls or another `switch`: `Some(usize::MAX)` when every way
/// through it returns from the function.
fn region_join(body: &Body, b: usize) -> Option<usize> {
    region_join_of(body, b, &mergeable)
}

/// Most cases of a `switch` merged as one region.
const MAX_SWITCH_TARGETS: usize = 64;

/// `region_join` with `fits` deciding which expressions an arm may contain.
fn region_join_of(body: &Body, b: usize, fits: &dyn Fn(&Expr) -> bool) -> Option<usize> {
    const EXIT: usize = usize::MAX;
    let mut starts: Vec<usize> = match &body.blocks[b].term {
        Term::Br(_, t, f) => vec![*t, *f],
        Term::Switch(_, cases, d) => cases.iter().map(|c| c.2).chain([*d]).collect(),
        _ => return None,
    };
    starts.sort_unstable();
    starts.dedup();
    if starts.len() > MAX_SWITCH_TARGETS + 1 {
        return None;
    }
    // (Each target of a `switch` may be a block of its own on top of those of a conditional.)
    let max_blocks = MAX_REGION_BLOCKS + starts.len().saturating_sub(2);
    let succs = |x: usize| -> Vec<usize> {
        match &body.blocks[x].term {
            Term::Jump(t) => vec![*t],
            Term::Br(_, t, f) => vec![*t, *f],
            Term::Switch(_, cases, d) => cases.iter().map(|c| c.2).chain([*d]).collect(),
            Term::Ret(_) => vec![EXIT],
            Term::Unreachable => Vec::new(),
        }
    };
    // Blocks reachable from the branch without passing `stop`, nearest first, and whether
    // that is all of them (the search gives up beyond a few).
    let reach = |stop: usize, cap: usize| -> (Vec<usize>, bool) {
        let mut seen: Vec<usize> = Vec::new();
        let mut queue: std::collections::VecDeque<usize> = starts.iter().copied().collect();
        while let Some(x) = queue.pop_front() {
            if x == stop || x == EXIT || seen.contains(&x) {
                continue;
            }
            if seen.len() >= cap {
                return (seen, false);
            }
            seen.push(x);
            queue.extend(succs(x));
        }
        (seen, true)
    };
    // The meeting point is the nearest block every way from the branch passes: one without
    // which nothing that leaves the function is left.
    let (near, whole) = reach(EXIT, 3 * max_blocks);
    let mut found: Option<(usize, Vec<usize>)> = None;
    for &j in &near {
        let (region, all) = reach(j, max_blocks);
        if !all || region.iter().any(|&x| succs(x).contains(&EXIT)) {
            continue;
        }
        if found.as_ref().is_none_or(|r| region.len() < r.1.len()) {
            found = Some((j, region));
        }
    }
    let (join, region) = match found {
        Some(r) => r,
        None if whole && near.len() <= max_blocks => (EXIT, near),
        None => return None,
    };
    if region.contains(&b) {
        return None;
    }
    // No cycle inside the region, and nothing that cannot be an arm.
    let mut order: HashMap<usize, u32> = HashMap::new();
    fn depth(
        x: usize,
        join: usize,
        succs: &dyn Fn(usize) -> Vec<usize>,
        order: &mut HashMap<usize, u32>,
    ) -> Option<u32> {
        if x == join || x == usize::MAX {
            return Some(0);
        }
        match order.get(&x) {
            Some(0) => return None,
            Some(&d) => return Some(d),
            None => {}
        }
        order.insert(x, 0);
        let mut d = 0;
        for y in succs(x) {
            d = d.max(depth(y, join, succs, order)?);
        }
        order.insert(x, d + 1);
        Some(d + 1)
    }
    for &s in &starts {
        depth(s, join, &succs, &mut order)?;
    }
    for &x in &region {
        let blk = &body.blocks[x];
        let ops = blk.ops.iter().all(|op| match &op.kind {
            OpKind::Eval(e) => fits(e),
            OpKind::Init { items, .. } => items.iter().all(|i| fits(&i.1)),
        });
        let term = match &blk.term {
            Term::Jump(_) | Term::Unreachable | Term::Ret(None) => true,
            Term::Br(c, ..) => fits(c),
            Term::Ret(Some(e)) => fits(e),
            Term::Switch(..) => false,
        };
        if !ops || !term {
            return None;
        }
    }
    Some(join)
}

/// Why the conditional region at block `b` is not one `region_join` accepts (for the fork
/// profile printed under `CVERIF_DEBUG`).
fn region_obstacle(body: &Body, b: usize) -> &'static str {
    fn calls(e: &Expr) -> bool {
        matches!(e.kind, EK::Call(..)) || e.children().into_iter().any(calls)
    }
    if region_join_of(body, b, &|_| true).is_none() {
        "shape"
    } else if region_join_of(body, b, &|e| mergeable(e) || calls(e)).is_some() {
        "call"
    } else {
        "construct"
    }
}

/// One access to a volatile object: an observable effect the binary must reproduce.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct VolAccess {
    pub write: bool,
    pub addr: T,
    /// Size in bytes.
    pub size: u8,
    /// Value written, or the symbol standing for the value read.
    pub val: T,
    /// Number of external-call events that precede the access.
    pub event: usize,
    /// An access to a floating-point object: the value written is compared modulo NaN.
    pub float: bool,
    /// An access to the container of a volatile bit-field: where the field is in it (first
    /// bit, width).
    pub field: Option<(u8, u8)>,
    /// The bytes of that container (first, end) a store of GCC's may be confined to, when it
    /// does not keep to the container: see `thumb::exec::Machine::narrow_field_access`.
    pub narrow: Option<(u8, u8)>,
    /// 0 for a whole access; 1 and 2 for the low and the high word of the source's access to
    /// a volatile 64-bit integer, made as two word accesses (see `CExec::volatile_size`):
    /// the low word comes first in the list, and the binary may make them in either order.
    pub half: u8,
    /// A store to an object the source also accesses through an ordinary lvalue, which is
    /// therefore not defined volatile: the store gives it its value in memory, on both sides
    /// (see `CExec::volatile_write`).
    pub ordinary: bool,
    /// How many conditions `Ctx::ub` held when the source made the access (see
    /// `Ctx::ub_held`).
    pub(crate) ub_len: usize,
}

/// Functions that may return a second time, besides those declared `returns_twice`: the
/// standard ones (which compilers recognise by name) and MicroPython's `nlr_push`, an
/// assembly routine with the same contract.
pub const RETURNS_TWICE: &[&str] = &["setjmp", "_setjmp", "__sigsetjmp", "sigsetjmp", "vfork", "nlr_push"];

/// Label of a branch decided path by path that merging could have joined (`Ctx::fork_why`).
pub const MERGEABLE: &str = "mergeable";

/// Event name of a call through a pointer to unknown code.
pub const INDIRECT: &str = "<indirect call>";

/// Name of the event of a call through a pointer to a `cmse_nonsecure_call` function type: a
/// call into the non-secure state (see `CExec::indirect_call`).
pub const NONSECURE: &str = "<non-secure call>";

pub(crate) const NORETURN: &[&str] = &[
    "abort",
    "exit",
    "_exit",
    "_Exit",
    "__assert_fail",
    "__assert_func",
    "__builtin_abort",
];

/// Is block `b` the start of a cycle of blocks that do nothing and jump unconditionally?
fn endless(body: &Body, b: usize) -> bool {
    let mut at = b;
    for _ in 0..=body.blocks.len() {
        let blk = &body.blocks[at];
        if !blk.ops.is_empty() {
            return false;
        }
        at = match &blk.term {
            Term::Jump(t) => *t,
            Term::Br(c, t, f) => match c.kind {
                EK::Const(0) => *f,
                EK::Const(_) => *t,
                _ => return false,
            },
            _ => return false,
        };
        if at == b {
            return true;
        }
    }
    false
}

impl<'a> CExec<'a> {
    pub fn new(env: &'a CEnv<'a>) -> CExec<'a> {
        CExec {
            env,
            register_inputs: None,
            registers_held: false,
            reserved: Vec::new(),
            return_address: None,
            mem: Mem::default(),
            events: Vec::new(),
            rust_panicked: false,
            declassified: Vec::new(),
            rt_ended: Vec::new(),
            fell_off: false,
            search_split: true,
            rt_open: Vec::new(),
            rt_volatile: Vec::new(),
            rt_model: std::rc::Rc::from([]),
            rt_cands: std::rc::Rc::from([]),
            rt_members: RtMembers::default(),
            rt_watch_all: false,
            rt_seen: false,
            divides: 0,
            rt_probe: false,
            rt_dirty: Vec::new(),
            pure_calls: Vec::new(),
            pure_carried: Vec::new(),
            pending_range: None,
            pending_pure: false,
            pending_locals: None,
            pending_library: false,
            pending_free: None,
            pending_world: None,
            pending_string: None,
            loaded: Vec::new(),
            allocations: Vec::new(),
            private_malloc: None,
            pointer_inputs: Vec::new(),
            pending_malloc: None,
            forward: Vec::new(),
            steps: Vec::new(),
            inline_mem: Vec::new(),
            folded: Vec::new(),
            rt_snaps: Vec::new(),
            rt_locals: Vec::new(),
            cov: Vec::new(),
            frames: Vec::new(),
            prev: Vec::new(),
            activations: 0,
            va_areas: HashMap::new(),
            consts_ready: HashSet::new(),
            str_bases: HashMap::new(),
            objs: HashMap::new(),
            local_shapes: HashMap::new(),
            obj_types: HashMap::new(),
            obj_aligns: HashMap::new(),
            dyn_objs: HashMap::new(),
            dyn_count: 0,
            start_dyns: Vec::new(),
            escaped: Vec::new(),
            indirect: Vec::new(),
            opaque: Default::default(),
            inline_at: None,
            entered_past: Default::default(),
            modular: false,
            volatile: Vec::new(),
            temps: 0,
            claims: Vec::new(),
            read_structs: Vec::new(),
            dead_exposed: Vec::new(),
            ended_locals: HashSet::new(),
            claims_outside_gcc: false,
            claims_typeless: false,
            untyped_ran: false,
            guessed_ran: false,
            touched: Vec::new(),
            named: Vec::new(),
            unknown_derefs: Vec::new(),
            spans: Vec::new(),
            deref_roots: Vec::new(),
            ptr_root: None,
            last_product: None,
            access_root: None,
            noted: None,
            derefs: Vec::new(),
            deref_taken: Vec::new(),
            accesses: Vec::new(),
            prior: Vec::new(),
            pending_masks: Vec::new(),
            pending_fp: Default::default(),
            pending_borrow: Vec::new(),
            borrowing: Vec::new(),
            plain: Vec::new(),
            plain_terms: Vec::new(),
            vol_pending: None,
            world_loads: 0,
            access_seq: 0,
            loads: 0,
            rw: Vec::new(),
            rw_stores: Vec::new(),
            rw_early: Vec::new(),
            finding: 0,
            before: Vec::new(),
            pre: Vec::new(),
            seq_points: 0,
            restricts: Vec::new(),
            cut_blocks: Vec::new(),
            cut_points: false,
            start_op: 0,
            came_from: None,
            cut_chains: Vec::new(),
            at: Vec::new(),
            stopped_inside: false,
            resume_call: None,
            cut_stop: usize::MAX,
            cut_only: None,
            cut_leads: Vec::new(),
            cut_snaps: Vec::new(),
            revisit_watch: Vec::new(),
            revisit_seen: Vec::new(),
            revisited: None,
            pending_stop: Vec::new(),
            pending_seen: Vec::new(),
            steer: None,
            want: None,
            last_br: None,
            msp_events: None,
            asm_runs: 0,
            machine_model: None,
            last_br_depth: 0,
            last_cond: None,
            iter_conds: Vec::new(),
            iter_lits: Vec::new(),
            note_returns: false,
            returns: Vec::new(),
            tail_call: None,
            tail_seq: 0,
            inner_tails: Vec::new(),
            inner_seq: 0,
            call_nest: 0,
            end_observed: None,
        }
    }

    fn prog(&self) -> &'a Program {
        self.env.prog
    }

    /// Only unconditional accesses in units known to use GCC's
    /// strict-aliasing model. No record crosses an opaque call.
    pub(crate) fn saw_access(&self, ctx: &mut Ctx, prior: Prior) -> bool {
        let p = self.prog();
        let current = self
            .accesses
            .iter()
            .filter(|x| {
                x.guard.is_none()
                    && x.gcc
                    && !x.guessed
                    && x.event == self.events.len()
                    && Some(x.size) == p.size_of(x.refty)
            })
            .filter_map(|x| {
                Some(Prior {
                    addr: x.addr,
                    base: x.base,
                    ty: x.refty,
                    off: x.off?,
                })
            });
        let earlier = self.prior.iter().copied().filter(|_| self.events.is_empty());
        for a in current.chain(earlier) {
            if (prior.base, prior.ty, prior.off) == (a.base, a.ty, a.off) {
                let same = ctx.tm.eq(a.addr, prior.addr);
                if ctx.implied(same) {
                    return true;
                }
            }
        }
        false
    }

    /// A structure of type `ty` at `a` (implied by a member access through a pointer) does not
    /// overlap a declared object that cannot contain one: a variable's effective type is its
    /// declared type (C11 6.5p6), and compilers rely on it.
    /// The aliasing rules the source is held to (see `Aliasing`): `env.aliasing`, but none
    /// in a program some of whose units' options the image does not record, when the build
    /// facts are read the way that asks most (`STRICT_TYPELESS`, see
    /// `verify::verify_function`): such a unit may have been built with
    /// `-fno-strict-aliasing`, where accesses through incompatible types may meet.
    ///
    /// None either once code of a unit held to no type-based rule has run on this path
    /// (`untyped_ran`: a C unit built with `-fno-strict-aliasing`, Rust code that accesses
    /// raw memory, see `Program::unit_untyped`).  A compiler applies its type-based
    /// reasoning to two accesses only where it compiled both under the rule: what this
    /// gives (a condition between the access being made, or an object being named, and
    /// what the path noted before) would otherwise tie something such code did, which may
    /// meet anything.  (Between two recorded accesses the test is exact: `pair_aliasing`.)
    /// For the same reason the first case holds once code of a unit whose options are not
    /// recorded has run on the path (`guessed_ran`), not only while it runs.
    fn aliasing(&self) -> Aliasing {
        if self.untyped_ran || (strictest(STRICT_TYPELESS) && (self.guessed_ran || self.in_guessed_unit())) {
            Aliasing::Off
        } else {
            iso_only(self.env.aliasing, self.in_gcc_units())
        }
    }

    /// Whether code held to no type-based aliasing rule is running: the function of some
    /// frame (the innermost, or one it was called or inlined from) is defined in a unit of
    /// `Program::unit_untyped`.  The compiler of such a unit assumed nothing of the types of
    /// its accesses, and one that inlines its code into a function of another unit (at link
    /// time) does not know them to follow the rule either: an access made there may meet
    /// any other.  Likewise the code of a unit built with the rule that such a function
    /// has inline: the function as a whole was compiled without it.
    fn in_untyped_unit(&self) -> bool {
        let p = self.prog();
        self.untyped_ran && self.frames.iter().any(|f| p.func_untyped(f.func))
    }

    /// Whether only code of units GCC is known to have built with strict aliasing is
    /// running: the function of every frame (the innermost, and every one it was called or
    /// inlined from) is defined in such a unit (`Program::unit_gcc_aliasing`; see
    /// `c::GccFacts::aliasing`).
    ///
    /// Why GCC's rule then holds of what that code does: GCC compiled each of those
    /// functions with `-fstrict-aliasing` (its options turn it on: `-O2`, `-O3`, `-Os`, or
    /// `-fstrict-aliasing`, and nothing turns it off), under which it treats two accesses
    /// through incompatible types, one of them a store, as never touching the same memory,
    /// and the structure accesses likewise (`Aliasing::Compiler`).  An execution where such
    /// accesses meet is one the compiler's translation of that code need not match, exactly
    /// as for undefined behaviour: excluding it is excluding what the build does not define.
    /// Where any frame's code is another unit's (or one not known), the condition may tie
    /// code GCC did not compile so: there only ISO C's rules are taken as certain, as before.
    fn in_gcc_units(&self) -> bool {
        let p = self.prog();
        !self.frames.is_empty()
            && (self.frames.iter()).all(|f| {
                let fid = f.func as usize;
                (p.func_def_unit.get(fid).copied().flatten())
                    .or_else(|| p.func_unit.get(fid).copied())
                    .is_some_and(|u| p.unit_gcc_aliasing.get(u as usize).copied().unwrap_or(false))
            })
    }

    /// How the GCC of the code that is running reads a structure or union that holds an
    /// array of `char` (`Program::typeless`): `Some(true)` where the unit of some frame's
    /// function is one whose GCC gives it the alias set of a character type (14.3 and
    /// later), `Some(false)` where none is, None where no frame's is known to be and some
    /// unit's version does not tell.  Read where `in_gcc_units` holds.
    ///
    /// The wider reading is taken where any frame asks for it: it assumes less.  Where the
    /// version does not tell, neither reading is GCC's known rule, and an access to such a
    /// type is one of code not known to be GCC's (`access_in_gcc_units`).
    fn typeless_units(&self) -> Option<bool> {
        let p = self.prog();
        let mut all_known = true;
        for f in &self.frames {
            let fid = f.func as usize;
            let u = (p.func_def_unit.get(fid).copied().flatten()).or_else(|| p.func_unit.get(fid).copied());
            match u.and_then(|u| p.unit_typeless(u as usize)) {
                Some(true) => return Some(true),
                Some(false) => {}
                None => all_known = false,
            }
        }
        all_known.then_some(false)
    }

    /// Whether an access to an object of type `base`, through the union `union` if any, is
    /// one GCC may read in either way: one of them holds an array of `char`, and the
    /// version of GCC does not tell how it reads such a type (`typeless_units`).
    fn access_unsure(&self, base: TypeId, union: Option<TypeId>) -> bool {
        let p = self.prog();
        self.in_gcc_units()
            && self.typeless_units().is_none()
            && (p.typeless(base) || union.is_some_and(|u| p.typeless(u)))
    }

    /// `in_gcc_units` for an access to an object of type `base`, through the union `union`
    /// if any: not where GCC may read it in either way (`access_unsure`).
    fn access_in_gcc_units(&self, base: TypeId, union: Option<TypeId>) -> bool {
        self.in_gcc_units() && !self.access_unsure(base, union)
    }

    /// Is the function `fid`, which is being entered (the one being verified, or one a call
    /// is followed into), entered only with the arguments the C library's function of its
    /// name is defined for?  Then none of its pointers is null: a null pointer is an invalid
    /// argument of a library function (C11 7.1.4p1), also where a length that goes with it
    /// is zero (7.24.1p2), and none of `memcpy`, `memmove`, `memset`, `memcmp`, `strlen`,
    /// `strcmp`, `strcpy` and `strchr` says otherwise of an argument of its own.
    ///
    /// It is where the function is one of those of a hosted program, by the same rule that
    /// makes its callers' calls the library's (`CEnv::is_library`: the name is the
    /// library's, C11 7.1.3, and every call of it a call of the library's function), in
    /// code whose options are known to leave the built-in on (as `string_builtin_on`: the
    /// function's own unit for the one being verified, the units of the code that calls it
    /// for one a call is followed into).  GCC compiles such a definition so, and its body
    /// inline in a caller: it declares the built-in with `nonnull`, and drops a test
    /// `if (!s) return 0;` from a `strlen` of the program's, which was then a difference
    /// between the function and its own source for the one argument C defines nothing for
    /// (#242).  In a freestanding program the function is the program's own, a null
    /// pointer is an argument like another, and code without the test differs: not in a
    /// unit built `-ffreestanding` or `-fno-builtin`, whose compiler knows no built-in, and
    /// where nothing says whether the program is hosted (`CEnv::hosted_known`) or how the
    /// unit was built, as the hosted reading of it, which the path says it is
    /// (`Ctx::hosted_guessed`): the function is verified as a freestanding program's too.
    ///
    /// And where the function is being compared with the library's function of a name for
    /// those arguments (`CEnv::library_inputs`, set by `verify::library_contract_as`): what
    /// is asked there is whether it does what the library's function does where that is
    /// defined, and a difference for a null pointer is none (in a hosted program, a `strlen`
    /// that tests for one is the library's `strlen`).
    fn library_arguments(&self, ctx: &mut Ctx, fid: u32) -> bool {
        let top = self.frames.is_empty();
        if top && self.env.library_inputs {
            return true;
        }
        let p = self.prog();
        let f = &p.funcs[fid as usize];
        if !self.env.is_library(f) || (top && p.rust.contains_key(&fid)) {
            return false;
        }
        // (`memcpy`, `memmove`, `memset` and `strlen` have no bit of their own: every
        // built-in is off where all the bits are.)
        let bit = crate::c::ast::string_builtin(&f.name);
        let (off, unknown) = if top {
            let unit = (p.func_def_unit.get(fid as usize).copied().flatten())
                .or_else(|| p.func_unit.get(fid as usize).copied());
            match unit.and_then(|u| p.unit_output_off.get(u as usize).copied().flatten()) {
                Some(off) => (off, false),
                None => (0, true),
            }
        } else {
            self.builtins_off()
        };
        if off == BuiltinMask::MAX || off & bit != 0 {
            return false;
        }
        // (Where nothing says that the program is hosted, or how the unit was built, this is
        // the hosted reading of it, and the path says so: `verify::hosted_reading`.)
        ctx.hosted_guessed |= unknown || !self.env.hosted_known;
        true
    }

    /// Does a call of `f` mean what the C library's function of that name does, to the
    /// compiler of the code that makes it?  In a hosted program, where the name is the
    /// library's (C11 7.1.3).  And a call written `__builtin_NAME` (`Func::builtin`) whatever
    /// the program is: the built-in is the function the compiler documents, with the
    /// library's contract, under `-ffreestanding` and `-fno-builtin` as without them (GCC
    /// and clang compute `__builtin_strlen("abc")` and make `__builtin_strcpy(d, "text")`
    /// stores there too), and never the function the program defines under the plain name
    /// (`parse::Parser::builtin_function`, #242).  It is so by how the call is spelled, which
    /// the source says, not by what a symbol is called: an ordinary call `strlen(s)` of a
    /// freestanding program is a call of whatever function has that name, and is given none
    /// of this.
    ///
    /// This decides only what the source's call means.  Where the binary makes a call for
    /// it, what that call does is still the code it reaches, verified against the library's
    /// function (`verify::library_meaning`, `verify::own_definition`).
    ///
    /// Where nothing says whether the program is hosted (`CEnv::hosted_known`), an ordinary
    /// call is read as a hosted program's, and the path says that its reading rests on it
    /// (`Ctx::hosted_guessed`): the function is verified as a freestanding program's too,
    /// and is proved only if proved both ways (`verify::hosted_reading`).
    fn library_call(&self, ctx: &mut Ctx, f: &crate::c::ast::Func) -> bool {
        f.builtin || self.hosted_program(ctx)
    }

    /// Is the program a hosted one?  Where nothing says whether it is
    /// (`CEnv::hosted_known`) it is read as one, and the path says that it was
    /// (`Ctx::hosted_guessed`): the function is verified as a freestanding program's too
    /// (`verify::hosted_reading`).  Asked last, where the answer decides something.
    fn hosted_program(&self, ctx: &mut Ctx) -> bool {
        ctx.hosted_guessed |= !self.env.hosted_known;
        self.env.hosted
    }

    /// Is a call of `f` compared as a call one of the program's own functions that its
    /// callers take for the library's (`CEnv::is_library`, in code whose options leave the
    /// built-in on, `string_builtin_on`)?  Read by whether the program is hosted, which the
    /// path says where nothing does (`Ctx::hosted_guessed`).
    ///
    /// Not one that this reading of the program compares as a function of the program's own
    /// (`CEnv::plain_own`): its call is a call of that function, as in a unit that does not
    /// take it for the built-in.
    fn own_library(&self, ctx: &mut Ctx, fid: u32, f: &crate::c::ast::Func) -> bool {
        if !self.env.is_library(f) || self.env.plain_own.has(fid as usize) {
            return false;
        }
        ctx.hosted_guessed |= !self.env.hosted_known;
        self.string_builtin_on(ctx, f)
    }

    /// Is a call of `f`, one of the program's own functions that `CEnv::is_library` takes
    /// for the library's, a call of the compiler's built-in in the code that is running?
    /// Of `memcpy`, `memmove`, `memset` and `strlen`, always.  Of `memcmp`, `strcmp`,
    /// `strcpy` and `strchr`, where the options of the unit of every frame's function
    /// leave the built-in on: not in a unit built `-ffreestanding`, `-fno-builtin` or
    /// `-fno-builtin-strcmp` (or the like for another of the four).  In a unit that records
    /// nothing (and of which cverif was told nothing) the built-in is taken to be on, as
    /// in a hosted build, and the path says that it rests on it (`Ctx::hosted_guessed`):
    /// the function is verified with the built-in off there too (`verify::hosted_reading`).
    fn string_builtin_on(&self, ctx: &mut Ctx, f: &crate::c::ast::Func) -> bool {
        let bit = crate::c::ast::string_builtin(&f.name);
        if bit == 0 {
            return true;
        }
        let (off, unknown) = self.builtins_off();
        if off & bit != 0 {
            return false;
        }
        ctx.hosted_guessed |= unknown;
        true
    }

    /// Is a call of `f`, one of `memcpy`, `memmove` and `memset` that is read as the C
    /// library's function, a call of the compiler's built-in in the code that is running?
    /// Then its compiler takes of the arguments what the library's function is defined for:
    /// see the null pointers of a copy or a fill in `call`.
    ///
    /// A call written `__builtin_NAME`, always (`library_call`).  An ordinary one in a
    /// hosted program, where the name is the library's (C11 7.1.3), in code whose options
    /// leave the built-in on, as for the other functions of the library a hosted compiler
    /// knows (`string_builtin_on`, `allocation_alignment`): not in a unit built
    /// `-ffreestanding`, `-fno-builtin` or `-fno-builtin-memset` (or the like for another of
    /// the three, `ast::memory_builtin`), where the call is an ordinary one of whatever
    /// function the program links, and a null pointer an argument like another.  Where
    /// nothing says whether the program is hosted, or how a unit was built, this is the
    /// hosted reading of it, and the path says so (`Ctx::hosted_guessed`): the function is
    /// verified as a freestanding program's too (`verify::hosted_reading`).
    fn memory_builtin_on(&self, ctx: &mut Ctx, f: &crate::c::ast::Func) -> bool {
        if f.builtin {
            return true;
        }
        let (off, unknown) = self.builtins_off();
        if !self.env.hosted || off & crate::c::ast::memory_builtin(&f.name) != 0 {
            return false;
        }
        ctx.hosted_guessed |= unknown || !self.env.hosted_known;
        true
    }

    /// The functions of the C library that are not the compiler's built-ins in the
    /// code that is running (`Program::unit_output_off` of the unit of every frame's
    /// function: a call the compiler rewrites is rewritten in the unit it is written in, or
    /// in one it was inlined into), and whether the options of one of those units are not
    /// known.  All of them in Rust code, whose calls are no C compiler's.
    fn builtins_off(&self) -> (BuiltinMask, bool) {
        let p = self.prog();
        let (mut off, mut unknown) = (0, false);
        for f in &self.frames {
            let fid = f.func as usize;
            if p.rust.contains_key(&f.func) {
                off = BuiltinMask::MAX;
                continue;
            }
            let unit = (p.func_def_unit.get(fid).copied().flatten()).or_else(|| p.func_unit.get(fid).copied());
            match unit.and_then(|u| p.unit_output_off.get(u as usize).copied().flatten()) {
                Some(bits) => off |= bits,
                None => unknown = true,
            }
        }
        (off, unknown)
    }

    /// Is this call of the output function `name` of the C library one that writes nothing,
    /// which the compilers delete: `printf("")`, `printf("%s", "")`, `fprintf(f, "")`,
    /// `fprintf(f, "%s", "")`, `fputs("", f)` and `vprintf("", ap)`, the strings being string
    /// literals (or `const` arrays of constants)?
    ///
    /// GCC 16.2 deletes each of them at every level, `-O0` included, and clang 22.1 from
    /// `-O1` (but `vprintf`, and at `-Os` and `-Oz` `fputs`, where it also makes
    /// `fputs("", f)` of the `fprintf` with `"%s"`), where the value of the call is not
    /// used; neither does under `-ffreestanding` or `-fno-builtin`, nor GCC under
    /// `-fno-builtin-NAME` for the function called.  The arguments are evaluated as for any
    /// call, before it: `fprintf(next(), "")` still calls `next`.
    ///
    /// Why the call may go.  Where the function is the C library's (the assumption named,
    /// `verify::OUTPUT_AS_LIBRARY`, taken as `verify::output_call` takes it: where the
    /// options of every unit the call is made or inlined in are known and leave the
    /// built-in on; where they are not known the function is verified both ways, see
    /// `STRICT_NO_BUILTIN`), it writes the characters of its format, here none (C11
    /// 7.21.6.1, 7.21.7.4): no character reaches the stream, and no object of the program
    /// is written.  So the call is made an event the binary may leave out
    /// (`Event::can_elide`) that keeps world memory as it was (`Event::keeps_world`): the
    /// binary may use after it what it loaded before, whether it makes the call or not.
    /// The value of the call is the event's own symbol, which nothing binds where the binary
    /// makes no call: a source that uses it is matched only by a binary that computes the
    /// same for every value (so not by clang's 0 for `return printf("")`), or by one that
    /// makes the call.
    fn silent_output(&mut self, ctx: &mut Ctx, name: &str, vals: &[(T, bool)]) -> bool {
        if !matches!(name, "printf" | "vprintf" | "fprintf" | "fputs") {
            return false;
        }
        let (off, unknown) = self.builtins_off();
        if off & crate::c::ast::output_builtin(name) != 0
            || (unknown && no_builtins_guessed())
            || !self.prog().output_declared(name)
        {
            return false;
        }
        // (The string an argument points to, where it is one of constants.)
        let mut text = |this: &mut Self, i: usize| {
            let v = vals[i].0;
            if ctx.tm.width(v) != 32 {
                return None;
            }
            match this.literal(ctx, v).and_then(c_str) {
                Some(s) => Some(s.to_vec()),
                None => ctx.tm.as_const(v).and_then(|_| this.constant_string(ctx, v)),
            }
        };
        let empty = |s: Option<Vec<u8>>| s.is_some_and(|s| s.is_empty());
        let at = usize::from(name == "fprintf");
        let silent = match (name, vals.len() - at.min(vals.len())) {
            ("fputs" | "vprintf", 2) => empty(text(self, 0)),
            ("printf" | "fprintf", 1) => empty(text(self, at)),
            ("printf" | "fprintf", 2) => text(self, at).as_deref() == Some(b"%s") && empty(text(self, at + 1)),
            _ => false,
        };
        if silent {
            ctx.output_rewritten = true;
            ctx.output_guessed |= unknown;
        }
        silent
    }

    /// Whether code of a unit whose options are not recorded is running: the function of
    /// some frame (the innermost, or one it was called or inlined from) is defined there.
    fn in_guessed_unit(&self) -> bool {
        let p = self.prog();
        (self.frames.iter()).any(|f| {
            let fid = f.func as usize;
            (p.func_def_unit.get(fid).copied().flatten())
                .or_else(|| p.func_unit.get(fid).copied())
                .is_some_and(|u| p.unit_aliasing_guessed.get(u as usize).copied().unwrap_or(false))
        })
    }

    /// The aliasing rules that hold between the access being made, `x`, and an earlier one,
    /// `y`: none where either was made in code of a unit whose options are not recorded,
    /// when the build facts are read the way that asks most (see `aliasing`); and none
    /// where either was made in code held to no type-based rule (`in_untyped_unit`), which
    /// may meet anything.  Two accesses both made in code under the rule keep it, whatever
    /// ran between them: that is the pair their compiler reasoned about.
    fn pair_aliasing(&self, x: &Access, y: &Access) -> Aliasing {
        if x.untyped || y.untyped || (strictest(STRICT_TYPELESS) && (x.guessed || y.guessed)) {
            Aliasing::Off
        } else {
            iso_only(self.env.aliasing, x.gcc && y.gcc)
        }
    }

    /// `typed_rule` for a rule between the accesses `x` and `y`.
    fn pair_rule(&self, ctx: &mut Ctx, x: &Access, y: &Access) {
        if x.guessed || y.guessed {
            ctx.aliasing_guessed = true;
        }
    }

    /// A condition is about to be assumed because of the types of two accesses (or of an
    /// access and an object): where some unit's options are not recorded, that rests on its
    /// having been built with strict aliasing, and a proof that relies on it is verified
    /// again without (`Ctx::aliasing_guessed`).  That is so while code of such a unit runs
    /// and after it has (`guessed_ran`): the other access, or the pointer the object is
    /// told from, may be one that code made, and a function of a unit built with the rule
    /// that has it inline (at link time) is no reason to take the rule for it.
    fn typed_rule(&self, ctx: &mut Ctx) {
        if self.guessed_ran || self.in_guessed_unit() {
            ctx.aliasing_guessed = true;
        }
    }

    /// Does the function being verified store to no memory but its own locals, whatever it
    /// calls (`results::writes_nothing`, where that is so however its calls are taken:
    /// `CEnv::writes_no_memory`)?
    fn reads_only(&self) -> bool {
        (self.frames.first()).is_some_and(|f| self.env.writes_no_memory(f.func as usize))
    }

    /// May the local pointer `holder` point into global `g`?
    fn holds(&self, holder: Holder, g: u32) -> bool {
        holder.is_some_and(|k| self.env.holders.get(&k).is_some_and(|gs| gs.contains(&g)))
    }

    fn not_inside_global(&mut self, ctx: &mut Ctx, a: T, ty: TypeId, g: u32, base: T) {
        let p = self.prog();
        let gty = p.globals[g as usize].ty;
        if self.aliasing() == Aliasing::Off || p.aliases_all(ty) || p.aliases_all(gty) {
            return;
        }
        let (Some(size), Some(gsize)) = (p.size_of(ty), p.size_of(gty)) else {
            return;
        };
        if gsize == 0 || size == 0 || (gsize >= size && may_contain(p, gty, p.unqual(ty))) {
            return;
        }
        // The structure holds a union through which the compilers let an access touch the
        // object (`claim_reaches`), at a place they do not work out: nothing is assumed.
        if gsize >= size && claim_reaches(p, ty, gty, gcc_everywhere(p)) {
            return;
        }
        self.record_apart_from_object(ctx, a, size, base, gsize);
    }

    /// The record at `a` cannot be a subobject of this declared object.
    fn record_apart_from_object(&self, ctx: &mut Ctx, a: T, size: u32, base: T, gsize: u32) {
        let d1 = ctx.tm.sub(a, base);
        let n1 = ctx.tm.konst(32, gsize as u64);
        let in1 = ctx.tm.ult(d1, n1);
        let d2 = ctx.tm.sub(base, a);
        let n2 = ctx.tm.konst(32, size as u64);
        let in2 = ctx.tm.ult(d2, n2);
        let any = ctx.tm.or(in1, in2);
        let ok = ctx.tm.not(any);
        if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
            self.typed_rule(ctx);
            ctx.ub.push(ok);
        }
    }

    fn unsupported<V>(&self, what: &str, e: &Expr) -> R<V> {
        let file = self.prog().files.get(e.loc.file as usize).cloned().unwrap_or_default();
        Err(Stop::Unsupported(format!("{what} ({file}:{})", e.loc.line)))
    }

    /// The file-scope register variables a call of `fid` at `e` passes on to the functions
    /// that read them (r4 to r11 as bits 0 to 7), where the source says what each holds at
    /// the call.
    ///
    /// The callee reads the register as the caller leaves it, and the binary's call is
    /// compared with the registers the function's unit keeps for such variables as they
    /// were on entry (`Event::regs`).  That is what a variable holds in the source only
    /// where nothing the function under verification runs can have changed it since that
    /// function was entered (`results::register_use`).  A call that passes one on anywhere
    /// else is not compared.
    fn call_registers(&self, fid: u32, e: &Expr) -> R<u8> {
        let p = self.prog();
        let needs = match self.env.register_use.get(fid as usize) {
            Some(u) => u.needs,
            // (Not worked out for this environment: nothing is known below a call.)
            None if p.register_inputs.contains(&fid) => u8::MAX,
            None => 0,
        };
        let kept = self.reserved.iter().fold(0, |m, r| m | 1 << (r.0 - 4));
        if needs == 0 || (self.registers_held && needs & !kept == 0) {
            return Ok(needs);
        }
        let entry = self.frames.first().map(|f| f.func);
        let open = entry.and_then(|f| Some((f, self.env.register_use.get(f as usize)?.open?)));
        match open {
            Some((f, open)) => self.unsupported(
                &format!("call with implicit file-scope register inputs {}", open.describe(p, f)),
                e,
            ),
            None => self.unsupported("call with implicit file-scope register inputs", e),
        }
    }

    // ----- memory ---------------------------------------------------------

    fn read(&mut self, ctx: &mut Ctx, addr: T, size: u8) -> T {
        let v = self.read_raw(ctx, addr, size);
        // (Indeterminate contents a merged region left on one of its ways are read as the
        // value of the other: see `Ctx::indet_join`.)
        ctx.indet_read(v)
    }

    /// What memory holds at `addr`, the indeterminate contents a merged region left on one
    /// of its ways kept apart (see `Ctx::indet_join`).
    fn read_raw(&mut self, ctx: &mut Ctx, addr: T, size: u8) -> T {
        self.note_load(ctx, addr, size);
        self.peek_raw(ctx, addr, size)
    }

    fn note_load(&mut self, ctx: &mut Ctx, addr: T, size: u8) {
        self.loads += 1;
        self.rw.push((addr, size as u32, false));
        if ctx.region(addr).is_none() {
            self.world_loads += 1;
        }
    }

    /// Inspect memory for a snapshot without recording a source load.
    fn peek_raw(&self, ctx: &mut Ctx, addr: T, size: u8) -> T {
        let mut init = |ctx: &mut Ctx, a, s| self.env.initial(ctx, a, s, self.mem.epoch);
        ctx.mem_read(&self.mem, addr, size, &mut init)
    }

    fn check_bounds(&mut self, ctx: &mut Ctx, addr: T, size: u32, bounds: Bounds) -> R<()> {
        // A pointer computed from the address of a local variable designates that variable
        // or nothing: arithmetic that leaves the object (but for one past its end) and an
        // access outside it are undefined (C11 6.5.6p8), whatever route the value took.
        let bounds = bounds.or_else(|| {
            let (base, _) = ctx.private_split(addr)?;
            let n = self.objs.get(&base)?.0;
            (n > 0 && self.obj_types.contains_key(&base)).then_some((base, n))
        });
        let Some((base, osize)) = bounds else { return Ok(()) };
        if size > osize {
            return Err(Stop::Undefined);
        }
        let off = ctx.tm.sub(addr, base);
        let lim = ctx.tm.konst(32, (osize - size) as u64 + 1);
        let ok = ctx.tm.ult(off, lim);
        ctx.assume(ok)
    }

    /// The `len` bytes a library function of `<string.h>` accesses from `addr` (`memcpy`'s
    /// source and destination, `memset`'s destination) lie in the object `addr` points into,
    /// where that is a declared local of known size: "if an array is accessed beyond the end
    /// of an object, the behavior is undefined" (C11 7.24.1p1), and the pointer arithmetic
    /// that gave `addr` stays within the object too (6.5.6p8).  So `memcpy(d, raw + k, 20)`
    /// with `raw` an array of 65 bytes is defined only where `k + 20 <= 65`, as a load of
    /// `raw[k]` is defined only where `k < 65` (`check_bounds`, of which this is the same
    /// condition for an access of `len` bytes).  Sound: what is assumed is a condition for
    /// defined behaviour of the source, which a binary may rely on; it restricts which
    /// executions are compared, never what the binary must do in one (#81).  A pointer that
    /// is not one private base plus an offset free of private addresses (see
    /// `Ctx::private_split`) gives no condition, but for a constant length one of unknown
    /// target gives the condition a load of that many characters through it has
    /// (`whole_object_access`): the bytes lie inside a local the program gave away, or apart
    /// from it (a pointer an unknown callee wrote cannot reach past the end of the local it
    /// points into, #123).  A length that is not constant is bounded
    /// the same way: `len <= size` and the offset at most `size - len`.
    fn range_in_object(&mut self, ctx: &mut Ctx, addr: T, len: T) -> R<()> {
        if ctx.tm.width(addr) != 32 || ctx.tm.width(len) != 32 {
            return Ok(());
        }
        self.allocation_range(ctx, addr, len)?;
        if let Some(n) = ctx.tm.as_const(len) {
            if n == 0 {
                return Ok(());
            }
            let n = u32::try_from(n).unwrap_or(u32::MAX);
            self.check_bounds(ctx, addr, n, None)?;
            self.dyn_bounds(ctx, addr, n)?;
            // (And through a pointer of unknown target, as an access of the bytes as
            // characters: inside a local external code was given, or apart from it (#123).)
            return self.whole_object_access(ctx, addr, n, (UCHAR, None), None);
        }
        let Some((base, off)) = ctx.private_split(addr) else {
            return Ok(());
        };
        let Some(osize) = self
            .objs
            .get(&base)
            .map(|o| o.0)
            .filter(|&n| n > 0 && self.obj_types.contains_key(&base))
        else {
            return Ok(());
        };
        let total = ctx.tm.konst(32, osize as u64);
        let fits = ctx.tm.ule(len, total);
        let room = ctx.tm.sub(total, len);
        let low = ctx.tm.ule(off, room);
        let ok = ctx.tm.and(fits, low);
        ctx.assume(ok)
    }

    /// An access through a pointer of unknown target either lies wholly inside an exposed local
    /// or does not touch it: a pointer into the object cannot be used to reach beyond it.
    ///
    /// A variable's effective type is its declared type (C11 6.5p6): an lvalue of a type the
    /// variable cannot hold (a pointer read where an `int` lives) does not access it at all.
    ///
    /// `root` is the pointer the address was computed from by pointer arithmetic (`p` of
    /// `p[i]`, `*(p + i)` or `p->m`), when the lvalue says so.  Pointer arithmetic stays within
    /// the object its pointer operand points into (C11 6.5.6p8: leaving it, but for one past
    /// its end, is undefined, and so is an access one past the end), whatever the count, so
    /// the access lies in that object.  A pointer that cannot point into an exposed local (it
    /// was computed before the local's address was known to anyone, see
    /// `Ctx::may_point_into`) then gives an access that does not touch the local, even where
    /// the count could hold its address (a counter that a loop's step starts with as an
    /// unknown): that is assumed as a condition for defined behaviour.
    ///
    /// `noted`: the access as recorded (`note_lvalue`), where it was.  Through a union
    /// (`access_union`), its type says nothing against a variable the compilers let such
    /// an access touch (`union_reaches` for GCC; any, for clang).
    fn whole_object_access(
        &mut self,
        ctx: &mut Ctx,
        addr: T,
        size: u32,
        (ty, noted): (TypeId, Option<&Access>),
        root: Option<T>,
    ) -> R<()> {
        let gcc = gcc_everywhere(self.prog());
        let via = noted.and_then(|x| x.union);
        // The machine still sees the slots exposed at the last call. If a
        // block ended since, dereferencing that call's result cannot read
        // or write one of its dead locals (C11 6.2.4p2). The result predates
        // any new object given the slot. Apply this only at the access,
        // only to the result itself, and keep every still-live alias.
        if let Some(ev) = self.events.last()
            && ev.exposed.len() > self.mem.exposed.len()
            && ev.ret.is_some_and(|(r, _)| r == addr)
        {
            for e in &ev.exposed {
                if e.dyn_size.is_none() && !self.mem.exposed.iter().any(|x| x.base == e.base) {
                    let inside = ctx.inside(addr, e);
                    let outside = ctx.tm.not(inside);
                    ctx.assume(outside)?;
                }
            }
        }
        // A local whose lifetime has ended is no object any more, and a pointer to it is
        // indeterminate (C11 6.2.4p2): an access through a pointer of unknown target does
        // not touch the storage it had, unless a local that lives now, and that such a
        // pointer may point into, was given that storage (the two are then one place for
        // the binary, which the source does not know).  The binary still holds there what
        // the callees it lent the local to wrote (issue #190: the iterator of an inlined
        // function that is called again in each round of a loop, and the next element of
        // a list read after it returned).  (Said of C: Rust has no such pointer to follow.)
        if !self.dead_exposed.is_empty() && ctx.region(addr).is_none() && !self.rust_body() {
            for d in self.dead_exposed.clone() {
                if !ctx.may_point_into(addr, &d) {
                    continue;
                }
                let mut ok = self.disjoint(ctx, addr, size.max(1), d.base, d.size);
                for e in self.mem.exposed.clone() {
                    let inside = ctx.inside(addr, &e);
                    ok = ctx.tm.or(ok, inside);
                }
                ctx.assume(ok)?;
            }
        }
        if self.mem.exposed.is_empty() || ctx.region(addr).is_some() {
            return Ok(());
        }
        for e in self.mem.exposed.clone() {
            if !ctx.may_point_into(addr, &e) {
                continue;
            }
            // How far past the root the access begins, at least (a constant, or a term
            // whose bounds put it that far, `o->sub[i & 1]`); None where it may begin before
            // the root.  From there on the bytes from the root to the end of the access are
            // in one object (see `no_wrap`), the root's first byte included.
            let ahead = |ctx: &mut Ctx, r: T| {
                let d = ctx.tm.sub(addr, r);
                let (lo, _) = ctx.tm.srange(d, 0);
                (lo >= 0).then_some(lo)
            };
            // Where those bytes are more than the local holds, that object is not the local,
            // and the access does not touch it.  (So compilers keep a member `o->sub[i]` at
            // offset 12 of a pointer the program obtained after giving away an 8-byte local
            // in a register across a store to the local, strict aliasing or not.)
            let past = |ctx: &mut Ctx, r: T| {
                e.dyn_size.is_none() && ahead(ctx, r).is_some_and(|lo| lo + size as i64 > e.size as i64)
            };
            // An access through a structure reached by a pointer (`r->m`), and a local whose
            // declared type the compilers take such an access not to touch: one of another
            // structure type that neither holds that structure nor is held by it, a scalar
            // of a type the structure has no member of, and for GCC any object smaller
            // than the structure (see `note_access`, which says the same of an object the
            // source accesses by name).  A declared object has its declared type (C11
            // 6.5p6-7), so where both compilers agree the access does not touch the local;
            // GCC's reading alone counts in code GCC built with strict aliasing.
            let strange = |x: &Self| -> Option<bool> {
                let p = x.prog();
                let &decl = x.obj_types.get(&e.base)?;
                let a = noted.filter(|a| a.via.at.is_some() && record_of(p, a.base).is_some())?;
                if e.dyn_size.is_some()
                    || x.rust_body()
                    || x.aliasing() == Aliasing::Off
                    || p.aliases_all(decl)
                    || through_may_alias(p, a, false)
                {
                    return None;
                }
                let g = p.size_of(a.base).is_some_and(|n| n > e.size) || !may_reach_object(p, a, decl, true);
                let c = !may_reach_object(p, a, decl, false);
                // The unit's flags establish GCC's rule only in compiler
                // mode. An explicit ISO-only comparison excludes it (#226).
                match (a.gcc, g, c) {
                    (_, true, true) => Some(false),
                    (true, true, false) if x.aliasing() == Aliasing::Compiler => Some(true),
                    _ => None,
                }
            };
            if let Some(model) = strange(self) {
                self.typed_rule(ctx);
                let apart = self.disjoint(ctx, addr, size, e.base, e.size);
                if model {
                    ctx.assume_model_backed(apart)?;
                } else {
                    ctx.assume(apart)?;
                }
                continue;
            }
            // In Rust a root through which a structure was accessed on this path points
            // at an object of that structure type (see `claims`), which lies in the object
            // that holds the root's first byte, as the access does.  A local whose
            // declared type cannot hold that structure, or that is smaller than it, is not
            // that object, and the access does not touch it.
            let foreign = |x: &Self, ctx: &mut Ctx, r: T| {
                let p = x.prog();
                let Some(&decl) = x.obj_types.get(&e.base) else {
                    return false;
                };
                e.dyn_size.is_none()
                    && x.aliasing() != Aliasing::Off
                    && !p.aliases_all(decl)
                    && (x.claims.iter()).any(|&(a, ty)| {
                        a == r
                            && !p.aliases_all(ty)
                            && p.size_of(ty).is_some_and(|n| n > 0)
                            && !(e.size >= p.size_of(ty).unwrap_or(0)
                                && (may_contain(p, decl, p.unqual(ty)) || claim_reaches(p, ty, decl, gcc)))
                    })
                    && ahead(ctx, r).is_some()
                    && {
                        x.typed_rule(ctx);
                        true
                    }
            };
            if let Some(r) = root
                && ctx.region(r).is_none()
                && (!ctx.may_point_into(r, &e) || past(ctx, r) || foreign(self, ctx, r))
            {
                let off = ctx.tm.sub(addr, e.base);
                let osize = match e.dyn_size {
                    Some(total) => total,
                    None => ctx.tm.konst(32, e.size as u64),
                };
                let after = ctx.tm.ule(osize, off);
                let back = ctx.tm.sub(e.base, addr);
                let n = ctx.tm.konst(32, size as u64);
                let before = ctx.tm.ule(n, back);
                let apart = ctx.tm.and(after, before);
                ctx.assume(apart)?;
                continue;
            }
            // (Through a union that may reach the variable: as an access of its bytes.)
            let ty = match (via, self.obj_types.get(&e.base)) {
                (Some(u), Some(&decl)) if !gcc || union_reaches(self.prog(), u, decl) => UCHAR,
                (Some(_), None) => UCHAR,
                _ => ty,
            };
            if let Some(&decl) = self.obj_types.get(&e.base)
                && self.aliasing() != Aliasing::Off
                && !self.prog().aliases_all(decl)
                && !self.prog().aliases_all(ty)
                && !may_hold(self.prog(), decl, ty)
                && !open_union(self.prog(), decl, gcc)
            {
                self.typed_rule(ctx);
                self.assume_disjoint(ctx, addr, size, e.base, e.size)?;
                continue;
            }
            if e.dyn_size.is_none() && size > e.size {
                continue;
            }
            // Where the access was computed from a root by going forward a known number of
            // bytes, the bytes from the root on are in the local with it, or the access is
            // apart from the local (see `no_wrap`; `past` is where they cannot all be).
            if e.dyn_size.is_none()
                && let Some(r) = root.filter(|&r| ctx.region(r).is_none())
                && let Some(d) = ctx.tm.const_diff(addr, r).filter(|&d| d > 0 && d < 1 << 31)
                && d as u32 + size <= e.size
            {
                let from = ctx.tm.sub(r, e.base);
                let lim = ctx.tm.konst(32, (e.size - size - d as u32) as u64 + 1);
                let within = ctx.tm.ult(from, lim);
                let apart = self.disjoint(ctx, addr, size, e.base, e.size);
                let ok = ctx.tm.or(within, apart);
                ctx.assume(ok)?;
            }
            // An exposed local with a fixed declared size has the same
            // member layout guarantees as a named global.
            if e.dyn_size.is_none()
                && let Some(&decl) = self.obj_types.get(&e.base)
                && self.prog().size_of(decl) == Some(e.size)
                && self.scalar_in_aggregate(ctx, (addr, size, ty), (e.base, e.size, decl), noted)?
            {
                continue;
            }
            let off = ctx.tm.sub(addr, e.base);
            let (within, osize) = match e.dyn_size {
                Some(total) => {
                    let n = ctx.tm.konst(32, size as u64);
                    let fits = ctx.tm.ule(n, total);
                    let room = ctx.tm.sub(total, n);
                    let low = ctx.tm.ule(off, room);
                    (ctx.tm.and(fits, low), total)
                }
                None => {
                    let lim = ctx.tm.konst(32, (e.size - size) as u64 + 1);
                    (ctx.tm.ult(off, lim), ctx.tm.konst(32, e.size as u64))
                }
            };
            let after = ctx.tm.ule(osize, off);
            let back = ctx.tm.sub(e.base, addr);
            let n = ctx.tm.konst(32, size as u64);
            let before = ctx.tm.ule(n, back);
            let apart = ctx.tm.and(after, before);
            let ok = ctx.tm.or(within, apart);
            ctx.assume(ok)?;
        }
        Ok(())
    }

    /// An assignment is about to store to `addr`.  The stores its operands made as side
    /// effects (`a[i++] = v`) with no sequence point since are unsequenced relative to it:
    /// its store is sequenced after the values of its operands only (C11 6.5.16p3).
    ///
    /// Two unsequenced side effects on one scalar object are undefined (C11 6.5p2), and that
    /// is all that is assumed: of a side effect made through an lvalue of the scalar type of
    /// this store's (`one_scalar_object`: the same but for qualifiers, or the other of the
    /// signed and unsigned versions of it), at a place not known relative to it, that it is
    /// not at the same address.  Two stores that only
    /// share bytes (a `char` stored in a byte of the `int` the expression increments, an
    /// `int` in half of a `long long`, two members of a union) are not one scalar object:
    /// whether that is undefined can be argued both ways, as for a read (`parts_meet`), and
    /// what holds in both readings is that the two stores are made in one order or in the
    /// other.  The side effects were made first.  Where the order is turned round at this
    /// assignment (`sym::ORDER_STORES`) they are made again after its store: what is
    /// returned is what they left at their places, for `stores_again`.
    ///
    /// That other order is one of the source's only where nothing evaluated since the first
    /// of those side effects read what was stored since: a side effect that a value of the
    /// assignment was computed from comes before its store in every order.  Whether a load
    /// made since read it is decided on the path where the order is turned round, for a
    /// load whose place is not known relative to the stores made before it: the stores come
    /// after this one on the inputs where it did not, and stay before it on the others.
    /// (`pn->nodes[i] = ps->stack[--ps->top]`: clang keeps `ps->top` in a register and
    /// stores it after the loop.  With `&pn->nodes[i] == &ps->top` and the element read
    /// elsewhere, that is the store made first.)  Where a load is known to have read it,
    /// or what was done since is not all in `rw`, the order is not offered, and the binary
    /// is held to the one order.  No order with this store between two of the side effects
    /// is tried.  (A load made before the side effects of finding its place, `read_first`,
    /// read none of them: it is no concern of theirs.)  (`seq0`, `t0`: `access_seq` and
    /// `activity` before the assignment's operands were evaluated; `site`: the assignment.)
    ///
    /// Two stores that may share bytes cost much more to compare than two that do not, and
    /// most differences are ones on inputs where they do not: `sym::ORDER_APART` runs the
    /// function on those inputs only, for the driver to report such a difference early.
    ///
    /// None of this is a Rust function's.  Rust evaluates the operands of an assignment,
    /// side effects and all, before the assignment stores, and two of its places may be one
    /// object (two raw pointers to it): the store is made after them and nothing is assumed.
    fn unsequenced(
        &mut self,
        ctx: &mut Ctx,
        (seq0, t0): (u64, Activity),
        site: &Expr,
        addr: T,
        ty: TypeId,
    ) -> R<Vec<(Access, T)>> {
        if ctx.region(addr).is_some() || !self.c_orders() {
            return Ok(Vec::new());
        }
        let Some(size) = self.prog().size_of(ty) else {
            return Ok(Vec::new());
        };
        let sp = self.seq_points;
        let side: Vec<Access> = (self.accesses.iter())
            .filter(|y| y.store && y.seq > seq0 && y.sp == sp && y.guard.is_none())
            .cloned()
            .collect();
        // The inputs only on which this store shares no byte with any of them (see
        // `sym::ORDER_APART`): a path on which one is known to is none of theirs.
        if ctx.order & crate::sym::ORDER_APART != 0 {
            for y in side {
                let ok = self.disjoint(ctx, addr, size, y.addr, y.size);
                // (Not one of them where the source is defined under it already.)
                if !ctx.ub.contains(&ok) && !ctx.tm.is_true(ok) && !ctx.tm.is_false(ok) {
                    ctx.apart.push(ok);
                }
                ctx.assume(ok)?;
            }
            return Ok(Vec::new());
        }
        let mut meet: Vec<Access> = Vec::new();
        for y in side {
            // Where the two are known to lie relative to each other (members of one object)
            // there is nothing to assume.  (Not of one lvalue stored twice either,
            // `*p = (*p)++`, undefined as it is: it is held to the two orders.)
            if let Some(d) = ctx.tm.const_diff(addr, y.addr) {
                let d = d as u32;
                if d < y.size || d.wrapping_neg() < size {
                    meet.push(y);
                }
                continue;
            }
            // The same scalar object: two lvalues of one scalar type at one address (see
            // `one_scalar_object`).  (A bit-field is some bits of the bytes its access
            // covers, and a structure is not a scalar object though its members are:
            // nothing is assumed of those.  Nor of two scalar types of one size that are
            // not one type, an `int` and a pointer: where the unit's rules let accesses
            // through the two meet, they are two stores that share their bytes, made in
            // either order like those of two sizes.)
            let p = self.prog();
            let whole = |t: TypeId, n: u32| p.is_scalar(t) && p.size_of(t) == Some(n);
            if y.size == size
                && whole(ty, size)
                && whole(y.refty, y.size)
                && !y.via.bits
                && one_scalar_object(p, ty, y.refty)
            {
                let ne = ctx.tm.ne(addr, y.addr);
                ctx.assume(ne)?;
            }
            meet.push(y);
        }
        let mut seen: Vec<(T, u32)> = Vec::new();
        meet.retain(|y| {
            let new = !seen.contains(&(y.addr, y.size));
            seen.push((y.addr, y.size));
            new
        });
        if meet.is_empty() {
            return Ok(Vec::new());
        }
        // Whether the side effects may come after this store.  All that was stored from the
        // first of them on is then made after it, in the order it was made in: each of
        // them is a store of `rw`, a scalar's; no load made since read what one of those
        // stores stored (its value would be another); and every other store made since
        // lies apart from this one (it is not made again).
        let from = t0.3.min(self.rw.len());
        let mut first = self.rw.len();
        let mut free = self.events.len() + self.volatile.len() == t0.0;
        for y in &meet {
            match (from..self.rw.len()).find(|&k| self.rw[k] == (y.addr, y.size, true)) {
                Some(k) if (1..=8).contains(&y.size) => first = first.min(k),
                _ => free = false,
            }
        }
        // (Stores to world memory made otherwise than through an lvalue: more of them than
        // `rw` has.)
        let world = (self.rw[from..].iter())
            .filter(|t| t.2 && ctx.region(t.0).is_none())
            .count() as u64;
        free = free && self.mem.stores.saturating_sub(t0.2) <= world;
        // (Too many pairs to look at: not offered.)
        let since = self.rw.len() - first.min(self.rw.len());
        free = free && since.saturating_mul(since) <= MEET_PAIRS;
        // A load made since, at a place not known relative to a store made before it: whether
        // it read what that store stored depends on the input.  `reads`: for each such pair,
        // that the two share no byte, which is decided in the run with the stores first
        // (below).  A load known to share with such a store, or one of them in a local
        // object, as before: the order is not offered.
        let mut reads: Vec<T> = Vec::new();
        for k in first + 1..self.rw.len() {
            if !free {
                break;
            }
            let (b, bn, store) = self.rw[k];
            if store {
                free = meet.iter().any(|y| (y.addr, y.size) == (b, bn)) || !self.may_share(ctx, (addr, size), (b, bn));
                continue;
            }
            // (A load made before the stores that precede it here, `load_first`, read
            // none of them.)
            let made = (self.rw_early.iter().find(|x| x.0 == k)).map_or(k, |x| x.1.min(k));
            for j in first..made {
                let (a, an, stored) = self.rw[j];
                if !stored || !self.may_share(ctx, (a, an), (b, bn)) {
                    continue;
                }
                if ctx.tm.const_diff(a, b).is_some() || ctx.region(a).is_some() || ctx.region(b).is_some() {
                    free = false;
                    break;
                }
                let apart = self.disjoint(ctx, b, bn, a, an);
                if !reads.contains(&apart) {
                    reads.push(apart);
                }
            }
        }
        if !free {
            return Ok(Vec::new());
        }
        // Turned round only where no load made since the first side effect read what was
        // stored since: a decision of the path, like a branch of the source's, made in the
        // run with the stores first.  Nothing is assumed.  Where every such load lies apart
        // from the stores made before it, its value is what it would have been had those
        // stores not been made yet, so making them after this store is an order of the
        // source's; where one does not, the path keeps the order it was evaluated in,
        // which is one too, and has no point to turn round here (as before, when a load
        // that may have read one of them was reason enough).  Every input takes one of the
        // two sides and both are explored.  The decision comes before the point, so the
        // choice made at the point is a function of the branch decisions before it, as
        // `Ctx::order_point` requires.  (What the source is defined under already has two
        // of them apart: an access through an lvalue whose type the unit's rules keep
        // from the bytes just stored.  Not what holds in the compilers' model only: that
        // is the prover's to use, and to report.)
        let turned = ctx.order & crate::sym::ORDER_STORES != 0;
        reads.retain(|apart| !ctx.ub.contains(apart) || ctx.model.contains(apart));
        if turned {
            for apart in reads.drain(..) {
                if !ctx.branch(apart)? {
                    return Ok(Vec::new());
                }
            }
        }
        // (Its own point of the path: the assignment's node is the site of the orders of
        // its operands, and no expression lies at an odd address.)
        let (other, at) = ctx.order_point(crate::sym::ORDER_STORES, site as *const Expr as usize | 1);
        // The two may share bytes as far as is known here: the orders can be told apart.
        // The point is turned round by itself only where the function is run with the
        // stores first, which is done once, after the other orders (`verify_orders`):
        // compilers make the side effects first, and one such point per assignment turned
        // round in every run would be most of what is explored before a difference is
        // reported.
        if ctx.order & crate::sym::ORDER_STORES != 0 {
            ctx.order_noted(crate::sym::ORDER_STORES, at);
        } else {
            ctx.order_seen |= crate::sym::ORDER_STORES;
        }
        // (In a run with the side effects first, a load whose place is not known is not
        // decided, and the order is the one it was evaluated in.)
        if !other || !reads.is_empty() {
            return Ok(Vec::new());
        }
        let env = self.env;
        let epoch = self.mem.epoch;
        let mut init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, epoch);
        Ok(meet
            .into_iter()
            .map(|y| {
                let v = ctx.mem_read(&self.mem, y.addr, y.size as u8, &mut init);
                (y, v)
            })
            .collect())
    }

    /// The other order of an assignment's store and the side effects of its operands
    /// (`unsequenced`): the store is made, and the side effects come after it.  Each leaves
    /// at its place what it had left there (`again`), and is the latest store there for the
    /// rules between two accesses.
    fn stores_again(&mut self, ctx: &mut Ctx, again: Vec<(Access, T)>) {
        for (mut y, v) in again {
            let float = self.prog().is_float(y.refty);
            self.rw_store(y.addr, y.size);
            ctx.mem_write_typed(&mut self.mem, y.addr, y.size as u8, v, float);
            self.access_seq += 1;
            y.again.get_or_insert(y.seq);
            y.seq = self.access_seq;
            if self.accesses.len() >= MAX_ACCESSES {
                self.accesses.remove(0);
            }
            self.accesses.push(y);
        }
    }

    /// A load is about to read `addr`, and finding that place made stores as side effects
    /// (`a[i++]`, `s->items[--s->top]`).  Nothing sequences such a store before the read:
    /// the side effect of an increment or of an assignment is sequenced after the values
    /// of its operands only, and the read after the value of its operand, not after that
    /// operand's side effects (C11 6.5p1-2, 6.5.2.4p2, 6.5.16p3).  So the read is made
    /// before those stores or after them, and both are orders of the source's.  They were
    /// made first.  Whether the read is to be made before them instead (`load_first`): at
    /// its own point of the path, of the kind of the assignment's store made before the
    /// side effects of its operands (`sym::ORDER_STORES`, see `unsequenced`), since both
    /// are the stores of the operands made late, and a compiler that keeps a count in a
    /// register and stores it after a loop does both.  (clang, of `ps->stack[--ps->top]`
    /// in `tests/corpus/loops13.c`: its aliasing rule keeps the element from the count.
    /// Read without the rule, the element may be the count's bytes, and is read first.)
    ///
    /// Only where the two orders can be told apart and the other one is what memory held
    /// before the lvalue was evaluated: the read may share bytes with one of those stores,
    /// as far as is known; every store made to world memory since is such a side effect, a
    /// scalar's of `rw` with no sequence point after it; no store made since to a local
    /// object is one the read may see; nothing was called and no volatile object accessed;
    /// and no load made while finding the place may have read one of them (the place then
    /// depends on the side effect, which comes first).  Elsewhere the read is made after
    /// them as before, which is an order of the source's too.  Nothing is assumed: where
    /// the read and a store are one scalar object the behaviour is undefined (6.5p2), and
    /// both orders are compared there all the same.  On the inputs of `sym::ORDER_APART`
    /// the read shares no byte with them.  (`seq0`, `t0`: `access_seq` and `activity`
    /// before the lvalue was evaluated; `site`: the load.)
    fn read_first(&mut self, ctx: &mut Ctx, (seq0, t0): (u64, Activity), site: &Expr, addr: T) -> R<bool> {
        let Some(size) = self.prog().size_of(site.ty).filter(|n| (1..=8).contains(n)) else {
            return Ok(false);
        };
        if ctx.region(addr).is_some() || !self.c_orders() || self.events.len() + self.volatile.len() != t0.0 {
            return Ok(false);
        }
        let sp = self.seq_points;
        let side: Vec<(T, u32)> = (self.accesses.iter().rev())
            .take_while(|y| y.seq > seq0)
            .filter(|y| y.store && y.sp == sp && y.guard.is_none() && ctx.region(y.addr).is_none())
            .map(|y| (y.addr, y.size))
            .collect();
        let from = t0.3.min(self.rw.len());
        let since = self.rw.len() - from;
        if since.saturating_mul(since) > MEET_PAIRS {
            return Ok(false);
        }
        let mut world = 0;
        let mut shared: Vec<T> = Vec::new();
        for k in from..self.rw.len() {
            let (a, an, stored) = self.rw[k];
            if !stored {
                let read = (from..k).any(|j| {
                    let (b, bn, stored) = self.rw[j];
                    stored && ctx.region(b).is_none() && self.may_share(ctx, (b, bn), (a, an))
                });
                if read {
                    return Ok(false);
                }
                continue;
            }
            if ctx.region(a).is_some() {
                if self.may_share(ctx, (a, an), (addr, size)) {
                    return Ok(false);
                }
                continue;
            }
            world += 1;
            if !side.contains(&(a, an)) {
                return Ok(false);
            }
            if !self.may_share(ctx, (a, an), (addr, size)) {
                continue;
            }
            // (Not one that the source is defined under already: an lvalue whose type the
            // unit's rules keep from the bytes just stored.)
            let apart = self.disjoint(ctx, addr, size, a, an);
            let known = ctx.ub.contains(&apart) && !ctx.model.contains(&apart);
            if !known && !shared.contains(&apart) {
                shared.push(apart);
            }
        }
        // (Each of those stores one of the side effects, and nothing else stored: a store
        // at the place of one, with a sequence point after it, comes before the read.)
        if shared.is_empty() || self.mem.stores.saturating_sub(t0.2) != world || side.len() as u64 != world {
            return Ok(false);
        }
        if ctx.order & crate::sym::ORDER_APART != 0 {
            for ok in shared {
                if !ctx.ub.contains(&ok) && !ctx.tm.is_true(ok) && !ctx.tm.is_false(ok) {
                    ctx.apart.push(ok);
                }
                ctx.assume(ok)?;
            }
            return Ok(false);
        }
        // (Its own point: no expression lies at an odd address, and the load is no
        // assignment, whose node is the site of `unsequenced`.)
        let (other, at) = ctx.order_point(crate::sym::ORDER_STORES, site as *const Expr as usize | 1);
        if ctx.order & crate::sym::ORDER_STORES != 0 {
            ctx.order_noted(crate::sym::ORDER_STORES, at);
        } else {
            ctx.order_seen |= crate::sym::ORDER_STORES;
        }
        Ok(other)
    }

    /// The other order of a load and the side effects of finding its place (`read_first`):
    /// the load reads what memory held before them, which is memory as it was before the
    /// first of them was made (`before`: every store made to world memory since is one of
    /// them, and no store made since to a local object is one the load may see).  The load
    /// is then known to `unsequenced` as one made before those stores (`rw_early`).  Where
    /// that memory was not kept (no run of `sym::ORDER_STORES`, or a store not made by
    /// `store`), the load is made after them: the order they were evaluated in.
    fn load_first(&mut self, ctx: &mut Ctx, t0: Activity, addr: T, ty: TypeId, bounds: Bounds) -> R<T> {
        let from = t0.3.min(self.rw.len());
        let first = (from..self.rw.len()).find(|&k| self.rw[k].2 && ctx.region(self.rw[k].0).is_none());
        let kept = first.and_then(|k| Some((k, self.before.iter().position(|b| b.0 == k)?)));
        let Some((first, at)) = kept else {
            return self.load(ctx, addr, ty, bounds);
        };
        // (The logs only, and put back: a load stores nothing.)
        let mut then = std::mem::take(&mut self.before[at].1);
        std::mem::swap(&mut self.mem.world, &mut then.world);
        std::mem::swap(&mut self.mem.private, &mut then.private);
        let k0 = self.rw.len();
        let v = self.load(ctx, addr, ty, bounds);
        std::mem::swap(&mut self.mem.world, &mut then.world);
        std::mem::swap(&mut self.mem.private, &mut then.private);
        self.before[at].1 = then;
        self.rw_early.extend((k0..self.rw.len()).map(|k| (k, first)));
        v
    }

    /// The access `x` being made does not overlap the earlier access `y`, where `y` was made
    /// at all; `model`: in the compilers' reading of the language only.
    fn assume_apart(&mut self, ctx: &mut Ctx, x: &Access, y: &Access, model: bool) -> R<()> {
        let mut ok = self.disjoint(ctx, x.addr, x.size, y.addr, y.size);
        if let Some(g) = y.guard {
            let ng = ctx.tm.not(g);
            ok = ctx.tm.or(ng, ok);
        }
        match model {
            false => ctx.assume(ok),
            // (GCC's own rule where both were made in code it built with it.)
            true if x.gcc && y.gcc => ctx.assume_model_backed(ok),
            true => ctx.assume_model(ok),
        }
    }

    fn assume_disjoint(&self, ctx: &mut Ctx, a: T, an: u32, b: T, bn: u32) -> R<()> {
        let ok = self.disjoint(ctx, a, an, b, bn);
        ctx.assume(ok)
    }

    fn disjoint(&self, ctx: &mut Ctx, a: T, an: u32, b: T, bn: u32) -> T {
        let d1 = ctx.tm.sub(a, b);
        let d2 = ctx.tm.sub(b, a);
        let (kb, ka) = (ctx.tm.konst(32, bn as u64), ctx.tm.konst(32, an as u64));
        let c1 = ctx.tm.ule(kb, d1);
        let c2 = ctx.tm.ule(ka, d2);
        ctx.tm.and(c1, c2)
    }

    /// The lifetime of the objects at `gone` ends: those of a constant size whose address
    /// the outside world knew (`Mem::exposed`) are kept as dead ones, the latest few (each
    /// costs a condition per access through a pointer of unknown target).
    fn retire(&mut self, gone: &[T]) {
        const KEPT: usize = 4;
        for e in &self.mem.exposed {
            if e.dyn_size.is_none() && e.size > 0 && gone.contains(&e.base) {
                self.dead_exposed.retain(|d| d.base != e.base);
                self.dead_exposed.push(e.clone());
            }
        }
        let n = self.dead_exposed.len();
        if n > KEPT {
            self.dead_exposed.drain(..n - KEPT);
        }
    }

    /// Record an access to world memory and add what the language guarantees about it:
    ///
    /// * a load does not read memory last stored through an lvalue of an incompatible type
    ///   (C11 6.5p7), so it does not overlap an earlier such store unless something compatible
    ///   was stored there since;
    /// * an object modified while a `restrict` pointer is live is accessed either only through
    ///   that pointer or never through it (C11 6.7.3.1).
    ///
    /// Like other conditions for defined behaviour these are only used where the plain path
    /// condition does not settle a question.
    /// A dereference of `n` bytes of type `lty` at `a` through a pointer of unknown origin,
    /// and an object of type `gty` the source accesses by name (`inside_or_apart`).  Apart
    /// for certain when the object is sealed, or (type-based rules in force) when its type
    /// cannot be accessed through `lty`.  Otherwise not partly inside it: by the standard for
    /// a scalar, which is the access itself; for a structure or an array, of which a member
    /// access reads a part only, only by the compilers' reading that a whole object of that
    /// type is at `a` (an access to `p->v` with `p` pointing one byte into a declared
    /// structure is a byte access by the letter of C11 6.5p7).
    fn apart_from_named(
        &mut self,
        ctx: &mut Ctx,
        (a, n, lty): (T, u32, TypeId),
        (base, size, gty): (T, u32, TypeId),
        sealed: bool,
    ) -> R<()> {
        let p = self.prog();
        let any = p.aliases_all(lty) || p.aliases_all(gty);
        let typed = self.aliasing() != Aliasing::Off && !any;
        if sealed || (typed && !may_hold(p, gty, lty) && !open_union(p, gty, gcc_everywhere(p))) {
            if !sealed {
                self.typed_rule(ctx);
            }
            return inside_or_apart(ctx, a, n, base, size, true, None);
        }
        if matches!(p.ty(p.unqual(lty)), Type::Record(_) | Type::Array(..)) {
            // (In C a dereference says nothing of a whole structure there, see `Via`: what
            // holds of each access through it is said when the access is made.)
            if !self.rust_body() {
                return Ok(());
            }
            // (Not for a structure with a union through which the compilers let an access
            // touch the object, see `claim_reaches`: they do not work out where.)
            if size >= n && claim_reaches(p, lty, gty, gcc_everywhere(p)) {
                return Ok(());
            }
            if self.aliasing() == Aliasing::Compiler && !any {
                self.typed_rule(ctx);
                return inside_or_apart(ctx, a, n, base, size, false, Some(self.in_gcc_units()));
            }
            return Ok(());
        }
        if self.scalar_in_aggregate(ctx, (a, n, lty), (base, size, gty), None)? {
            return Ok(());
        }
        inside_or_apart(ctx, a, n, base, size, false, None)
    }

    /// A store through a structure a pointer points to, and an object the source accesses
    /// by name on this path: where the compilers take such a store to change no access to
    /// the object whatever (`may_reach_object`; for GCC also an object smaller than the
    /// structure, or than what lies before the member with it), the store is apart from
    /// the whole object.  The same as `path_rule` says of the store and each access to the
    /// object by name, said once: a condition on the pointer that holds for the accesses
    /// the path makes later, in the rounds of a loop too.
    fn store_apart_from_object(&mut self, ctx: &mut Ctx, x: &Access, (base, size, gty): (T, u32, TypeId)) -> R<()> {
        let p = self.prog();
        // (Nor once code held to no type-based rule has run: the object may have been
        // named there, see `aliasing`.)
        if !x.store
            || x.via.at.is_none()
            || record_of(p, x.base).is_none()
            || self.untyped_ran
            || self.pair_aliasing(x, x) == Aliasing::Off
            || p.aliases_all(gty)
            || through_may_alias(p, x, false)
            || ctx.tm.const_diff(x.addr, base).is_some()
        {
            return Ok(());
        }
        let past = (x.via.span).is_some_and(|(lo, _)| lo.saturating_add(x.size) > size);
        let g = p.size_of(x.base).is_some_and(|n| n > size) || past || !may_reach_object(p, x, gty, true);
        let c = !may_reach_object(p, x, gty, false);
        let gcc = x.gcc && gcc_everywhere(p);
        // (As `path_rule`: what both take holds whatever built the code, and is the
        // declared type's own rule unless the object could hold such a structure.)
        let model = match (gcc, g, c) {
            (_, true, true) => may_contain(p, gty, p.unqual(x.base)),
            (true, true, false) => true,
            _ => return Ok(()),
        };
        if model && self.pair_aliasing(x, x) != Aliasing::Compiler {
            return Ok(());
        }
        self.pair_rule(ctx, x, x);
        let ok = self.disjoint(ctx, x.addr, x.size, base, size);
        match (model, gcc) {
            (false, _) => ctx.assume(ok),
            (true, true) => ctx.assume_model_backed(ok),
            (true, false) => ctx.assume_model(ok),
        }
    }

    fn scalar_in_aggregate(
        &self,
        ctx: &mut Ctx,
        (a, n, lty): (T, u32, TypeId),
        (base, size, gty): (T, u32, TypeId),
        local_access: Option<&Access>,
    ) -> R<bool> {
        let p = self.prog();
        if self.aliasing() == Aliasing::Off || p.aliases_all(lty) || p.aliases_all(gty) {
            return Ok(false);
        }
        let model = open_union(p, gty, gcc_everywhere(p));
        if model {
            // A bit-field anywhere in the object prevents using clang's
            // type tags. For a local of a live frame the access tells us
            // which compiler built the declaration too: x.gcc covers
            // every frame on the call stack. An unrelated unit without
            // build records need not hide the ordinary scalar fields.
            let Some(x) = local_access else { return Ok(false) };
            if self.aliasing() != Aliasing::Compiler
                || !x.gcc
                || x.guessed
                || x.union.is_some()
                || x.via.bits
                || through_may_alias(p, x, true)
                || p.typeless(gty)
                || self.rust_body()
                || !self.frames.iter().any(|f| f.locals.contains(&base))
            {
                return Ok(false);
            }
            let mut unions = Vec::new();
            unions_in(p, gty, 0, &mut unions);
            if !unions.is_empty() {
                return Ok(false);
            }
        }
        // A scalar access inside a declared object reaches a member of a type it may be
        // read with (C11 6.5p6-7: a declared object's effective type is its declared type,
        // and each of its members has its own): it lies at one of those members' places, or
        // the object is apart.  (Where the places are not known, inside anywhere.)
        if matches!(p.ty(p.unqual(gty)), Type::Record(_) | Type::Array(..))
            && let c = class(p, lty)
            && !matches!(c, Class::Char | Class::Other)
            && let Some(at) = scalar_places(p, gty, c, n)
        {
            self.typed_rule(ctx);
            let d = ctx.tm.sub(a, base);
            let mut ok = {
                let d2 = ctx.tm.sub(base, a);
                let nn = ctx.tm.konst(32, n as u64);
                let before = ctx.tm.ule(nn, d2);
                let sz = ctx.tm.konst(32, size as u64);
                let after = ctx.tm.ule(sz, d);
                ctx.tm.and(before, after)
            };
            for (start, stride, count) in at {
                let st = ctx.tm.konst(32, start as u64);
                let rel = ctx.tm.sub(d, st);
                let span = ctx.tm.konst(32, stride as u64 * (count as u64 - 1) + 1);
                let inside = ctx.tm.ult(rel, span);
                let here = if count > 1 && stride > 1 && stride.is_power_of_two() {
                    let mask = ctx.tm.konst(32, stride as u64 - 1);
                    let low = ctx.tm.and(rel, mask);
                    let zero = ctx.tm.konst(32, 0);
                    let aligned = ctx.tm.eq(low, zero);
                    ctx.tm.and(inside, aligned)
                } else if count > 1 {
                    // (A stride that is no power of two: anywhere in the run, as before.)
                    inside
                } else {
                    ctx.tm.eq(d, st)
                };
                ok = ctx.tm.or(ok, here);
            }
            if model {
                ctx.assume_model_backed(ok)?;
            } else if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                ctx.ub.push(ok);
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn note_access(
        &mut self,
        ctx: &mut Ctx,
        place: (T, u32),
        path: (TypeId, Option<u32>, Option<TypeId>),
        refty: TypeId,
        store: bool,
    ) -> R<()> {
        self.note_via(ctx, place, path, refty, (store, Via::default()))?;
        Ok(())
    }

    /// `note_access` with how the path was walked; gives the access as recorded.
    fn note_via(
        &mut self,
        ctx: &mut Ctx,
        (addr, size): (T, u32),
        (base, off, union): (TypeId, Option<u32>, Option<TypeId>),
        refty: TypeId,
        (store, via): (bool, Via),
    ) -> R<Option<Access>> {
        if ctx.region(addr).is_some() || size == 0 {
            return Ok(None);
        }
        if ctx.tm.as_const(addr).is_some() && !self.plain.contains(&(addr, size)) {
            self.plain.push((addr, size));
        }
        if self.plain_terms.len() < MAX_PLAIN_TERMS && !self.plain_terms.contains(&(addr, size, store)) {
            self.plain_terms.push((addr, size, store));
        }
        self.catch_up_volatile(ctx, addr, size);
        if !store && (1..=8).contains(&size) {
            let piece = (self.mem.epoch, addr, size as u8);
            if !self.loaded.contains(&piece) {
                if self.loaded.len() >= MAX_LOADED {
                    self.loaded.remove(0);
                }
                self.loaded.push(piece);
            }
        }
        let p = self.prog();
        self.access_seq += 1;
        let x = Access {
            event: self.events.len(),
            seq: self.access_seq,
            addr,
            size,
            base,
            refty,
            off,
            union,
            via,
            store,
            sp: self.seq_points,
            again: None,
            guard: None,
            guessed: self.in_guessed_unit(),
            untyped: self.in_untyped_unit(),
            gcc: self.access_in_gcc_units(base, union),
            typeless: self.typeless_units() == Some(true),
            unsure: self.access_unsure(base, union),
        };
        let noted = x.clone();
        for i in 0..self.named.len() {
            let (base, size, _, gty, _) = self.named[i];
            self.store_apart_from_object(ctx, &x, (base, size, gty))?;
        }
        if x.store
            && self.events.is_empty()
            && !self.prior.is_empty()
            && x.gcc
            && !x.guessed
            && self.aliasing() == Aliasing::Compiler
        {
            for Prior { addr, base, ty, off } in self.prior.clone() {
                if x.addr == addr || ctx.tm.const_diff(x.addr, addr).is_some() {
                    continue;
                }
                let Some(size) = p.size_of(ty) else { continue };
                let y = Access {
                    addr,
                    base,
                    refty: ty,
                    size,
                    off: Some(off),
                    union: None,
                    via: Via::default(),
                    store: false,
                    ..x.clone()
                };
                if !types_may_alias(p, &x, &y, true) {
                    self.assume_apart(ctx, &x, &y, true)?;
                }
            }
        }
        let earlier = std::mem::take(&mut self.accesses);
        let mut result = Ok(());
        'outer: for (i, y) in earlier.iter().enumerate() {
            if y.addr == x.addr || ctx.tm.const_diff(x.addr, y.addr).is_some() {
                continue;
            }
            let aliasing = self.pair_aliasing(&x, y);
            let typed = aliasing != Aliasing::Off;
            // Type-based rule: this load against an earlier store.
            if typed && !x.store && y.store && !lvalues_may_alias(p, &x, y, x.gcc && y.gcc) {
                // The latest store sets the effective type of allocated
                // storage. A compatible store through another pointer can
                // replace y: the pointers need only agree at execution time.
                let may_overlap = |a: &Access, b: &Access| match ctx.tm.const_diff_by_forms(a.addr, b.addr) {
                    Ok(Some(d)) => (d as u32) < b.size || (d as u32).wrapping_neg() < a.size,
                    _ => true,
                };
                // (Not a store made again after `y`, `stores_again`: the two are
                // unsequenced, and where `y` is the later of them this load reads what
                // `y` stored, which is undefined.  What is undefined in one of the orders
                // the language allows is undefined: the compiler may have made that one.
                // The run with the side effects first leaves the same inputs out, by this
                // rule as it was: there `y` is the latest store.)
                let superseded = earlier[i + 1..].iter().any(|z| {
                    z.store
                        && z.again.is_none_or(|first| first > y.seq)
                        && may_overlap(&x, z)
                        && may_overlap(y, z)
                        && lvalues_may_alias(p, &x, z, x.gcc && z.gcc)
                });
                if !superseded {
                    self.pair_rule(ctx, &x, y);
                    result = self.assume_apart(ctx, &x, y, false);
                    if result.is_err() {
                        break 'outer;
                    }
                    continue;
                }
            }
            // What GCC and clang each take of the two accesses where the paths say more
            // than the types (`path_rule`): against an object accessed by name, and
            // between two members of one structure type.
            if typed
                && (x.store || y.store)
                && let Some(model) = path_rule(p, &x, y)
                && (!model || aliasing == Aliasing::Compiler)
            {
                self.pair_rule(ctx, &x, y);
                result = self.assume_apart(ctx, &x, y, model);
                if result.is_err() {
                    break 'outer;
                }
                continue;
            }
            // A prior load alone does not set the effective type for
            // subsequent accesses to allocated storage (C11 6.5p6). Even
            // if we read x before y, both reads may be defined where
            // the addresses coincide, e.g. in fresh calloc storage.
            // The compilers' model: no two accesses of incompatible types, one of them a
            // store, touch the same memory.  The cases above are the part of it that the
            // standard states; the rest (a store after a load or after another store, which
            // for allocated storage gives the memory a new type) is what `-fstrict-aliasing`
            // means in GCC and clang, and is kept apart so that a proof resting on it says so.
            if aliasing == Aliasing::Compiler && (x.store || y.store) && !types_may_alias_unsure(p, &x, y) {
                self.pair_rule(ctx, &x, y);
                result = self.assume_apart(ctx, &x, y, true);
                if result.is_err() {
                    break 'outer;
                }
                continue;
            }
            // Where the types do not tell them apart, two members of one structure type
            // that do not share a byte: the structures
            // they belong to are the same object or two objects, which do not overlap in
            // part, so the members are apart whatever their types.  The compilers tell such
            // accesses apart by their paths (GCC's component references, clang's
            // structure-path type information), character-typed members included.
            // (Used for a load against a store where one of them has a character type,
            // which is where the types say nothing and a compiler's reordering shows: for
            // every pair of members it made the conditions of a path several times larger.)
            if aliasing == Aliasing::Compiler
                && x.store != y.store
                && [x.refty, y.refty]
                    .iter()
                    .any(|&t| matches!(p.unqual(t), UCHAR | SCHAR | BOOL) || p.size_of(t) == Some(1))
                && !through_may_alias(p, &x, false)
                && !through_may_alias(p, y, false)
                // (clang follows no path through a union: GCC's reading only.)
                && ((x.gcc && y.gcc) || (x.union.is_none() && y.union.is_none()))
                && let (Some(ox), Some(oy)) = (x.off, y.off)
                && let (Type::Record(a), Type::Record(b)) = (p.ty(p.unqual(x.base)), p.ty(p.unqual(y.base)))
                && a == b
                && (ox + x.size <= oy || oy + y.size <= ox)
            {
                self.pair_rule(ctx, &x, y);
                result = self.assume_apart(ctx, &x, y, true);
                if result.is_err() {
                    break 'outer;
                }
                continue;
            }
            // restrict: one access through the pointer, one not, at least one of them a store.
            if x.store || y.store {
                for k in 0..self.restricts.len() {
                    let (ptr, since) = self.restricts[k];
                    if y.seq < since {
                        continue;
                    }
                    let (bx, by) = (ctx.mentions(x.addr, ptr), ctx.mentions(y.addr, ptr));
                    if bx == by {
                        continue;
                    }
                    // The other pointer must provably not be derived from the restrict pointer:
                    // it is computed from the function's other inputs alone.
                    let other = if bx { y.addr } else { x.addr };
                    if !ctx.pristine(other) {
                        continue;
                    }
                    result = self.assume_apart(ctx, &x, y, false);
                    if result.is_err() {
                        break 'outer;
                    }
                    break;
                }
            }
        }
        self.accesses = earlier;
        result?;
        if !self.accesses.iter().any(|y| {
            y.guard.is_none()
                && y.addr == x.addr
                && y.size == x.size
                && y.store == x.store
                && y.refty == x.refty
                && y.base == x.base
        }) || x.store
        {
            if self.accesses.len() >= MAX_ACCESSES {
                self.accesses.remove(0);
            }
            self.accesses.push(x);
        }
        Ok(Some(noted))
    }

    /// Constant addresses (address, size) accessed through ordinary (non-volatile) lvalues on this path.
    pub fn plain_accesses(&self, ctx: &Ctx) -> Vec<(u32, u32)> {
        self.plain
            .iter()
            .filter_map(|&(a, n)| Some((ctx.tm.as_const(a)? as u32, n)))
            .collect()
    }

    /// Mark the source's volatile store `k` (with the high word of a 64-bit one) a store to
    /// ordinary memory, and make it there.
    fn volatile_ordinary(&mut self, ctx: &mut Ctx, k: usize) {
        let a = self.volatile[k].clone();
        let (size, val) = if a.half == 1 {
            let hi = self.volatile[k + 1].val;
            self.volatile[k + 1].ordinary = true;
            (8, ctx.tm.concat(hi, a.val))
        } else {
            (a.size, a.val)
        };
        self.volatile[k].ordinary = true;
        ctx.mem_write_typed(&mut self.mem, a.addr, size, val, a.float);
    }

    /// What world memory has seen so far on this path: accesses noted, loads from it, stores
    /// to it, calls.  (A local's own memory is apart from the store's object.)
    fn world_mark(&self) -> (u64, u64, u64, usize) {
        (self.access_seq, self.world_loads, self.mem.stores, self.events.len())
    }

    /// An ordinary access of `size` bytes at `addr`, the first thing done to world memory
    /// since the last volatile store, which touches the bytes it stored: the object is
    /// ordinary memory (see `volatile_write`), so that store is made in memory now, which is
    /// as if it had been made then, nothing having read or written world memory or called
    /// anything in between.
    fn catch_up_volatile(&mut self, ctx: &mut Ctx, addr: T, size: u32) {
        let Some((k, mark)) = self.vol_pending.take() else {
            return;
        };
        if mark != self.world_mark() || self.volatile.len() != k + 1 + (self.volatile[k].half == 1) as usize {
            return;
        }
        let a = &self.volatile[k];
        let n = if a.half == 1 { 8 } else { a.size as i64 };
        let touches = ctx.tm.const_diff(addr, a.addr).is_some_and(|d| {
            let d = d as u32 as i32 as i64;
            d < n && d + size as i64 > 0
        });
        if touches {
            self.mem.stores -= 1;
            self.volatile_ordinary(ctx, k);
        }
    }

    /// The accesses to world memory this path makes through ordinary (non-volatile) lvalues:
    /// (address, size, a store).  Bytes one of them covers belong to an object that is not
    /// defined volatile, as far as this path goes: referring to an object defined with a
    /// volatile-qualified type through a non-volatile lvalue is undefined (C11 6.7.3p6), so
    /// under the assumption that the source has no undefined behaviour the source's volatile
    /// accesses there are accesses through a volatile lvalue to ordinary memory (see
    /// `thumb::exec::Machine::volatile_access`).  Only the first `MAX_PLAIN_TERMS` are kept:
    /// one missing only proves less.
    pub fn plain_terms(&self) -> Vec<(T, u32, bool)> {
        self.plain_terms.clone()
    }

    /// A bit-field access: the bytes holding the field, as a member of its structure.  No
    /// pointer can point to a bit-field, so it is recorded as a character member (another
    /// scalar access overlaps it only if the structure has an addressable member of that type).
    fn note_bits(&mut self, ctx: &mut Ctx, lv: &Expr, record: T, store: bool) -> R<T> {
        let EK::BitField(_, off, bit, width) = lv.kind else {
            unreachable!()
        };
        // A private volatile bit-field is not a separately modelled slot.
        self.note_rt_volatile(lv, store);
        let addr = ctx.tm.add_const(record, off as u64);
        let size = (bit as u32 + width as u32).div_ceil(8);
        // The lvalue gave us its record's address. The actual access
        // extends only through the last byte containing the field.
        let root = self.take_access_root(record);
        self.same_object(ctx, addr, size, root)?;
        let union = access_union(self.prog(), lv);
        let via = Via {
            bits: true,
            ..self.via(ctx, lv, addr, size)?
        };
        self.note_via(
            ctx,
            (addr, size),
            (access_base(lv), access_offset(lv), union),
            UCHAR,
            (store, via),
        )?;
        Ok(addr)
    }

    fn note_lvalue(&mut self, ctx: &mut Ctx, lv: &Expr, addr: T, store: bool) -> R<()> {
        let size = self.prog().size_of(lv.ty).unwrap_or(0);
        let union = access_union(self.prog(), lv);
        let via = self.via(ctx, lv, addr, size)?;
        if !self.allocations.is_empty() && size > 0 {
            self.allocation_access(ctx, via, addr, size)?;
        }
        self.noted = self.note_via(
            ctx,
            (addr, size),
            (access_base(lv), access_offset(lv), union),
            lv.ty,
            (store, via),
        )?;
        Ok(())
    }

    /// How the path of the lvalue `lv`, found at `addr`, was walked (see `Via`).
    ///
    /// Where the path starts at a dereference of a pointer nothing is known of, the bytes
    /// from that pointer to the end of the access lie in one object: a member's address
    /// is computed from the pointer by pointer arithmetic (C11 6.5.6p8; what clang's
    /// `inbounds` says, and why GCC takes a member at offset 4 not to change a 4-byte
    /// object).  They are inside an object the source accesses by name or apart from it,
    /// as an access of those bytes (`apart_from_named`).
    fn via(&mut self, ctx: &mut Ctx, lv: &Expr, addr: T, size: u32) -> R<Via> {
        let p = self.prog();
        if self.rust_body() || ctx.region(addr).is_some() || size == 0 {
            return Ok(Via::default());
        }
        let mut via = Via {
            span: access_span(p, lv),
            inner: access_inner(lv),
            ..Via::default()
        };
        // (Where the lvalue lies in the object the path starts from, if that is known now.)
        let within = |ctx: &mut Ctx, base: T| ctx.tm.const_diff(addr, base).filter(|&d| d < 1 << 31).map(|d| d as u32);
        if let Some(g) = access_global(lv) {
            // (An object the compiler broke up is accessed part by part: see `lvalue`.)
            if self.env.split.contains_key(&g) {
                return Ok(via);
            }
            let gty = p.globals[g as usize].ty;
            let base = self.global_addr(ctx, g);
            if ctx.region(base).is_none() {
                via.named = Some((base, p.size_of(gty).unwrap_or(0), gty));
                if let Some(d) = within(ctx, base) {
                    via.span = Some((d, d.saturating_add(size)));
                }
            }
            return Ok(via);
        }
        let Some(deref) = access_base_deref(lv) else {
            return Ok(via);
        };
        let key = deref as *const Expr as usize;
        if let Some(i) = self.derefs.iter().rposition(|d| d.0 == key) {
            self.deref_taken.retain(|d| d.0 != key);
            if self.deref_taken.len() >= 8 {
                self.deref_taken.remove(0);
            }
            let taken = self.derefs.remove(i);
            self.deref_taken.push(taken);
        }
        let Some(&(_, at, holder, unknown)) = self.deref_taken.iter().find(|d| d.0 == key) else {
            return Ok(via);
        };
        via.at = Some(at);
        let Some(d) = within(ctx, at) else {
            return Ok(via);
        };
        via.span = Some((d, d.saturating_add(size)));
        // (A pointer the source formed from another by taking the address of a member,
        // `r = &q->b`: the bytes from `q` on.)
        let from = (self.forward.iter().rev())
            .find(|f| f.1 == at)
            .and_then(|f| Some((f.0, ctx.tm.const_diff(at, f.0).filter(|&k| k < 1 << 31)? as u32)));
        let (start, n) = match from {
            Some((q, k)) => (q, k.saturating_add(d).saturating_add(size)),
            None if matches!(p.ty(p.unqual(deref.ty)), Type::Record(_) | Type::Array(..)) => {
                (at, d.saturating_add(size))
            }
            None => return Ok(via),
        };
        if unknown
            && !(self.unknown_derefs.iter()).any(|&(a, m, t, h)| a == start && m >= n && t == UCHAR && h == holder)
            && self.unknown_derefs.len() < 64
        {
            self.unknown_derefs.push((start, n, UCHAR, holder));
            for i in 0..self.named.len() {
                let (base, size, sealed, gty, g) = self.named[i];
                let sealed = sealed && !self.holds(holder, g);
                self.apart_from_named(ctx, (start, n, UCHAR), (base, size, gty), sealed)?;
            }
        }
        Ok(via)
    }

    /// The access being made dereferences the pointers collected while its lvalue was
    /// evaluated: none of them is null.
    fn deref_nonnull(&mut self, ctx: &mut Ctx) -> R<()> {
        while let Some(pv) = self.deref_roots.pop() {
            let zero = ctx.tm.konst(32, 0);
            let ok = ctx.tm.ne(pv, zero);
            ctx.assume(ok)?;
        }
        Ok(())
    }

    fn take_access_root(&mut self, addr: T) -> Option<T> {
        self.access_root.take().filter(|x| x.0 == addr).map(|x| x.1)
    }

    fn load(&mut self, ctx: &mut Ctx, addr: T, ty: TypeId, bounds: Bounds) -> R<T> {
        let size = self.prog().size_of(ty).unwrap_or(4);
        self.deref_nonnull(ctx)?;
        self.check_bounds(ctx, addr, size, bounds)?;
        self.dyn_bounds(ctx, addr, size)?;
        let root = self.take_access_root(addr);
        self.no_wrap(ctx, addr, size, root);
        self.same_object(ctx, addr, size, root)?;
        let noted = self.noted.take().filter(|x| x.addr == addr && x.size == size);
        self.whole_object_access(ctx, addr, size, (ty, noted.as_ref()), root)?;
        ctx.alias_split(&self.mem.world, addr, size as u8)?;
        self.note_load(ctx, addr, size as u8);
        let mut init = |ctx: &mut Ctx, a, s| self.env.initial(ctx, a, s, self.mem.epoch);
        let raw = ctx.try_mem_read(&self.mem, addr, size as u8, &mut init)?;
        let v = ctx.indet_read(raw);
        if self.prog().rust_non_null.contains_key(&ty) && self.rust_body() && ctx.region(addr).is_none() {
            let valid = ctx.tm.nonzero(v);
            ctx.assume(valid)?;
        }
        if crate::rust::nonzero::base(ty).is_some() && self.rust_body() && ctx.region(addr).is_none() {
            // Reads through Rust references must contain a valid word.
            // Option<NonZero> has a separate type with no such restriction.
            ctx.rust.nonzero_values = true;
            let valid = ctx.tm.nonzero(v);
            ctx.assume(valid)?;
        }
        if ty == RUST_CHAR && self.rust_body() {
            ctx.rust.char_values = true;
            let valid = crate::rust::character::valid(&mut ctx.tm, v);
            ctx.assume(valid)?;
        }
        // A Rust enum tag may only contain one of the discriminants
        // declared in the source, including for sparse representations.
        if let Some(tags) = self.prog().rust_enums.get(&ty) {
            ctx.rust.enum_values = true;
            let mut valid = ctx.tm.fals();
            for &tag in tags {
                let k = ctx.tm.konst(size as u8 * 8, tag);
                let is_tag = ctx.tm.eq(v, k);
                valid = ctx.tm.or(valid, is_tag);
            }
            ctx.assume(valid)?;
        }
        if self.prog().unqual(ty) == BOOL {
            let two = ctx.tm.konst(8, 2);
            let ok = ctx.tm.ult(v, two);
            ctx.assume(ok)?;
        }
        if self.prog().is_float(ty) {
            ctx.input_float(v)?;
        }
        Ok(v)
    }

    fn store(&mut self, ctx: &mut Ctx, addr: T, ty: TypeId, bounds: Bounds, v: T) -> R<()> {
        let size = self.prog().size_of(ty).unwrap_or(4);
        self.deref_nonnull(ctx)?;
        self.check_bounds(ctx, addr, size, bounds)?;
        self.dyn_bounds(ctx, addr, size)?;
        if self.not_const_object(ctx, addr, size) {
            return Err(Stop::Undefined);
        }
        let root = self.take_access_root(addr);
        self.no_wrap(ctx, addr, size, root);
        self.same_object(ctx, addr, size, root)?;
        let noted = self.noted.take().filter(|x| x.addr == addr && x.size == size);
        self.whole_object_access(ctx, addr, size, (ty, noted.as_ref()), root)?;
        let float = self.prog().is_float(ty);
        if self.finding > 0 && ctx.region(addr).is_none() {
            self.before.push((self.rw.len(), self.mem.clone()));
        }
        self.rw_store(addr, size);
        ctx.mem_write_typed(&mut self.mem, addr, size as u8, v, float);
        Ok(())
    }

    /// A full expression begins (a statement's, a condition, an initializer): what the
    /// expressions before it read and stored is sequenced before it, and of no concern to
    /// the orders left open in it.  (Of the outermost function only: a function followed
    /// runs inside a full expression of its caller.)
    fn full_expression(&mut self) {
        if self.frames.len() == 1 {
            self.rw.clear();
            self.rw_stores.clear();
            self.rw_early.clear();
        }
    }

    /// Whether the function being executed is one of a C source.  The orders of evaluation
    /// that the executor tries are C's, and so is what it assumes of two side effects that
    /// C does not sequence (`unsequenced`, `effects_apart`).  Rust evaluates in one order,
    /// which its front end builds the expressions of a Rust function for (`rust::order`):
    /// the usual order of every point here.  Nothing is turned round there (`order_point`)
    /// and nothing is assumed of two of its stores.
    fn c_orders(&self) -> bool {
        !(self.frames.last()).is_some_and(|f| self.prog().rust.contains_key(&f.func))
    }

    /// `Ctx::order_point` for the function being executed.  A Rust function has no such
    /// point: its two parts are evaluated in the usual order whatever order the run is made
    /// in (one in which a C function of the same program is turned round), no path turns
    /// them round, and `note_parts` notes nothing of them.  A binary that evaluates them
    /// the other way round is then a difference, as Rust has it.
    fn order_point(&self, ctx: &mut Ctx, kind: u8, site: usize) -> (bool, usize) {
        if self.c_orders() {
            ctx.order_point(kind, site)
        } else {
            (false, NO_ORDER_POINT)
        }
    }

    /// The source stores `size` bytes at `addr` through an lvalue (see `rw`).
    fn rw_store(&mut self, addr: T, size: u32) {
        self.rw_stores.push(self.rw.len());
        self.rw.push((addr, size, true));
    }

    /// An access of `size` bytes at `addr`, where `addr` was computed from the pointer `root`
    /// by pointer arithmetic that moved it a known number of bytes (`p[k]`, `*(p + k)`,
    /// `p->m`, `p[k].m[j]`, `((char *)p + k)`): the bytes from `root` to the end of the
    /// access lie in one object, and that object is a declared object the path names or
    /// shares no byte with it.
    ///
    /// C11 6.5.6p8: "If both the pointer operand and the result point to elements of the
    /// same array object, or one past the last element of the array object, the evaluation
    /// shall not produce an overflow; otherwise, the behavior is undefined", and the result
    /// one past the end "shall not be used as the operand of a unary * operator that is
    /// evaluated".  A subscript is that addition (6.5.2.1p2), and a member of `*p` is at its
    /// offset from `p` in the object `p` points to (6.5.2.3p4, 6.7.2.1p15).  So every pointer
    /// on the way from `root` to `addr` points into the object the access is made in, or one
    /// past its end; an object is a contiguous sequence of bytes (6.2.6.1p2) that does not
    /// wrap around the end of the address space (`no_wrap`), so with the access above `root`
    /// the bytes `root .. addr + size` are all its own, and with the access below it (`root`
    /// may then be the address one past the end) the bytes `addr .. root` are, with those of
    /// the access.  An object the program defines is part of no other object, and two such
    /// objects share no byte (6.2.4p1-2: each has its own storage for its lifetime): the
    /// bytes are all inside it or none of them is (`inside_or_apart`).  That is assumed as a
    /// condition for the source's defined behaviour: it restricts the executions compared,
    /// never what the binary must do in one.
    ///
    /// GCC and clang rely on it at every level, with `-fno-strict-aliasing` too (this is no
    /// rule about types): after `a = t[116]; g.msg = x;` both take `t[116]` to be `a` still
    /// where `g` is a structure of 12 bytes, since `t` would have to point 460 bytes before
    /// `g` for `t[116]` to be `g.msg` (#279).  Nothing is said of where `root` points (a
    /// pointer read from memory, or made from an integer, may point anywhere, into the
    /// object named too: `t[1]` may be `g.msg`), nor of a step that is not a constant, nor
    /// of an object whose extent the source does not say (`extent_known`).
    fn same_object(&mut self, ctx: &mut Ctx, addr: T, size: u32, root: Option<T>) -> R<()> {
        let Some(r) = root else { return Ok(()) };
        if size == 0 || self.rust_body() || ctx.region(addr).is_some() || ctx.region(r).is_some() {
            return Ok(());
        }
        let Some(d) = ctx.tm.const_diff(addr, r).map(|d| d as u32 as i32 as i64) else {
            return Ok(());
        };
        let (start, n) = match d {
            // (The access itself: `unknown_derefs` has it.)
            0 => return Ok(()),
            1.. => (r, d as u64 + size as u64),
            _ => (addr, d.unsigned_abs().max(size as u64)),
        };
        let Some(n) = u32::try_from(n).ok().filter(|&n| n < 1 << 31) else {
            return Ok(());
        };
        // (Bytes from the same start that are known already say this too.)
        if self.spans.iter().any(|&(a, m)| a == start && m >= n) {
            return Ok(());
        }
        match self.spans.iter().position(|x| x.0 == start) {
            Some(i) => self.spans[i].1 = n,
            None if self.spans.len() < MAX_SPANS => self.spans.push((start, n)),
            None => return Ok(()),
        }
        for i in 0..self.named.len() {
            let (base, whole, _, _, g) = self.named[i];
            if self.extent_known(g) {
                inside_or_apart(ctx, start, n, base, whole, false, None)?;
            }
        }
        Ok(())
    }

    /// How many bytes the global `g` holds, where the source says: the size of its type,
    /// but for a type that ends in an array of no stated length (`open_ended`).  An object
    /// of such a type is as long as the initializer of its definition makes it (GCC lets
    /// the initializer of a static object give a flexible array member its elements; the
    /// object is then longer than its type, and those elements are inside it), and nothing
    /// is known of one the source only declares, or defines without an initializer.
    fn global_extent(&self, g: u32) -> Option<u32> {
        let p = self.prog();
        let gl = &p.globals[g as usize];
        let size = p.size_of(gl.ty)?;
        if !open_ended(p, gl.ty, 0) {
            return Some(size);
        }
        let init = gl.init.as_ref().filter(|_| gl.defined)?;
        Some(size.max(u32::try_from(init.bytes.len()).ok()?))
    }

    /// Is the global `g` an object all of whose bytes the source says, and that is part of
    /// no other object?  One the program defines (a declaration alone may be of a symbol of
    /// the linker script, which marks a place and is no object of that size, or of an object
    /// of a unit that is not given), that is another name of nothing and that nothing else
    /// names (`stands_alone`: no `alias`, `section` or asm label, which put objects side by
    /// side to be walked as one), that the link may not replace (a weak definition gives way
    /// to another, of which the source says nothing), that the compiler did not break up,
    /// and whose type does not end in an array of no stated length, which an initializer or
    /// the storage behind it extends (`open_ended`).  Not one defined `const` either: nothing
    /// is stored in one (`not_const_object`), and an implementation may let constants share
    /// their storage (GCC's `-fmerge-all-constants`).
    fn extent_known(&self, g: u32) -> bool {
        let p = self.prog();
        let gl = &p.globals[g as usize];
        let Some(size) = p.size_of(gl.ty) else { return false };
        gl.defined
            && !gl.is_const
            && self.stands_alone(g)
            && !p.may_be_weak(&gl.name)
            && !self.env.split.contains_key(&g)
            && !open_ended(p, gl.ty, 0)
            && gl.init.as_ref().is_none_or(|i| i.bytes.len() as u64 <= size as u64)
    }

    /// An access of `size` bytes at `addr` through a pointer of unknown target, computed from
    /// `root` by pointer arithmetic if that is known: the object it is in neither wraps
    /// around the end of the address space nor ends with its last byte, as a condition for
    /// defined behaviour.  A pointer one past the end of an object is valid and compares
    /// greater than a pointer to any of its elements (C11 6.5.6p8, 6.5.8p5), so the object
    /// ends below the last address; and pointer arithmetic stays within the object (C11
    /// 6.5.6p8), so the bytes from `root` to the end of the access are all in it.  (Without
    /// these, a counterexample put a structure at 0xfffffe80 that a member at offset 0x500
    /// of it found at 0x380, and gave `memset` a byte at 0xffffffff to fill, which code that
    /// compares the pointer with the end of the block rightly does not.)
    fn no_wrap(&mut self, ctx: &mut Ctx, addr: T, size: u32, root: Option<T>) {
        if size == 0 || ctx.region(addr).is_some() || ctx.tm.as_const(addr).is_some() {
            return;
        }
        let top = 0xffff_ffffu64;
        let push = |ctx: &mut Ctx, ok: T| {
            if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                ctx.ub.push(ok);
            }
        };
        let diff = root
            .filter(|&r| ctx.region(r).is_none())
            .and_then(|r| Some((r, ctx.tm.const_diff(addr, r)? as u32 as i32 as i64)));
        match diff {
            // [root, addr + size) is in the object.
            Some((r, d)) if d >= 0 && d + (size as i64) <= top as i64 => {
                let lim = ctx.tm.konst(32, top - d as u64 - size as u64);
                let ok = ctx.tm.ule(r, lim);
                push(ctx, ok);
            }
            // [addr, root] is: `root` does not pass address zero going back to `addr`.
            Some((r, d)) if d < 0 => {
                let back = ctx.tm.konst(32, d.unsigned_abs());
                let ok = ctx.tm.ule(back, r);
                push(ctx, ok);
                let lim = ctx.tm.konst(32, top - size as u64);
                let ok = ctx.tm.ule(addr, lim);
                push(ctx, ok);
            }
            _ => {
                let lim = ctx.tm.konst(32, top.saturating_sub(size as u64));
                let ok = ctx.tm.ule(addr, lim);
                push(ctx, ok);
            }
        }
    }

    /// Modifying an object defined `const`, or a string literal, is undefined (C11 6.7.3p6,
    /// 6.4.5p7): record that a store through a pointer does not land in one.  Compilers rely
    /// on it when they keep or reorder loads from constant tables across stores.
    ///
    /// True when the store certainly lands in one: a constant address in the bytes of a string
    /// literal or of an object the source defines `const` (`CEnv::rom`), as the binding placed
    /// them.  The path is then undefined, and the caller drops it.  (Without this a call made
    /// through a pointer, resolved to a function that writes through its argument, wrote into
    /// the literal the source passed, at the copy of an equal literal the source's binding
    /// chose, where the binary wrote into its own copy: #83.)
    fn not_const_object(&mut self, ctx: &mut Ctx, addr: T, size: u32) -> bool {
        if ctx.region(addr).is_some() || size == 0 {
            return false;
        }
        let env = self.env;
        if let Some(a) = ctx.tm.as_const(addr) {
            // A constant address is either fine or wrong on every path; nothing to assume.
            return env.in_rom(a as u32, size);
        }
        exclude_read_only(ctx, addr, size, &env.no_store);
        false
    }

    /// Read memory as the C program sees it at this point.
    pub fn read_bytes(&mut self, ctx: &mut Ctx, addr: T, size: u8) -> T {
        self.read(ctx, addr, size)
    }

    /// A new object of `n` bytes with automatic storage (`alloca`, a variable-length array).
    ///
    /// Its contents are indeterminate and it is private until its address is handed out, like
    /// any other local.  With a size the path pins to one value it *is* like any other local.
    /// Otherwise the size stays a term; the program is only defined if the block fits the
    /// stack, which is taken to mean at most [`MAX_DYN`] bytes.
    fn alloca(&mut self, ctx: &mut Ctx, n: T) -> R<T> {
        let n = ctx.tm.resize(n, 32, false);
        self.temps += 1;
        let fname = &self.prog().funcs[self.frames.last().unwrap().func as usize].name;
        let name = format!("&{fname}.<alloca>#{}@{}~{}", self.temps, self.activations, ctx.seg);
        let base = ctx.private_base(&name);
        match ctx.unique_value(n) {
            Some(c) if c <= MAX_DYN as u64 => {
                self.objs.insert(base, (c as u32, name));
            }
            Some(_) => return Err(Stop::Undefined),
            None => {
                self.dyn_count += 1;
                if self.dyn_count > MAX_DYN_OBJECTS {
                    return Err(Stop::Truncated("limit on dynamic stack allocations per path".into()));
                }
                let max = ctx.tm.konst(32, MAX_DYN as u64);
                let fits = ctx.tm.ule(n, max);
                ctx.assume(fits)?;
                self.objs.insert(base, (0, name));
                self.dyn_objs.insert(base, n);
            }
        }
        self.frames.last_mut().unwrap().allocas.push(base);
        Ok(base)
    }

    /// End the life of the variable-length arrays of the current activation whose declaration
    /// satisfies `dead`.
    fn kill_vlas(&mut self, dead: impl Fn(u32) -> bool) {
        let frame = self.frames.last_mut().unwrap();
        let mut gone = Vec::new();
        frame.vlas.retain(|&(d, base)| {
            if dead(d) {
                gone.push(base);
            }
            !dead(d)
        });
        frame.allocas.retain(|b| !gone.contains(b));
        for l in gone {
            self.dyn_objs.remove(&l);
            self.mem.private.remove(&l);
            self.objs.remove(&l);
            self.escaped.retain(|&e| e != l);
            self.mem.exposed.retain(|e| e.base != l);
        }
    }

    /// An access to an object of dynamic size lies inside it.
    fn dyn_bounds(&mut self, ctx: &mut Ctx, addr: T, size: u32) -> R<()> {
        if self.dyn_objs.is_empty() {
            return Ok(());
        }
        let Some((base, off)) = ctx.private_split(addr) else {
            return Ok(());
        };
        let Some(&total) = self.dyn_objs.get(&base) else {
            return Ok(());
        };
        let n = ctx.tm.konst(32, size as u64);
        let fits = ctx.tm.ule(n, total);
        let room = ctx.tm.sub(total, n);
        let low = ctx.tm.ule(off, room);
        let ok = ctx.tm.and(fits, low);
        ctx.assume(ok)
    }

    /// A fresh private object for a temporary (structure results, compound literals).
    fn temp(&mut self, ctx: &mut Ctx, what: &str) -> T {
        self.temps += 1;
        ctx.private_base(&format!("&tmp.{what}#{}~{}", self.temps, ctx.seg))
    }

    /// Is an access through `lv` at `addr` an access to a volatile object that the outside
    /// world can observe?  (A volatile local is ordinary private memory.)
    fn observable(&self, ctx: &Ctx, lv: &Expr, addr: T) -> bool {
        self.prog().is_volatile(lv.ty) && ctx.region(addr).is_none()
    }

    /// Note an access to a volatile local made after a call that may return twice.
    fn note_rt_volatile(&mut self, lv: &Expr, write: bool) {
        if (!self.rt_open.is_empty() || !self.rt_ended.is_empty() || self.rt_watch_all)
            && self.prog().is_volatile(lv.ty)
        {
            // (Modelled only where every such call on the path was made by the function
            // under verification, whose locals the model covers.)
            let own = self.frames.len() == 1 && self.rt_ended.is_empty() && self.rt_open.iter().all(|o| o.1 == 1);
            let local = self
                .rt_members
                .slot(self.prog(), lv)
                .filter(|&i| own && self.rt_model.iter().any(|m| m.0 == i));
            if !self.rt_volatile.contains(&(local, write)) {
                self.rt_volatile.push((local, write));
            }
        }
    }

    /// Note an assignment to a local of the function under verification (see `rt_dirty`).
    fn note_rt_write(&mut self, lv: &Expr) {
        if let EK::Local(i) = lv.kind
            && self.frames.len() == 1
            && !self.rt_dirty.contains(&i)
        {
            self.rt_dirty.push(i);
        }
    }

    /// The values of the given locals of the function under verification (those whose
    /// address no callee has seen).
    fn rt_values(&mut self, ctx: &mut Ctx, which: &[(u32, u8)]) -> Vec<(u32, u8, T)> {
        let Some(frame) = self.frames.first() else {
            return Vec::new();
        };
        let env = self.env;
        let epoch = self.mem.epoch;
        let mut init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, epoch);
        which
            .iter()
            .filter_map(|&(i, size)| {
                let (local, off) = self.rt_members.place(i);
                let &base = frame.locals.get(local as usize)?;
                if self.escaped.contains(&base) || self.mem.exposed.iter().any(|e| e.base == base) {
                    return None;
                }
                let a = ctx.tm.add_const(base, u64::from(off));
                let v = ctx.mem_read(&self.mem, a, size, &mut init);
                Some((i, size, ctx.indet_read(v)))
            })
            .collect()
    }

    /// The size in bytes of a volatile access through `lv`: 1, 2 or 4, or 8 for a 64-bit
    /// integer, which `push_volatile` makes as two word accesses.
    ///
    /// What constitutes an access to an object of volatile-qualified type is
    /// implementation-defined (C11 6.7.3p7).  On a 32-bit ARM core GCC and clang access a
    /// volatile 64-bit integer as two words: one `ldrd` / `strd` (ARMv7-M, ARMv8-M Mainline),
    /// which the architecture makes as two single-copy-atomic word accesses (ARMv7-M and
    /// ARMv8-M architecture manuals, "single-copy atomicity"), or two `ldr` / `str` (ARMv6-M, ARMv8-M Baseline, and clang often elsewhere).
    /// Clang makes the two words in either order (high then low for a read and for a plain
    /// store, low then high for the store of `x += y`), GCC low then high.  So an access to
    /// one is modelled as what both compilers make: two word events, at the object's address
    /// and four bytes above it, carrying the low and the high half of the value (little
    /// endian), made one right after the other (no other volatile access and no call between
    /// them) in either order (`thumb::exec::Machine::volatile_access`).  Each half read is a
    /// value of its own, as the hardware gives it (an interrupt may come between the words),
    /// so nothing is proved of a binary that the two separate reads would not show.  An access
    /// to the object as a whole that is not two such words (a missing, extra or narrower
    /// access, another volatile access between the halves, a value written that is not the
    /// source's) is a difference, as for any other volatile access.
    ///
    /// A floating-point `double` is not split (its value written is compared modulo NaN,
    /// which is a property of the whole), nor is an atomic object (`c::parse::atomic_text`
    /// accesses it through a volatile lvalue): a 64-bit atomic access must be one indivisible
    /// access, which two word events would not show, and the cores in question make it by a
    /// call to the library (`__atomic_load_8`), never by word accesses.
    fn volatile_size(&self, lv: &Expr) -> R<u8> {
        let p = self.prog();
        match p.size_of(lv.ty) {
            Some(n @ (1 | 2 | 4)) if p.is_scalar(lv.ty) && !matches!(lv.kind, EK::BitField(..)) => Ok(n as u8),
            Some(8) if p.is_scalar(lv.ty) && !p.is_float(lv.ty) && !self.atomic_object(lv) => Ok(8),
            Some(8) if p.is_scalar(lv.ty) && !p.is_float(lv.ty) => self.unsupported(
                "atomic access to a 64-bit object (not made as one indivisible access)",
                lv,
            ),
            _ => self.unsupported("volatile access that is not a single 1, 2, 4 or 8-byte integer", lv),
        }
    }

    /// Refuse an access through `lv` to an `_Atomic` object (other than by an atomic
    /// built-in, which reaches it through the unqualified type).  Such an access is atomic
    /// and sequentially consistent (C11 5.1.2.4, 6.2.6.1p9): the compilers make it with
    /// barriers, an exclusive-access loop or a call of the atomic library, and a compound
    /// assignment is one atomic read-modify-write (6.5.16.2p3).  Read as a plain access, a
    /// binary without the barriers or with a torn read-modify-write would be proved.
    fn not_atomic(&self, lv: &Expr) -> R<()> {
        if self.prog().is_atomic(lv.ty) {
            return self.unsupported(
                "access to an _Atomic object other than by an atomic built-in (an atomic access is not modelled)",
                lv,
            );
        }
        Ok(())
    }

    /// Is `lv` the object of an atomic built-in (`*__cv_p` of `c::parse::atomic_text`)?
    fn atomic_object(&self, lv: &Expr) -> bool {
        let EK::Deref(ptr) = &lv.kind else {
            return false;
        };
        let Some(i) = root_local(ptr) else {
            return false;
        };
        let Some(f) = self.frames.last() else {
            return false;
        };
        (self.prog().funcs.get(f.func as usize))
            .and_then(|f| f.locals.get(i as usize))
            .is_some_and(|l| &*l.name == "__cv_p")
    }

    /// Record the source's access of `size` bytes at `addr` (see `volatile_size`): one event,
    /// or for 8 bytes two word events, the low word first, each with its half of `val`.
    fn push_volatile(&mut self, ctx: &mut Ctx, write: bool, addr: T, size: u8, val: T, float: bool) {
        let event = self.events.len();
        let ub_len = ctx.ub.len();
        let push = |s: &mut Self, addr: T, size: u8, val: T, half: u8| {
            s.volatile.push(VolAccess {
                write,
                addr,
                size,
                val,
                event,
                float,
                field: None,
                narrow: None,
                half,
                ordinary: false,
                ub_len,
            })
        };
        if size == 8 {
            let (lo, hi) = (ctx.tm.extract(val, 0, 32), ctx.tm.extract(val, 32, 32));
            let a4 = ctx.tm.add_const(addr, 4);
            push(self, addr, 4, lo, 1);
            push(self, a4, 4, hi, 2);
        } else {
            push(self, addr, size, val, 0);
        }
    }

    /// Globals named in the active source functions.
    fn named_globals(&self) -> Vec<u32> {
        let p = self.prog();
        let mut named: Vec<u32> = Vec::new();
        fn walk(e: &Expr, out: &mut Vec<u32>) {
            if let EK::Global(g) = e.kind
                && !out.contains(&g)
            {
                out.push(g);
            }
            e.children().into_iter().for_each(|c| walk(c, out));
        }
        for f in &self.frames {
            if let Some(b) = &p.funcs[f.func as usize].body {
                b.exprs().for_each(|e| walk(e, &mut named));
            }
        }
        named.sort_unstable();
        named
    }

    /// A register address read from a handle before a volatile access
    /// already came from outside every sealed static (#230). Establish
    /// this at the read, even if the first use of the static comes later.
    /// The later access's own conditions (notably array bounds) must
    /// stay behind the volatile event, as required by `Ctx::ub_held`.
    fn volatile_pointer_source(&self, ctx: &mut Ctx, addr: T) -> R<()> {
        if self.env.sealed.is_empty() || self.rust_body() || self.volatile.last().is_some_and(|v| v.addr == addr) {
            return Ok(());
        }
        let (terms, _) = ctx.tm.linear(addr);
        let [(pointer, 1)] = terms[..] else { return Ok(()) };
        let crate::term::Node::Load(_, src) = *ctx.tm.node(pointer) else {
            return Ok(());
        };
        if ctx.tm.width(pointer) != 32 || !self.unknown_derefs.iter().any(|&(a, n, _, _)| a == src && n >= 4) {
            return Ok(());
        }
        for g in self.named_globals() {
            let Some(&(at, size)) = self.env.sealed.get(&g) else {
                continue;
            };
            if NO_BINARY_ADDRESS.contains(&at)
                || self.env.split.contains_key(&g)
                || self.env.holders.values().any(|gs| gs.contains(&g))
            {
                continue;
            }
            let base = ctx.tm.konst(32, u64::from(at));
            inside_or_apart(ctx, src, 4, base, size, true, None)?;
        }
        Ok(())
    }

    fn volatile_read(&mut self, ctx: &mut Ctx, lv: &Expr, addr: T) -> R<T> {
        let size = self.volatile_size(lv)?;
        let val = if size == 8 {
            // (A value of its own for each word.)
            let n = self.volatile.len();
            let lo = ctx.event_sym(&format!("vol{n}.4"), 32);
            let hi = ctx.event_sym(&format!("vol{}.4", n + 1), 32);
            ctx.tm.concat(hi, lo)
        } else {
            ctx.event_sym(&format!("vol{}.{size}", self.volatile.len()), size * 8)
        };
        self.volatile_pointer_source(ctx, addr)?;
        self.push_volatile(ctx, false, addr, size, val, false);
        if self.prog().unqual(lv.ty) == BOOL {
            let two = ctx.tm.konst(8, 2);
            let ok = ctx.tm.ult(val, two);
            ctx.assume(ok)?;
        }
        if self.prog().is_float(lv.ty) {
            ctx.input_float(val)?;
        }
        Ok(val)
    }

    fn volatile_write(&mut self, ctx: &mut Ctx, lv: &Expr, addr: T, val: T) -> R<()> {
        let size = self.volatile_size(lv)?;
        let float = self.prog().is_float(lv.ty);
        let first = self.volatile.len();
        self.volatile_pointer_source(ctx, addr)?;
        self.push_volatile(ctx, true, addr, size, val, float);
        // A store to an object this path has accessed through an ordinary lvalue: the object
        // is not defined volatile (an ordinary access to one that is is undefined, C11
        // 6.7.3p6), so it is ordinary memory, and the store gives it its value (6.5.16p3) as
        // any store does: ordinary reads that follow, the source's and the binary's (see
        // `Machine::volatile_access`), get it.  The binary's matching store writes it too
        // (`VolAccess::ordinary`).  Elsewhere the store stays out of memory, as an access
        // to a device register that ordinary memory does not see; an ordinary access to the
        // object later on catches it up (`catch_up_volatile`).
        if covers(ctx, &self.plain_terms, addr, size as u32) {
            self.volatile_ordinary(ctx, first);
        } else {
            self.mem.stores += 1;
            self.vol_pending = Some((first, self.world_mark()));
        }
        Ok(())
    }

    /// The container of a volatile bit-field `lv` of the structure at `base` (AAPCS,
    /// "Volatile bit-fields - preserving number and width of container accesses"): the
    /// naturally aligned unit of the field's declared type that holds it.  Returns its address,
    /// size in bytes and the position of the field in it, or `None` when the structure is a
    /// local object (ordinary memory, not observable).
    ///
    /// The ABI constrains the accesses only when the container overlaps no non-bit-field member
    /// and no zero-length bit-field; there (and for containers that are not naturally aligned:
    /// packed structures, fields straddling two units) it leaves the access widths to the
    /// compiler, which cannot be modelled: such an access is unsupported.
    ///
    /// Also the bytes of the container a store of GCC's may be confined to instead (see
    /// `thumb::exec::Machine::narrow_field_access`): where the container reaches past the
    /// field's bit region (`Record::bit_region`), the part of it inside the region.
    #[allow(clippy::type_complexity)]
    fn vbf_container(&self, ctx: &mut Ctx, lv: &Expr, rec: &Expr, base: T) -> R<Option<(T, u8, u8, Option<(u8, u8)>)>> {
        let p = self.prog();
        let EK::BitField(_, off, bit, w) = lv.kind else {
            unreachable!("vbf_container of a non-bit-field")
        };
        if ctx.region(base).is_some() {
            return Ok(None);
        }
        let size = match p.size_of(lv.ty) {
            Some(n @ (1 | 2 | 4)) => n,
            _ => return self.unsupported("volatile bit-field with a container wider than a word", lv),
        };
        let Type::Record(r) = *p.ty(p.unqual(rec.ty)) else {
            return self.unsupported("volatile bit-field outside a structure", lv);
        };
        let r = &p.records[r as usize];
        let unit = 8 * size as u64;
        let pos = off as u64 * 8 + bit as u64;
        let cbit = pos - pos % unit;
        let cstart = (cbit / 8) as u32;
        if pos % unit + w as u64 > unit {
            return self.unsupported("volatile bit-field straddling two containers of its type", lv);
        }
        if cstart + size > r.size {
            return self.unsupported("volatile bit-field whose container extends past its structure", lv);
        }
        let overlaps =
            r.fields.iter().any(|f| {
                f.bits.is_none() && f.offset < cstart + size && cstart < f.offset + p.size_of(f.ty).unwrap_or(0)
            }) || r.zero_width.iter().any(|&z| z > cbit && z < cbit + unit);
        if overlaps {
            return self.unsupported(
                "volatile bit-field whose container overlaps a non-bit-field member or a zero-length bit-field (the ABI leaves the access width open)",
                lv,
            );
        }
        let addr = ctx.tm.add_const(base, cstart as u64);
        if r.align < size && ctx.tm.as_const(addr).is_none_or(|a| !a.is_multiple_of(size as u64)) {
            return self.unsupported("volatile bit-field in a packed structure: container not aligned", lv);
        }
        let cend = cbit + unit;
        let narrow = (r.bit_region(pos))
            .filter(|&(lo, hi)| lo > cbit || hi < cend)
            .map(|(lo, hi)| (((lo.max(cbit) - cbit) / 8) as u8, ((hi.min(cend) - cbit) / 8) as u8));
        Ok(Some((addr, size as u8, (pos - cbit) as u8, narrow)))
    }

    /// One access to the container of a volatile bit-field, whose field is `field` (first bit,
    /// width); returns the value read or written.
    fn vbf_access(
        &mut self,
        ctx: &mut Ctx,
        addr: T,
        size: u8,
        write: Option<T>,
        field: (u8, u8, Option<(u8, u8)>),
    ) -> T {
        let val = match write {
            Some(v) => v,
            None => ctx.event_sym(&format!("vol{}.{size}", self.volatile.len()), size * 8),
        };
        self.volatile.push(VolAccess {
            write: write.is_some(),
            addr,
            size,
            val,
            event: self.events.len(),
            float: false,
            field: Some((field.0, field.1)),
            narrow: field.2,
            half: 0,
            ordinary: false,
            ub_len: ctx.ub.len(),
        });
        val
    }

    /// Read a volatile bit-field: one read of its container.
    fn vbf_read(&mut self, ctx: &mut Ctx, c: (T, u8, u8, Option<(u8, u8)>), w: u8, ty: TypeId) -> T {
        let p = self.prog();
        let (addr, size, shift, narrow) = c;
        let unit = self.vbf_access(ctx, addr, size, None, (shift, w, narrow));
        let f = ctx.tm.extract(unit, shift, w);
        ctx.tm.resize(f, p.bits(ty), p.is_signed(ty))
    }

    /// Write a volatile bit-field: one read of its container, then one write of the whole
    /// container, even when the field fills it.  Returns the value the field then holds.
    fn vbf_write(&mut self, ctx: &mut Ctx, c: (T, u8, u8, Option<(u8, u8)>), w: u8, ty: TypeId, v: T) -> T {
        let p = self.prog();
        let (addr, size, shift, narrow) = c;
        let unit = self.vbf_access(ctx, addr, size, None, (shift, w, narrow));
        let f = ctx.tm.resize(v, w, false);
        let mut acc = f;
        if shift > 0 {
            let lo = ctx.tm.extract(unit, 0, shift);
            acc = ctx.tm.concat(acc, lo);
        }
        let top = shift + w;
        if top < size * 8 {
            let hi = ctx.tm.extract(unit, top, size * 8 - top);
            acc = ctx.tm.concat(hi, acc);
        }
        self.vbf_access(ctx, addr, size, Some(acc), (shift, w, narrow));
        ctx.tm.resize(f, p.bits(ty), p.is_signed(ty))
    }

    /// Read a bit-field: `w` bits starting at bit `bit` of the byte at `addr`, converted to type `ty`.
    fn bf_read(&mut self, ctx: &mut Ctx, addr: T, bounds: Bounds, bit: u8, w: u8, ty: TypeId) -> R<T> {
        let p = self.prog();
        let n = (bit as u32 + w as u32).div_ceil(8);
        if n > 8 || w == 0 {
            return Err(Stop::Unsupported("bit-field wider than 57 bits".into()));
        }
        self.check_bounds(ctx, addr, n, bounds)?;
        let unit = self.read(ctx, addr, n as u8);
        let f = ctx.tm.extract(unit, bit, w);
        Ok(ctx.tm.resize(f, p.bits(ty), p.is_signed(ty)))
    }

    /// Store `v` into a bit-field, leaving the other bits of the bytes it shares untouched.
    /// Returns the value the field then holds, converted to type `ty`.
    #[allow(clippy::too_many_arguments)]
    fn bf_write(&mut self, ctx: &mut Ctx, addr: T, bounds: Bounds, bit: u8, w: u8, ty: TypeId, v: T) -> R<T> {
        let p = self.prog();
        let n = (bit as u32 + w as u32).div_ceil(8);
        if n > 8 || w == 0 {
            return Err(Stop::Unsupported("bit-field wider than 57 bits".into()));
        }
        self.check_bounds(ctx, addr, n, bounds)?;
        let unit = self.read(ctx, addr, n as u8);
        let f = ctx.tm.resize(v, w, false);
        let mut acc = f;
        if bit > 0 {
            let lo = ctx.tm.extract(unit, 0, bit);
            acc = ctx.tm.concat(acc, lo);
        }
        let top = bit + w;
        if (top as u32) < n * 8 {
            let hi = ctx.tm.extract(unit, top, (n * 8) as u8 - top);
            acc = ctx.tm.concat(hi, acc);
        }
        self.rw_store(addr, n);
        ctx.mem_write(&mut self.mem, addr, n as u8, acc);
        Ok(ctx.tm.resize(f, p.bits(ty), p.is_signed(ty)))
    }

    /// Initialise the object at `base`: optionally zero it, then store each item.
    fn init_object(&mut self, ctx: &mut Ctx, base: T, ty: TypeId, zero: bool, items: &[(u32, Expr)]) -> R<()> {
        let p = self.prog();
        // Evaluate first: an initialiser may read the object it replaces (a compound literal in a loop).
        let mut vals = Vec::with_capacity(items.len());
        for (_, e) in items {
            vals.push(match &e.kind {
                EK::Bits(x, ..) => self.eval(ctx, x)?,
                _ => self.eval(ctx, e)?,
            });
        }
        // Structure values are designated by address: copy them out before the object is overwritten.
        let mut copies = Vec::new();
        for ((_, e), v) in items.iter().zip(&mut vals) {
            if let Type::Record(_) = p.ty(e.ty) {
                let size = p.size_of(e.ty).unwrap_or(0);
                let t = self.temp(ctx, "init");
                self.copy(ctx, t, *v, size);
                copies.push(t);
                *v = t;
            }
        }
        let size = p.size_of(ty).unwrap_or(0);
        // The compiler may clear the whole object with a call of `memset` (GCC for
        // `uint32_t x[8] = {0}`), or fill it with one where every item is a constant (clang
        // for the fill of `-ftrivial-auto-var-init=pattern`, see `Parser::auto_init`): a
        // call the binary makes before the source's next event that is itself a `memset`
        // (one the source makes of a variable-length array, #87, #91) may be this one
        // (`verify::run_seg`).  Which call it is taken for decides only which comparison is
        // made: the routine's effect is applied to the binary either way, and the object's
        // contents are compared as the source gives them.
        let constant = !items.is_empty() && items.iter().all(|(_, e)| matches!(e.kind, EK::Const(_)));
        if (zero || constant) && size > 0 {
            self.inline_mem.push((self.events.len(), ZERO_INIT, size as u64));
        }
        if zero {
            // The members an initialiser list does not name are zero; the padding between
            // members is not given a value by it (C11 6.7.9p10 speaks of static objects only,
            // and compilers leave the padding of an automatic object as it was).
            let mut at = 0;
            for (off, len) in p.padding(ty).into_iter().chain([(size, 0)]) {
                if off > at {
                    let a = ctx.tm.add_const(base, at as u64);
                    self.zero(ctx, a, off - at);
                }
                at = off + len;
            }
        }
        for ((off, e), v) in items.iter().zip(vals) {
            let a = ctx.tm.add_const(base, *off as u64);
            match (&e.kind, p.ty(e.ty)) {
                (EK::Bits(_, bit, w), _) => {
                    self.bf_write(ctx, a, None, *bit, *w, e.ty, v)?;
                }
                (_, Type::Record(_)) => self.copy(ctx, a, v, p.size_of(e.ty).unwrap_or(0)),
                _ => ctx.mem_write(&mut self.mem, a, p.size_of(e.ty).unwrap_or(4) as u8, v),
            }
        }
        for t in copies {
            self.mem.private.remove(&t);
        }
        Ok(())
    }

    fn copy(&mut self, ctx: &mut Ctx, dst: T, src: T, size: u32) {
        // An untyped copy gives the destination a new effective type: remember it as a
        // character-typed store, which is compatible with every later load.
        let _ = self.note_access(ctx, (dst, size), (UCHAR, None, None), UCHAR, true);
        self.copy_bytes(ctx, dst, src, size);
    }

    fn copy_bytes(&mut self, ctx: &mut Ctx, dst: T, src: T, size: u32) {
        // The whole value must fit at each address. A record load yields
        // an address and the chunks below bypass scalar load and store.
        // Check only actual copies, never the formation of a raw pointer.
        for addr in [src, dst] {
            if ctx.tm.width(addr) == 32 {
                self.no_wrap(ctx, addr, size, None);
            }
        }
        let mut off = 0;
        let mut chunks = Vec::new();
        // (From a fixed address to one: in words of eight bytes, see `mem_fill`.)
        let fixed = ctx.tm.as_const(dst).is_some() && ctx.tm.as_const(src).is_some();
        while off < size {
            let n = if fixed && size - off >= 8 {
                8
            } else if size - off >= 4 {
                4
            } else if size - off >= 2 {
                2
            } else {
                1
            };
            let a = if fixed {
                const_at(ctx, src, off)
            } else {
                ctx.tm.add_const(src, off as u64)
            };
            chunks.push((off, n, self.read(ctx, a, n as u8)));
            off += n;
        }
        // (To a fixed address: the stores made at once, see `Ctx::mem_write_consts`.)
        if ctx.tm.as_const(dst).is_some() {
            let writes: Vec<(T, u8, T)> = (chunks.into_iter())
                .map(|(off, n, v)| (const_at(ctx, dst, off), n as u8, v))
                .collect();
            for w in &writes {
                self.rw_store(w.0, w.1 as u32);
            }
            ctx.mem_write_consts(&mut self.mem, &writes);
            return;
        }
        for (off, n, v) in chunks {
            let a = ctx.tm.add_const(dst, off as u64);
            self.rw_store(a, n);
            ctx.mem_write(&mut self.mem, a, n as u8, v);
        }
    }

    fn zero(&mut self, ctx: &mut Ctx, dst: T, size: u32) {
        let mut off = 0;
        while off < size {
            let n = if size - off >= 4 {
                4
            } else if size - off >= 2 {
                2
            } else {
                1
            };
            let a = ctx.tm.add_const(dst, off as u64);
            let z = ctx.tm.konst(n as u8 * 8, 0);
            ctx.mem_write(&mut self.mem, a, n as u8, z);
            off += n;
        }
    }

    // ----- addresses --------------------------------------------------------

    fn global_addr(&mut self, ctx: &mut Ctx, g: u32) -> T {
        // (An undefined weak symbol the link leaves undefined: `CEnv::null_funcs`.)
        if self.env.null_globals.contains(&g) {
            return ctx.tm.konst(32, 0);
        }
        let a = self.global_place(ctx, g);
        if self.env.global_addr[g as usize].is_none() {
            let gl = &self.prog().globals[g as usize];
            let size = self.prog().size_of(gl.ty);
            if self.note_placeless(ctx, a, &gl.name, size) && size.is_some_and(|n| n > 0) && self.stands_alone(g) {
                ctx.distinct.insert(a);
            }
        }
        a
    }

    /// Is global `g` an object of the C program that is no other object of it and shares
    /// its storage with none?  Two objects the program declares are two (C11 6.2.4p2: each
    /// has its own storage for its lifetime), with these exceptions: a compound literal of
    /// a const-qualified type, which need not be distinct from a string literal or from
    /// another such (6.5.2.5p7); an object declared with an attribute or an asm label that
    /// may make it another name of one (`alias`), or one such an attribute names; and what
    /// the Rust front end makes an object of, whose constants may be merged.
    fn stands_alone(&self, g: u32) -> bool {
        let p = self.prog();
        let gl = &p.globals[g as usize];
        !(gl.literal && gl.is_const)
            && !p.pinned.contains(&g)
            && !p.attr_names.contains(&gl.name)
            && p.rust_layouts.is_empty()
            && p.rust.is_empty()
    }

    fn global_place(&mut self, ctx: &mut Ctx, g: u32) -> T {
        match self.env.global_addr[g as usize] {
            Some(a) => ctx.tm.konst(32, a as u64),
            None => {
                let gl = &self.prog().globals[g as usize];
                // A constant the compiler folded into the code has no storage in the binary:
                // give the source its own copy with the contents the source defines.
                if gl.is_const
                    && gl.defined
                    && !gl.is_volatile
                    && let Some(bytes) = self.env.init_bytes(g)
                {
                    let base = ctx.private_base(&format!("&{}#g{g}", gl.name));
                    if self.consts_ready.insert(g) {
                        let mut off = 0usize;
                        while off < bytes.len() {
                            let n = (bytes.len() - off).min(4);
                            let v = bytes[off..off + n].iter().rev().fold(0u64, |v, &b| v << 8 | b as u64);
                            let a = ctx.tm.add_const(base, off as u64);
                            let v = ctx.tm.konst(n as u8 * 8, v);
                            ctx.mem_write(&mut self.mem, a, n as u8, v);
                            off += n;
                        }
                    }
                    return base;
                }
                if self.env.ghosts.contains(&g) {
                    // Initial contents: inputs of their own, named after the object so that a
                    // difference depending on them is recognised as such.
                    let tag = if self.env.unobservable.contains(&g) { 'u' } else { 'g' };
                    let base = ctx.private_base(&format!("&{}#{tag}{g}", gl.name));
                    if self.consts_ready.insert(g) {
                        let size = self.prog().size_of(gl.ty).unwrap_or(0);
                        let mut off = 0u32;
                        while off < size {
                            let n: u8 = match size - off {
                                4.. => 4,
                                2 | 3 => 2,
                                _ => 1,
                            };
                            let v = ctx.named_sym(&format!("&{}#{tag}{g}@{off}", gl.name), n * 8);
                            let a = ctx.tm.add_const(base, off as u64);
                            ctx.mem_write(&mut self.mem, a, n, v);
                            off += n as u32;
                        }
                    }
                    return base;
                }
                ctx.named_sym(&format!("&{}#g{g}", gl.name), 32)
            }
        }
    }

    fn func_addr(&mut self, ctx: &mut Ctx, f: u32) -> T {
        // (An undefined weak symbol the link leaves undefined: `CEnv::null_funcs`.)
        if self.env.null_funcs.contains(&f) {
            return ctx.tm.konst(32, 0);
        }
        match self.env.func_addr[f as usize].or_else(|| self.env.ghost_funcs.get(&f).copied()) {
            Some(a) => ctx.tm.konst(32, (a | 1) as u64),
            None => {
                let name = &self.prog().funcs[f as usize].name;
                let a = ctx.named_sym(&format!("&{name}#f{f}"), 32);
                let _ = self.note_placeless(ctx, a, name, None);
                a
            }
        }
    }

    /// The source formed the address `a` of an object (of `size` bytes, where that is known)
    /// or of a function, whose symbol is `sym` and which the image gives no address: `a` is
    /// a symbol of the source's own.  Remember what it stands for (`Ctx::placeless`): the
    /// address of an object or function is not a null pointer (see `not_null`).
    ///
    /// Not for a symbol that may be weak (`Program::may_be_weak`): one that the link leaves
    /// undefined has the address zero, and compilers keep the test of it.
    fn note_placeless(&self, ctx: &mut Ctx, a: T, sym: &str, size: Option<u32>) -> bool {
        let known = !self.prog().may_be_weak(sym);
        if known {
            ctx.placeless.entry(a).or_insert(Self::placeless_extent(size));
        }
        known
    }

    /// What `Ctx::placeless` keeps of an object of `size` bytes (None: a function, or an
    /// object whose size is not known): the bytes known to be its own, and whether they are
    /// all of an object, which then ends there.  (An object of no bytes, which GNU C has,
    /// counts as one of unknown size: its address is that of an object, and nothing is said
    /// of the address after it.)
    fn placeless_extent(size: Option<u32>) -> (u32, bool) {
        match size {
            Some(n) if n > 0 => (n, true),
            _ => (1, false),
        }
    }

    /// Is `v` the address of a byte of an object, or of a function, that the image gives no
    /// address (`Ctx::placeless`): the symbol that stands for it, plus a constant offset
    /// inside the object, or the offset of its end (the address one past it, see
    /// `not_null`)?
    fn in_placeless(&self, ctx: &Ctx, v: T) -> bool {
        if ctx.placeless.is_empty() {
            return false;
        }
        let (terms, off) = ctx.tm.linear(v);
        matches!(terms[..], [(base, 1)] if ctx.placeless.get(&base).is_some_and(|&(size, end)| off < size as u64 + end as u64))
    }

    /// `v` is tested for null or compared: of every object and function without an address
    /// in the image whose address it is computed from (`Ctx::placeless`), say that no byte
    /// of it is at address zero.
    ///
    /// In C the address of an object or function is never a null pointer: a null pointer
    /// compares unequal to a pointer to any object or function (C11 6.3.2.3p3), and `&x`,
    /// an array or function designator and a string literal yield pointers to the object or
    /// function they designate (6.5.3.2p3, 6.3.2.1p3-4, 6.4.5p6).  Every byte of an object
    /// is an object a pointer may point to (6.3.2.3p7), so for an object of `size` bytes at
    /// `base`, `base + d` is not zero for any `d` below `size`: `1 <= base <= 2^32 - size`.
    /// GCC and clang rely on it and delete `if ("text" == NULL)`, with the literal itself
    /// when nothing else uses it (issue #238).
    ///
    /// The address one past the end of an object whose size is known is not null either,
    /// by the rule every object accessed through a pointer follows already (`no_wrap`, and
    /// the pointer arithmetic of `forward_compared`): it is a valid pointer that compares
    /// greater than a pointer to any element of the object (C11 6.5.6p8, 6.5.8p5), so the
    /// object does not end with the last byte of the address space, and
    /// `base <= 2^32 - 1 - size`.  GCC and clang delete `if ("abc" + 4 == NULL)` as they
    /// do the test of an array's end.  Nothing is said of an address further out or
    /// before the object (`"abc" + 100`, `"abc" - 1`: no pointer arithmetic gives them),
    /// of the address after a function or an object of unknown size, or of a symbol that
    /// may be weak (`note_placeless`).
    ///
    /// The fact is one about the source's own symbol: an object the image has a place for
    /// has that address in the source too, and what the machine code compares is computed
    /// from its own bytes either way.  It is recorded with the conditions for defined
    /// behaviour, where a comparison needs it (as `forward_compared` does), and holds
    /// whatever the form of `v` (a choice between an address and a null pointer that a
    /// merged region left, an address converted to an integer).
    fn not_null(&mut self, ctx: &mut Ctx, v: T) {
        if ctx.placeless.is_empty() {
            return;
        }
        let mut seen = crate::fxhash::FxHashSet::default();
        let mut stack = vec![v];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) || seen.len() > 4096 {
                continue;
            }
            if let Some(&(size, end)) = ctx.placeless.get(&x) {
                let ok = if size == 1 && !end {
                    ctx.tm.nonzero(x)
                } else {
                    // `1 <= x`, and the last of the addresses said not to be null (that of
                    // the last byte, or the one past it) is at most `2^32 - 1`.
                    let first = ctx.tm.add_const(x, u32::MAX as u64);
                    let last = ctx.tm.konst(32, (u32::MAX - size).saturating_sub(end as u32) as u64);
                    ctx.tm.ule(first, last)
                };
                if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                    ctx.ub.push(ok);
                }
                continue;
            }
            // (What is loaded from memory is its contents, not the address it was read at.)
            let n = ctx.tm.node(x);
            if !matches!(n, crate::term::Node::Load(..)) {
                crate::bv::Prover::push_children(n, &mut stack);
            }
        }
    }

    /// `v` as one side of a comparison of addresses that `by_layout` reads: a byte of an
    /// object the image gives no address, or the address one past it (`Ctx::placeless`),
    /// or an address of the image.
    fn pointed<'c>(&self, ctx: &'c Ctx, v: T) -> Option<Pointed<'c>> {
        if ctx.tm.width(v) != 32 {
            return None;
        }
        if let Some(a) = ctx.tm.as_const(v) {
            return Some(Pointed::At(a as u32));
        }
        let (terms, off) = ctx.tm.linear(v);
        let [(base, 1)] = terms[..] else { return None };
        if let Some(size) = self.live_local(base) {
            return (off <= size as u64).then_some(Pointed::In {
                base,
                off: off as u32,
                size,
                lit: None,
                alone: true,
            });
        }
        let &(size, end) = ctx.placeless.get(&base)?;
        let lit = ctx.literals.get(&base).map(|b| &b[..]);
        // (An object of known size only: of a function, or an object of unknown size or of
        // no bytes, nothing is said here.)
        (end && off <= size as u64).then_some(Pointed::In {
            base,
            off: off as u32,
            size,
            lit,
            alone: lit.is_none() && ctx.distinct.contains(&base),
        })
    }

    /// The size of the declared variable of a function being run whose address is `base`
    /// (not of a compound literal, which if const-qualified need not be distinct from a
    /// string literal, C11 6.5.2.5p7; not of one whose size is not a constant).
    fn live_local(&self, base: T) -> Option<u32> {
        let &(size, _) = self.objs.get(&base).filter(|o| o.0 > 0)?;
        let p = self.prog();
        (self.frames.iter())
            .any(|fr| {
                let vars = &p.funcs[fr.func as usize].locals;
                (fr.locals.iter().zip(vars)).any(|(&b, l)| b == base && !l.name.is_empty())
            })
            .then_some(size)
    }

    /// What C says of the two addresses `x` and `y`, compared for equality, where one is
    /// the address of an object the image gives no place (`Ctx::placeless`), so that the
    /// values do not tell: a string literal the compiler folded away, an object the binary
    /// never forms the address of.  The compiler computed such a comparison when it built
    /// the code (GCC makes `"abc" == "xyz"` and `"abc" == (char *)&g` 0, clang `&a == &b`),
    /// and the source's two symbols would leave it open.
    ///
    /// * `Apart`: they differ, whatever the layout.  Two pointers compare equal only if
    ///   they point to the same object, or one points one past the end of an object and the
    ///   other to the start of the object that follows it (C11 6.5.9p6); each object has
    ///   its own storage while it lives (6.2.4p2).  So a byte of one object the program
    ///   declares is at the address of no byte of another: said of two objects that stand
    ///   alone (`stands_alone`; a variable of a function being run is one, `live_local`),
    ///   of one and a string literal, and of one such and an address inside an object the
    ///   image places.
    ///
    ///   Two string literals are not two objects in that sense: "it is unspecified whether
    ///   these arrays are distinct provided their elements have the appropriate values"
    ///   (6.4.5p7), so equal literals may be one array, and one may be the tail of another
    ///   (`"abc" + 1` and `"bc"`).  What does follow is that a byte holds one value: with
    ///   the first array at `x - i` and the second at `y - j`, `x == y` puts the two over
    ///   each other, and where they would then hold different bytes at one address they are
    ///   not there.  Nothing but the bytes is used: any overlap they allow counts as
    ///   possible, also one no linker makes.  The same of a literal and an address of the
    ///   image where the source's read-only data (`CEnv::rom`) holds other bytes.
    ///
    /// * `Open`: the result is the implementation's choice, and the image does not show
    ///   which it made: two literals whose bytes allow them to share the address, and the
    ///   end of one object against the start of another, which is equal exactly where the
    ///   second "happens to immediately follow the first" (6.5.9p6).  The comparison stays
    ///   the open question it is between two symbols, so what is proved holds for both
    ///   answers, and what it is left to is recorded (`Ctx::layout_open`): a difference
    ///   that needs one of the answers is not a difference of the code.
    ///
    /// * `Link`: two addresses of a relocatable object that differ as cverif placed it and
    ///   that the link may make equal (`LinkPieces::may_meet`: strings it merges, a section
    ///   it puts right after another).  Nothing is proved of a function that compares
    ///   them: its machine code is run as placed only.
    ///
    /// None where nothing is said: two addresses of a linked image (their values tell), a
    /// function, a weak symbol or an object of unknown size (not in `placeless`, or without
    /// an end), an end against anything but a start, a pointer of another form.
    /// Rust only uses the rule about overlapping bytes of two literals.
    /// Relational comparisons of two C objects are undefined (6.5.8p5) and do not come here.
    fn by_layout(&self, ctx: &Ctx, x: T, y: T) -> Option<Layout> {
        let rust = self.rust_body();
        if rust && ctx.literals.len() < 2 {
            return None;
        }
        let quoted = |lit: &[u8]| {
            let text = lit.strip_suffix(&[0]).unwrap_or(lit);
            let short = &text[..text.len().min(24)];
            let more = if short.len() < text.len() { "..." } else { "" };
            format!("\"{}{more}\"", short.escape_ascii())
        };
        let follows = |first: String, second: String| {
            Layout::Open(format!(
                "whether {second} immediately follows {first} in memory, which the image does not show (C11 6.5.9p6)"
            ))
        };
        let named = |ctx: &Ctx, base: T, lit: Option<&[u8]>| match lit {
            Some(l) => format!("the string literal {}", quoted(l)),
            // (As the source's symbol for its address is named: `&name#g3`.)
            None => {
                let name = match *ctx.tm.node(base) {
                    crate::term::Node::Sym(id) => ctx.tm.sym_name(id),
                    _ => "",
                };
                let name = name.strip_prefix('&').unwrap_or(name);
                format!("`{}`", name.rsplit_once('#').map_or(name, |n| n.0))
            }
        };
        let pair = (self.pointed(ctx, x)?, self.pointed(ctx, y)?);
        if rust
            && !matches!(
                &pair,
                (Pointed::In { lit: Some(_), .. }, Pointed::In { lit: Some(_), .. })
            )
        {
            return None;
        }
        match pair {
            // Two addresses of the image: their values tell, unless the image is an object
            // file and the link may make two that differ here the same.
            (Pointed::At(a), Pointed::At(b)) if a != b => Some(Layout::Link(self.env.link.as_ref()?.may_meet(a, b)?)),
            (Pointed::At(_), Pointed::At(_)) => None,
            (Pointed::In { base: a, .. }, Pointed::In { base: b, .. }) if a == b => None,
            (
                Pointed::In {
                    base: a,
                    off: i,
                    size: n,
                    lit: la,
                    alone: sa,
                },
                Pointed::In {
                    base: b,
                    off: j,
                    size: m,
                    lit: lb,
                    alone: sb,
                },
            ) => {
                if let (Some(la), Some(lb)) = (la, lb) {
                    // The second array starts `i - j` bytes into the first.
                    let d = i as i64 - j as i64;
                    let clash = (0..lb.len() as i64).any(|k| {
                        usize::try_from(d + k).is_ok_and(|at| la.get(at).is_some_and(|&c| c != lb[k as usize]))
                    });
                    if clash {
                        return Some(Layout::Apart);
                    }
                    if rust {
                        return Some(Layout::Open(
                            "whether the Rust literals share storage, which the image does not show".into(),
                        ));
                    }
                    return Some(match (i == n && j == 0, j == m && i == 0) {
                        (true, _) => follows(named(ctx, a, Some(la)), named(ctx, b, Some(lb))),
                        (_, true) => follows(named(ctx, b, Some(lb)), named(ctx, a, Some(la))),
                        _ => Layout::Open(format!(
                            "whether the string literals {} and {} share their storage, which is unspecified (C11 \
                             6.4.5p7) and the image holds neither",
                            quoted(la),
                            quoted(lb)
                        )),
                    });
                }
                // Two objects of which at most one is a string literal.
                if !(la.is_some() || sa) || !(lb.is_some() || sb) {
                    return None;
                }
                match (i < n, j < m) {
                    (true, true) => Some(Layout::Apart),
                    (false, true) if j == 0 => Some(follows(named(ctx, a, la), named(ctx, b, lb))),
                    (true, false) if i == 0 => Some(follows(named(ctx, b, lb), named(ctx, a, la))),
                    _ => None,
                }
            }
            (
                Pointed::In {
                    base,
                    off,
                    size,
                    lit,
                    alone,
                },
                Pointed::At(at),
            )
            | (
                Pointed::At(at),
                Pointed::In {
                    base,
                    off,
                    size,
                    lit,
                    alone,
                },
            ) => {
                // (A null pointer is the caller's matter: `not_null`.)
                let start = at
                    .checked_sub(off)
                    .filter(|&s| at != 0 && s.checked_add(size).is_some())?;
                let mut shared = false;
                if let Some(lit) = lit {
                    // The array would lie at `start`: where the source's read-only data
                    // holds another byte there, it does not.
                    for (rom, bytes) in &self.env.rom {
                        let (lo, hi) = ((*rom).max(start), (rom + bytes.len() as u32).min(start + size));
                        if lo >= hi {
                            continue;
                        }
                        if (lo..hi).any(|p| bytes[(p - rom) as usize] != lit[(p - start) as usize]) {
                            return Some(Layout::Apart);
                        }
                        shared = true;
                    }
                } else if !alone {
                    return None;
                }
                let placed = self.placed_object(at);
                match placed {
                    Some(_) if off < size => Some(Layout::Apart),
                    Some((g, true)) if off == size => {
                        let second = format!("`{}`", self.prog().globals[g as usize].name);
                        Some(follows(named(ctx, base, lit), second))
                    }
                    None if shared => Some(Layout::Open(format!(
                        "whether {} shares the storage of the read-only data at {at:#x}, which is unspecified (C11 \
                         6.4.5p7) and the image does not show",
                        named(ctx, base, lit)
                    ))),
                    _ => None,
                }
            }
        }
    }

    /// The object of the program that stands alone (`stands_alone`) and that the image
    /// places over the address `at`, with whether `at` is its first byte.
    fn placed_object(&self, at: u32) -> Option<(u32, bool)> {
        let p = self.prog();
        (self.env.global_addr.iter().enumerate()).find_map(|(g, a)| {
            let a = (*a)?;
            let size = p.size_of(p.globals[g].ty).filter(|&n| n > 0)?;
            (at >= a && at - a < size && self.stands_alone(g as u32)).then_some((g as u32, at == a))
        })
    }

    fn str_addr(&mut self, ctx: &mut Ctx, s: u32) -> T {
        if let Some(a) = self.env.str_addr[s as usize] {
            return ctx.tm.konst(32, a as u64);
        }
        // Not found in the image: a private object holding the literal's bytes, one for
        // each literal the source writes.  Whether two literals with the same bytes are one
        // array is unspecified (C11 6.4.5p7), and nothing in the image says which the
        // build made them, so their addresses are two symbols of which neither answer is
        // known (`by_layout`).  In Rust, repeated uses of a constant need not
        // share storage either.
        let base = ctx.private_base(&format!("&str#{s}"));
        self.str_bases.insert(base, s);
        // Its bytes are what the object holds where nothing was stored (`Ctx::literal_initial`),
        // read only where something reads them.
        let bytes = &self.prog().strings[s as usize];
        ctx.literals.entry(base).or_insert_with(|| bytes.to_vec());
        ctx.placeless
            .entry(base)
            .or_insert(Self::placeless_extent(Some(bytes.len() as u32)));
        base
    }

    fn lvalue(&mut self, ctx: &mut Ctx, e: &Expr) -> R<(T, Bounds)> {
        self.access_root = None;
        self.place_address(ctx, e, PlaceUse::Access)
    }

    fn borrowed_place(&mut self, ctx: &mut Ctx, lv: &Expr, ty: TypeId) -> R<(T, Bounds)> {
        let raw = if self.rust_body() {
            // A Rust raw borrow can project a field or element from an
            // unaligned base. A reference still requires alignment.
            self.prog().rust_refs.get(&lv.ty) != Some(&ty)
        } else {
            // C11 6.5.3.2p3: &*p is p, and &p[i] is p + i. Neither
            // requires alignment or reads an object of the pointed-to type.
            matches!(lv.kind, EK::Deref(_))
        };
        let usage = if raw { PlaceUse::RawAddress } else { PlaceUse::Address };
        // An opaque Rust import shares the address and extent of the C
        // definition. Forming its address does not read any of its bytes.
        if let EK::Global(id) = lv.kind
            && self.rust_body()
            && self.prog().globals[id as usize].ty != lv.ty
        {
            let object = Expr {
                kind: EK::Global(id),
                loc: lv.loc,
                ty: self.prog().globals[id as usize].ty,
            };
            return self.place_address(ctx, &object, usage);
        }
        self.place_address(ctx, lv, usage)
    }

    /// A reference by name or an initializer is in the local's block.
    /// This can be a new lifetime using the same symbolic base.
    fn local_base(&mut self, var: u32) -> T {
        let base = self.frames.last().unwrap().locals[var as usize];
        self.ended_locals.remove(&base);
        base
    }

    fn place_address(&mut self, ctx: &mut Ctx, e: &Expr, usage: PlaceUse) -> R<(T, Bounds)> {
        let p = self.prog();
        // Also catches projections through temporary references, e.g. get().field.
        if !p.rust_layouts.is_empty() && p.rust_layouts.contains_key(&e.ty) {
            ctx.rust_layouts.insert(e.ty);
        }
        match &e.kind {
            EK::Local(i) => {
                let base = self.local_base(*i);
                Ok((base, p.size_of(e.ty).map(|s| (base, s))))
            }
            EK::Global(g) => {
                let object = &p.globals[*g as usize];
                let gty = object.ty;
                if self.rust_body() && e.ty != gty {
                    return Err(Stop::Unsupported(format!(
                        "access to opaque Rust static '{}'",
                        object.name
                    )));
                }
                // A bad literal relocation can leave init_bytes unresolved.
                // Reading the image as the source initializer in that case
                // could give a Rust reference an invalid address.
                if object.is_const && self.env.data_note_objects.contains(&(*g as usize)) && self.rust_body() {
                    return Err(Stop::Unsupported(format!(
                        "invalid Rust literal reference in '{}'",
                        object.name
                    )));
                }
                // The declaration controls decay and indexing, while
                // the definition controls storage. Relying on these
                // distinct views is outside ISO C (6.2.7p2).
                if e.ty != gty
                    && (matches!(p.ty(e.ty), Type::Array(..)) || matches!(p.ty(gty), Type::Array(..)))
                    && !p.may_be_compatible_strict(e.ty, gty, 0)
                {
                    let unit = self
                        .frames
                        .last()
                        .and_then(|fr| p.func_def_unit.get(fr.func as usize).copied().flatten())
                        .and_then(|u| p.units.get(u as usize))
                        .or_else(|| p.files.get(e.loc.file as usize))
                        .map_or("?", String::as_str);
                    let other = p.files.get(object.loc.file as usize).map_or("?", String::as_str);
                    ctx.object_views.insert(format!(
                        "access to {} as {} in {unit} despite the incompatible declaration as {} at {other}:{}",
                        object.name,
                        p.type_name(e.ty),
                        p.type_name(gty),
                        object.loc.line
                    ));
                }
                let base = self.global_addr(ctx, *g);
                if self.env.null_globals.contains(g) {
                    // (No object is there: nothing is said of what other pointers reach.)
                    return Ok((base, None));
                }
                if !self.touched.contains(g) && self.touched.len() < 32 && ctx.region(base).is_none() {
                    self.touched.push(*g);
                    for i in 0..self.claims.len() {
                        let (a, ty) = self.claims[i];
                        self.not_inside_global(ctx, a, ty, *g, base);
                    }
                }
                if let Some(size) = self.global_extent(*g).filter(|&s| s > 0)
                    && ctx.region(base).is_none()
                    && !self.named.iter().any(|x| x.0 == base)
                    && self.named.len() < 64
                {
                    let sealed = self.env.sealed.contains_key(g) || self.env.borrowed_statics.contains(g);
                    self.named.push((base, size, sealed, gty, *g));
                    for i in 0..self.unknown_derefs.len() {
                        let (a, n, lty, holder) = self.unknown_derefs[i];
                        let sealed = sealed && !self.holds(holder, *g);
                        self.apart_from_named(ctx, (a, n, lty), (base, size, gty), sealed)?;
                    }
                    // (And the bytes that lie in one object with an access made before.)
                    if !self.spans.is_empty() && self.extent_known(*g) {
                        for &(a, n) in &self.spans {
                            inside_or_apart(ctx, a, n, base, size, false, None)?;
                        }
                    }
                    let stores: Vec<Access> = (self.accesses.iter())
                        .filter(|y| y.store && y.via.at.is_some() && y.guard.is_none())
                        .cloned()
                        .collect();
                    for y in &stores {
                        self.store_apart_from_object(ctx, y, (base, size, gty))?;
                    }
                }
                Ok((base, self.global_extent(*g).map(|s| (base, s))))
            }
            EK::Str(s) => {
                let base = self.str_addr(ctx, *s);
                Ok((base, Some((base, p.strings[*s as usize].len() as u32))))
            }
            EK::Func(f) => Ok((self.func_addr(ctx, *f), None)),
            // An element of an array the compiler broke up (see `element_slots`): the part
            // that holds it.
            EK::Deref(ptr)
                if let Some((g, off)) = const_element(ptr)
                    && matches!(p.ty(p.globals[g as usize].ty), Type::Array(..))
                    && let Some(parts) = self.env.split.get(&g) =>
            {
                let size = p.size_of(e.ty).unwrap_or(u32::MAX);
                let Some(&(o, n, addr)) =
                    (parts.iter()).find(|x| off >= x.0 && (off - x.0).saturating_add(size) <= x.1)
                else {
                    return self.unsupported(
                        "element of an array that the compiler broke up into separate objects and did not keep",
                        e,
                    );
                };
                let base = ctx.tm.konst(32, addr as u64);
                Ok((ctx.tm.add_const(base, (off - o) as u64), Some((base, n))))
            }
            EK::Deref(ptr) => {
                // A reference to an opaque C static may have passed
                // through locals and calls. Its Rust storage type tells
                // us neither the C fields nor which bytes are padding.
                if p.rust_opaque_storage.contains(&e.ty) && self.rust_body() {
                    return self.unsupported("dereference of opaque Rust storage", e);
                }
                self.ptr_root = None;
                // (Under `&` the lvalue is not accessed: `&s.a[n]` is one past the end.)
                let formed = usage != PlaceUse::Access;
                let (a, bounds) = self.pointer(ctx, ptr, formed, !formed)?;
                let root = self.ptr_root.take();
                let a = ctx.settle(a)?;
                self.access_root = root.map(|r| (a, r));
                let bounds = match bounds {
                    Some((base, size)) => Some((ctx.settle(base)?, size)),
                    None => None,
                };
                if usage == PlaceUse::RawAddress {
                    // Forming a raw address evaluates the pointer, but
                    // makes no typed access to the pointed-to object.
                    return Ok((a, bounds));
                }
                // Rust volatile operations may address a device register
                // outside any allocation, including at address zero. Do
                // not apply the ordinary C null-dereference rule to them.
                if p.is_volatile(e.ty) && self.rust_body() {
                    if ctx.region(a).is_some() {
                        return self.unsupported("volatile Rust access to private storage", e);
                    }
                    typed_alignment(ctx, a, p.align_of(e.ty));
                    return Ok((a, bounds));
                }
                // A pointer of unknown origin does not point into an object whose address the
                // program never takes, nor partly into an object.
                let holder = root_local(ptr).map(|l| (self.frames.last().map_or(0, |f| f.func), l));
                // (An element of an array that is a member of a union, `u->a[i]`: as the
                // union, whose type rules no named object out.)
                let dty = access_union(p, e).unwrap_or(e.ty);
                // (Rust: a reference designates an object of its type, see `claims`.)
                let rust = self.rust_body();
                if !rust {
                    if self.derefs.len() >= 32 {
                        self.derefs.drain(..16);
                    }
                    let key = e as *const Expr as usize;
                    self.deref_taken.retain(|d| d.0 != key);
                    self.derefs.push((key, a, holder, bounds.is_none()));
                }
                // (Not of an address that is only formed: `&p[n]` is `p + n`, neither the `&`
                // nor the `*` evaluated (C11 6.5.3.2p3), and may be the address one past the
                // end of an array, which is that of whatever object follows it (6.5.9p6).)
                if bounds.is_none()
                    && !formed
                    && let Some(n) = p.size_of(e.ty).filter(|&s| s > 0)
                    && !self.unknown_derefs.contains(&(a, n, dty, holder))
                    && self.unknown_derefs.len() < 64
                {
                    self.unknown_derefs.push((a, n, dty, holder));
                    for i in 0..self.named.len() {
                        let (base, size, sealed, gty, g) = self.named[i];
                        let sealed = sealed && !self.holds(holder, g);
                        self.apart_from_named(ctx, (a, n, dty), (base, size, gty), sealed)?;
                    }
                }
                // Accessing an object through a pointer that is not suitably aligned for its
                // type is undefined (C11 6.3.2.3p7); compilers rely on it.
                let align = p.align_of(e.ty).min(packed_bound(p, ptr).unwrap_or(u32::MAX));
                // A path can settle the address to a constant (for example, after
                // reloading a pointer whose bytes a previous store overwrote). A
                // false alignment condition still rules out this C access. Merely
                // forming an address need not access the object.
                if !typed_alignment(ctx, a, align) && !rust && !formed {
                    return Err(Stop::Undefined);
                }
                // A Rust raw pointer or shared borrow can view part of
                // another value, including one of the same type. A record
                // can also represent a wide integer or a fixed array.
                // Keep the C read-only case below separate.
                if let Type::Record(_) = p.ty(e.ty)
                    && (!rust || self.aliasing() != Aliasing::Off)
                    && let Some(size) = p.size_of(e.ty).filter(|&s| s > 0)
                    && !self.claims.contains(&(a, e.ty))
                    && !p.aliases_all(e.ty)
                {
                    // (GCC's own rule where this access and every earlier claim were made in
                    // code GCC built with it; elsewhere ISO C's alone where only those are
                    // taken, see `iso_only`.)
                    let here = self.access_in_gcc_units(e.ty, None);
                    let gcc = here && !self.claims_outside_gcc;
                    let typeless = self.claims_typeless || self.typeless_units() == Some(true);
                    for &(other, ty) in self.claims.iter().filter(|_| rust) {
                        if self.aliasing() == Aliasing::Compiler
                            && (gcc || !strictest(STRICT_ISO_ALIASING))
                            && let Some(osize) = p.size_of(ty)
                            && !may_contain(p, ty, p.unqual(e.ty))
                            && !may_contain(p, e.ty, p.unqual(ty))
                            // (GCC tells a structure that holds an array of `char` from
                            // nothing by its type, see `Program::typeless`.)
                            // (GCC 14.3 and later; earlier ones tell it apart as any.)
                            && !(gcc && typeless && (p.typeless(ty) || p.typeless(e.ty)))
                        {
                            // Structures of unrelated types are distinct objects.  Not so
                            // by the letter of the standard: allocated storage may be reused
                            // for another type, and a load followed by a store of the other
                            // type is then defined.  It is what GCC and clang assume all the
                            // same (they exchange the two), so it belongs to the compilers'
                            // model: used last, and a proof that needs it says so.
                            let d1 = ctx.tm.sub(a, other);
                            let n1 = ctx.tm.konst(32, osize as u64);
                            let in1 = ctx.tm.ult(d1, n1);
                            let d2 = ctx.tm.sub(other, a);
                            let n2 = ctx.tm.konst(32, size as u64);
                            let in2 = ctx.tm.ult(d2, n2);
                            let any = ctx.tm.or(in1, in2);
                            let ok = ctx.tm.not(any);
                            self.typed_rule(ctx);
                            if gcc {
                                ctx.assume_model_backed(ok)?;
                            } else {
                                ctx.assume_model(ok)?;
                            }
                        }
                    }
                    // A stack protector reads its guard implicitly, even when
                    // the C text never mentions it. Under the same rule
                    // as not_inside_global, a larger record cannot overlap
                    // that word. Scalar stores, calls and byte fills are free
                    // to change it.
                    if size > 4
                        && let Some(g) = self.env.guard_word
                        && ctx.stack_guard == Some(g)
                        && self.aliasing() != Aliasing::Off
                    {
                        let base = ctx.tm.konst(32, g as u64);
                        self.record_apart_from_object(ctx, a, size, base, 4);
                    }
                    if rust && self.claims.len() < 64 {
                        self.claims.push((a, e.ty));
                        self.claims_outside_gcc |= !here;
                        self.claims_typeless |= self.typeless_units() == Some(true);
                        for i in 0..self.touched.len() {
                            let g = self.touched[i];
                            let base = self.global_addr(ctx, g);
                            self.not_inside_global(ctx, a, e.ty, g, base);
                        }
                    }
                    // C code that stores to no memory: two structures of one type it reads
                    // are taken to be one or apart, as before.  No compiler assumes that of
                    // two loads, but nothing such code does tells a structure that lies
                    // partly over another from two that are apart with the same contents:
                    // it reads the same values at the same addresses either way.  (With
                    // this the rounds of a loop that reads two such structures keep what
                    // was read from each; the pairs of accesses say nothing, there being
                    // no store.)
                    if !rust && !self.read_structs.contains(&(a, e.ty)) && self.reads_only() {
                        for &(other, ty) in &self.read_structs {
                            if ty == e.ty {
                                no_partial_overlap(ctx, a, other, size);
                            }
                        }
                        if self.read_structs.len() < 64 {
                            self.read_structs.push((a, e.ty));
                        }
                    }
                }
                // A constant address is a device register or the like, except zero: that
                // is a null pointer however it came about.
                if ctx.tm.as_const(a).is_none_or(|a| a == 0) && ctx.region(a).is_none() {
                    self.deref_roots.push(a);
                }
                Ok((a, bounds))
            }
            EK::Member(b, off) => {
                // A member of a structure the compiler broke up: the part that holds it.
                let (mut root, mut total) = (&**b, *off);
                while let EK::Member(inner, o) = &root.kind {
                    (root, total) = (&**inner, total + *o);
                }
                if let EK::Global(g) = root.kind
                    && let Some(parts) = self.env.split.get(&g)
                {
                    let size = p.size_of(e.ty).unwrap_or(u32::MAX);
                    let Some(&(o, n, addr)) =
                        (parts.iter()).find(|x| total >= x.0 && (total - x.0).saturating_add(size) <= x.1)
                    else {
                        return self.unsupported(
                            "member of a structure that the compiler broke up into separate objects and did not keep",
                            e,
                        );
                    };
                    let base = ctx.tm.konst(32, addr as u64);
                    return Ok((ctx.tm.add_const(base, (total - o) as u64), Some((base, n))));
                }
                let (a, bounds) = self.place_address(ctx, b, usage)?;
                let m = ctx.tm.add_const(a, *off as u64);
                // (A member of `*p` is in the object `p` points into.)
                self.access_root = match self.access_root {
                    Some((x, r)) if x == a => Some((m, r)),
                    _ => None,
                };
                Ok((m, bounds))
            }
            EK::Compound { var, zero, items } => {
                let base = self.local_base(*var);
                self.init_object(ctx, base, e.ty, *zero, items)?;
                Ok((base, p.size_of(e.ty).map(|s| (base, s))))
            }
            // A structure rvalue is designated by the address of the temporary that holds it.
            _ if matches!(p.ty(e.ty), Type::Record(_)) && !matches!(e.kind, EK::BitField(..)) => {
                let base = self.eval(ctx, e)?;
                Ok((base, p.size_of(e.ty).map(|s| (base, s))))
            }
            _ => self.unsupported("expression is not an lvalue", e),
        }
    }

    /// Evaluate a pointer-valued expression, tracking the object it points into when that is syntactically evident.
    /// `forming` records that this pointer is formed as a value (`&a[i]`, `p + i`), see the
    /// count with a sign below. `subscript` marks the immediate operand of an accessed
    /// dereference, so a subscript of an inner array stays within it (see `inner_array_size`).
    fn pointer(&mut self, ctx: &mut Ctx, e: &Expr, forming: bool, subscript: bool) -> R<(T, Bounds)> {
        match &e.kind {
            EK::Addr(lv) => {
                // Taking an address does not access the object.
                let n = self.deref_roots.len();
                self.access_root = None;
                let r = self.borrowed_place(ctx, lv, e.ty);
                self.deref_roots.truncate(n);
                // The address of a member of `*p` (an array member decays to it: `p->a[i]`)
                // is in the object `p` points into, and so is what pointer arithmetic on it
                // reaches (C11 6.5.6p8): `p` is its root, as for the member itself.
                let root = match (&r, self.access_root) {
                    (Ok((a, _)), Some((x, root))) if *a == x => Some(root),
                    _ => None,
                };
                // The member lies at or above `p`, in its object or one past its end
                // (C11 6.7.2.1p15: members are at increasing addresses from the start of the
                // structure; see `forward`).
                if let (Ok((a, _)), Some(root)) = (&r, root)
                    && ctx.region(root).is_none()
                    && ctx.tm.as_const(root).is_none()
                    && ctx.tm.const_diff(*a, root).is_some_and(|d| (1..1 << 31).contains(&d))
                {
                    self.note_forward(root, *a);
                }
                (self.ptr_root, self.access_root) = (root, None);
                r
            }
            EK::PtrAdd(ptr, idx, es) => {
                // The pointer and the count are evaluated in either order, as the operands
                // of any operator (C11 6.5p3; of `t[i]` too, which is `*(t + i)`): the
                // pointer first, or the count where one of the two does something
                // (`t[(*i)++][*j]`, `(*i)++[a + *j]`, which GCC and clang read differently).
                let t0 = self.activity();
                let open = ((effectful(self.prog(), ptr) || effectful(self.prog(), idx)) && self.c_orders())
                    .then(|| ctx.order_point(crate::sym::ORDER_OPERANDS, e as *const Expr as usize));
                if let Some((true, _)) = open {
                    let root = self.ptr_root.take();
                    self.eval_ahead(ctx, idx)?;
                    self.ptr_root = root;
                }
                let counted = self.activity();
                // (`(p + i) + j` forms `p + i` too.)
                let (pv, mut bounds) = self.pointer(ctx, ptr, forming, false)?;
                // An element of an array that is a member of a structure, accessed: the
                // access lies within that array, not merely within the structure.
                if subscript
                    && let EK::Addr(arr) = &ptr.kind
                    && let Some(size) = inner_array_size(self.prog(), arr, *es)
                {
                    bounds = Some((pv, size));
                }
                let root = self.ptr_root.take();
                let pointed = self.activity();
                let iv = self.eval(ctx, idx)?;
                if let Some((other, at)) = open {
                    let mid = if other { counted } else { pointed };
                    self.note_order(ctx, (crate::sym::ORDER_OPERANDS, at), t0, mid)?;
                }
                // (The count may itself have evaluated pointers.)
                self.ptr_root = root;
                let iv = ctx.tm.resize(iv, 32, true);
                let scaled = ctx.tm.scale(iv, *es as u64);
                let sum = ctx.tm.add(pv, scaled);
                // An object does not wrap around the end of the address space and pointer
                // arithmetic stays within one: adding a count that cannot be negative
                // does not give a lower address.
                let p = self.prog();
                let mut count = &**idx;
                // Through conversions that keep the value: between types of one signedness,
                // and of a bit-field narrower than `int` to `int`.  (`(int)u` with `u` above
                // INT_MAX is negative, a step back: not a count that cannot be negative.)
                while let EK::Cast(x) = &count.kind
                    && p.size_of(x.ty) == Some(4)
                    && p.size_of(count.ty) == Some(4)
                    && (p.is_signed(x.ty) == p.is_signed(count.ty)
                        || matches!(&x.kind, EK::Load(b) if matches!(b.kind, EK::BitField(.., w) if w < 32)))
                {
                    count = x;
                }
                // (`p - n` is a step back by `n`, its count negated: left as it was, the
                // condition below costing more there than it was seen to give.)
                let signed = matches!(p.ty(p.unqual(count.ty)), Type::Int { signed: true, .. })
                    && !matches!(count.kind, EK::Neg(_));
                let counted = matches!(
                    p.ty(p.unqual(count.ty)),
                    Type::Int {
                        signed: false,
                        size: 4,
                        ..
                    }
                );
                if counted && ctx.region(pv).is_none() && ctx.tm.as_const(iv).is_none() {
                    let ok = ctx.tm.ule(pv, sum);
                    if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                        ctx.ub.push(ok);
                    }
                    // Nor is any object larger than PTRDIFF_MAX bytes (GCC and clang create
                    // none, and compile `p + n` as an offset that has a sign): a count that
                    // reaches further leaves every object the pointer could point into.
                    // (Said of a count that is a variable as it stands.  A computed one,
                    // `p + (n - 1)` with `n` zero, is a step back in every compiler: nothing
                    // more is assumed of it than the line above.)
                    let plain = matches!(count.kind, EK::Load(_));
                    let most = ctx.tm.konst(32, (i32::MAX as u64) / (*es).max(1) as u64);
                    let ok = ctx.tm.ule(iv, most);
                    if plain && ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                        ctx.ub.push(ok);
                    }
                    // A computed count read with a sign (the step back) moves the pointer
                    // by less than PTRDIFF_MAX bytes either way, both pointers being in one
                    // object (or one past its end), no object being that large: `es` times
                    // its signed value is within the 32 bits.  (`n - 1 - i` as a loop's
                    // step starts it, an unknown: the binary's pointer that steps down by
                    // `es` then meets the array's base exactly when the count reaches zero.)
                    if !plain && *es >= 2 {
                        let half = (1u64 << 31) / *es as u64;
                        let shifted = ctx.tm.add_const(iv, half);
                        let lim = ctx.tm.konst(32, 2 * half);
                        let ok = ctx.tm.ult(shifted, lim);
                        if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                            ctx.ub.push(ok);
                        }
                    }
                } else if signed && forming && ctx.region(pv).is_none() && ctx.tm.as_const(iv).is_none() {
                    // A count with a sign, the pointer formed as a value (compared, stored,
                    // passed on): `pv` and `pv + iv * es` are both in one object or one past
                    // its end (C11 6.5.6p8), which does not wrap around the end of the
                    // address space (see `no_wrap`), so the sum lies above `pv` for a count
                    // that is not negative and below it for one that is; and the distance
                    // between them, `es` times the count, is less than PTRDIFF_MAX bytes,
                    // no object being that large (as above).  The count's value is that of
                    // its type, read with its sign: a count of a wider type that is out of
                    // the 32 bits leaves every object, so its low bits are as good.  (clang
                    // compiles `for (e = &t[0], top = &t[n]; e < top; e++)` with `n` a
                    // bit-field or an `unsigned short` as `if (n != 0) do ... while (e <
                    // top)`, the test of `e < top` at the entry dropped.)  Said only of a
                    // pointer formed as a value: one that is only dereferenced is in its
                    // object by the access (`no_wrap`).
                    let zero = ctx.tm.konst(32, 0);
                    let neg = ctx.tm.slt(iv, zero);
                    let down = ctx.tm.ule(sum, pv);
                    let up = ctx.tm.ule(pv, sum);
                    let ok = ctx.tm.ite(neg, down, up);
                    if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                        ctx.ub.push(ok);
                    }
                    if *es >= 2 {
                        let half = (1u64 << 31) / *es as u64;
                        let shifted = ctx.tm.add_const(iv, half);
                        let lim = ctx.tm.konst(32, 2 * half);
                        let ok = ctx.tm.ult(shifted, lim);
                        if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                            ctx.ub.push(ok);
                        }
                    }
                } else if let Some(c) = ctx.tm.as_const(iv)
                    && ctx.region(pv).is_none()
                    && (c as u32 as i32) < 0
                {
                    // A step back stays below the pointer: `--s` does not pass address zero
                    // and come out above `s`.
                    let ok = ctx.tm.ule(sum, pv);
                    if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                        ctx.ub.push(ok);
                    }
                } else if forming
                    && let Some(c) = ctx.tm.as_const(iv)
                    && ctx.region(pv).is_none()
                    && (c as u32 as i32) > 0
                {
                    // So does a step forward stay above it (see `forward`).
                    self.note_forward(pv, sum);
                }
                // A pointer formed as a value is null exactly when its operand is (see
                // `steps`).  (Of a step of 0 the result is the operand: nothing to say.)
                if forming && sum != pv && ctx.region(pv).is_none() && !self.steps.contains(&(pv, sum)) {
                    if self.steps.len() >= MAX_FORWARD {
                        self.steps.remove(0);
                    }
                    self.steps.push((pv, sum));
                }
                Ok((sum, bounds))
            }
            EK::Cast(x) if self.prog().is_ptr(x.ty) && self.prog().is_ptr(e.ty) => {
                // A cast to another pointer type keeps the object but not the element type; keep the bounds.
                self.pointer(ctx, x, forming, false)
            }
            _ => {
                let v = self.eval(ctx, e)?;
                self.ptr_root = Some(v);
                Ok((v, None))
            }
        }
    }

    // ----- expressions ------------------------------------------------------

    /// A pointer into a local object and a pointer that cannot have been derived from that
    /// object's address (it existed before the address was known to anyone) are not equal.
    fn distinct_objects(&mut self, ctx: &mut Ctx, a: T, b: T) -> R<()> {
        let Some((base, _)) = ctx.private_split(a) else {
            return Ok(());
        };
        if !self.objs.contains_key(&base) || ctx.mentions_private(b) {
            return Ok(());
        }
        if let Some(e) = self.mem.exposed.iter().find(|e| e.base == base)
            && ctx.may_point_into(b, e)
        {
            return Ok(());
        }
        let ne = ctx.tm.ne(a, b);
        ctx.assume(ne)
    }

    fn bool_to_int(&mut self, ctx: &mut Ctx, b: T) -> T {
        ctx.tm.zext(b, 32)
    }

    /// Calls and volatile accesses, loads, and stores to world memory so far, how far
    /// `rw` goes, and how far the accesses through lvalues go (`access_seq`).
    fn activity(&self) -> Activity {
        (
            self.events.len() + self.volatile.len(),
            self.loads,
            self.mem.stores,
            self.rw.len(),
            self.access_seq,
        )
    }

    /// What has been observably done so far (see `Observed`): the calls and volatile accesses
    /// made, the stores to world memory (`Mem::stores`, which counts every store a merged
    /// region's arms made too: `Ctx::join_mem`) and its snapshot, the objects exposed, and
    /// the stores to them.
    pub(crate) fn observed(&self) -> Observed {
        let mut bases: Vec<T> = self.mem.exposed.iter().map(|e| e.base).collect();
        bases.sort_unstable();
        bases.dedup();
        let exposed_stores = bases
            .iter()
            .map(|b| self.mem.private_stores.get(b).copied().unwrap_or(0))
            .sum();
        (
            self.events.len(),
            self.volatile.len(),
            self.mem.stores,
            self.mem.epoch,
            self.mem.exposed.len(),
            exposed_stores,
        )
    }

    /// The outermost function is about to make a call, its arguments `args` evaluated:
    /// remember what the stack protector's check made before it would see (see `TailCall`).
    /// `followed`: the source follows the callee (its body may reach an object of the
    /// function's frame whose address was given away before).
    /// A function the source follows records its calls the same way, in `inner_tails` (see
    /// `Returned::tail`).
    fn note_tail_call(&mut self, ctx: &Ctx, args: &[T], followed: bool) {
        let depth = self.frames.len();
        if !self.note_returns || depth == 0 {
            return;
        }
        let seq = if depth == 1 {
            self.tail_seq += 1;
            self.tail_seq
        } else {
            self.inner_seq += 1;
            self.inner_seq
        };
        // (An object of the frame of the function that makes the call, which is what the
        // frame cannot be released before.  One of the frame of a caller of that function,
        // which the source follows it from, outlives the call whatever the function does
        // with its own frame: see `of_a_caller`.  A callee the source follows may be given
        // such an object, or reach one that was given away: it must not find the address of
        // an object of the function's own frame there, see `frame_kept`.)
        let exposed = followed && self.mem.exposed.iter().any(|e| !self.of_a_caller(e.base, depth));
        let reach = args.iter().any(|&v| self.mentions_frame(ctx, v, depth))
            || (exposed
                && (depth != 1
                    || args
                        .iter()
                        .any(|&v| self.mem.exposed.iter().any(|e| ctx.may_point_into(v, e)))))
            || (followed && depth != 1 && self.frame_kept(ctx, depth));
        let t = TailCall {
            reach,
            exposed_accesses: exposed.then_some(ctx.exposed_accesses),
            event: self.events.len(),
            volatile: self.volatile.len(),
            writes: self.mem.world.clone(),
            epoch: self.mem.epoch,
            exposed: self.mem.exposed.clone(),
            after: None,
            nest: self.call_nest,
            seq,
        };
        if depth == 1 {
            self.tail_call = Some(t);
        } else {
            // (What deeper activations recorded is theirs, and they have returned.)
            self.inner_tails.truncate(depth);
            self.inner_tails.resize(depth, None);
            self.inner_tails[depth - 1] = Some(t);
        }
    }

    /// Is `base` an object of the frame of a caller of the activation at `depth` (the
    /// outermost one is at depth 1): a local, a block of `alloca` or a variable-length array,
    /// or the variable-argument area of one of the activations the source followed that one
    /// from?
    ///
    /// Such an object lives until its own function's block ends, which is after the
    /// activation at `depth` has returned: that activation releasing its frame before its
    /// last call (a sibling call) takes nothing from it, so a callee that can reach it does
    /// not keep that frame.  Only what is found in a caller's activation is one: a
    /// temporary, a string that has no place in the image, an object of an activation that
    /// has ended, and whatever else is in none of them, are taken to be of the frame.  (The
    /// objects of two activations alive at the same time are distinct: see `enter`.)  No
    /// object is one for the outermost activation.
    fn of_a_caller(&self, base: T, depth: usize) -> bool {
        let callers = depth.saturating_sub(1).min(self.frames.len());
        (self.frames[..callers].iter())
            .any(|f| f.locals.contains(&base) || f.allocas.contains(&base) || f.va == Some(base))
    }

    /// Does `v` mention the address of a private object other than those of the callers of
    /// the activation at `depth` (see `of_a_caller`)?  For the outermost activation: of any
    /// private object (`Ctx::mentions_private`).
    fn mentions_frame(&self, ctx: &Ctx, v: T, depth: usize) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![v];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if ctx.private_bases.contains(&x) {
                if !self.of_a_caller(x, depth) {
                    return true;
                }
                continue;
            }
            crate::bv::Prover::push_children(ctx.tm.node(x), &mut stack);
        }
        false
    }

    /// Is the address of an object of the frame of the activation at `depth` kept where a
    /// function it calls may find it without being given it: in world memory, or in an
    /// object of one of its callers (`of_a_caller`), which that function may be given or may
    /// reach, as anyone may who the object was given to?
    ///
    /// Asked for a callee the source follows, whose body makes no event that would say what
    /// it can reach.  `escapes` says it for a call compared as a call: the live local
    /// objects whose address a value in memory the callee reads is computed from
    /// (`note_escape`, `Ctx::address_bases`) are handed over with it, and so on from inside
    /// them.  The same is asked here of every value stored in world memory or in a caller's
    /// object, overwritten since or not.  Unknown contents left by a call hold the address
    /// of no object that was not exposed then, which `note_tail_call` asks apart.
    ///
    /// An object of the frame is here a live local object (`objs`: a local, a block of
    /// `alloca`, a temporary) that is not found in a caller's activation.  The address of
    /// one whose life has ended keeps no frame (the callee cannot use it), nor does that of
    /// an object that is no local at all.  So a chain of pointers from world memory or from
    /// a caller's object to an object of the frame is found at its first link out of the
    /// callers' objects: every link before it is a caller's object, whose stores are looked
    /// at, and a live temporary of a caller counts as of the frame.  (An argument that
    /// mentions any private object but a caller's is refused before this is asked.)
    fn frame_kept(&self, ctx: &Ctx, depth: usize) -> bool {
        let own: Vec<T> = (self.objs.keys().copied())
            .filter(|&x| !self.of_a_caller(x, depth))
            .collect();
        // (A term is made after every term it is built from, and is numbered in that order:
        // one older than the addresses of all these objects mentions none of them.  That is
        // most of what is in memory when a small function is followed many times.)
        let Some(&oldest) = own.iter().min() else {
            return false;
        };
        let callers = (self.mem.private.iter())
            .filter(|(r, _)| self.of_a_caller(**r, depth))
            .flat_map(|(_, log)| log.iter());
        let mut stack: Vec<T> = (self.mem.world.iter().chain(callers))
            .filter(|w| w.havoc.is_none())
            .map(|w| w.val)
            .collect();
        let mut seen = HashSet::new();
        while let Some(x) = stack.pop() {
            if x < oldest || !seen.insert(x) {
                continue;
            }
            if ctx.private_bases.contains(&x) {
                if own.contains(&x) {
                    return true;
                }
                continue;
            }
            let n = ctx.tm.node(x);
            // (What was loaded from memory is its contents, not computed from the address
            // it was loaded from.)
            if !matches!(n, crate::term::Node::Load(..)) {
                crate::bv::Prover::push_children(n, &mut stack);
            }
        }
        false
    }

    /// Two parts of an expression were evaluated one after the other where the language
    /// leaves the order open (`before`, `mid`, and now): another order is a different
    /// execution if one part did something observable and the other observed or did
    /// something too.  Remembered for the driver, which then tries the other orders before
    /// it reports a difference, and for the path (`Ctx::flip_order`).
    fn note_order(&mut self, ctx: &mut Ctx, point: (u8, usize), before: Activity, mid: Activity) -> R<()> {
        let now = self.activity();
        self.note_parts(ctx, point, (before, mid), (mid, now))
    }

    /// `note_order` of two parts not evaluated one right after the other: each from the
    /// `activity` before it to the one after it.
    fn note_parts(
        &mut self,
        ctx: &mut Ctx,
        (kind, idx): (u8, usize),
        x: (Activity, Activity),
        y: (Activity, Activity),
    ) -> R<()> {
        if idx == NO_ORDER_POINT {
            return Ok(());
        }
        let (x_obs, x_loads) = (x.1.0 != x.0.0, x.1.1 != x.0.1);
        let (y_obs, y_loads) = (y.1.0 != y.0.0, y.1.1 != y.0.1);
        if (x_obs && (y_obs || y_loads)) || (y_obs && x_loads) || self.parts_meet(ctx, x, y) {
            ctx.order_noted(kind, idx);
        }
        self.effects_apart(ctx, x, y)
    }

    /// Two parts of an expression that the language does not sequence (each given by the
    /// `activity` before and after it, as for `parts_meet`) each made a side effect: where
    /// the two are on the same scalar object the behaviour is undefined (C11 6.5p2), and
    /// that is assumed not to happen, as `unsequenced` assumes it of an assignment's own
    /// store.  In `*(*d)++ = *(*s)++` with `d == s`, and in `a[(*i)++] = a[(*j)++]` with
    /// `i == j`, GCC reads the second pointer (or count) only once it has stored the first,
    /// and reads the element after both stores: no order of whole operands where the two
    /// are one object, and nothing a compiler is held to there.
    ///
    /// The two stores are ones the operators of the expression made (an assignment, an
    /// increment), through lvalues of one scalar type (`one_scalar_object`), of that type's
    /// size and no bit-field, at places not known relative to each other; what is assumed
    /// is that the two are not at the same address, a condition for defined behaviour like
    /// any other.  Two that only share bytes are not one scalar object: they are left to
    /// the orders (`parts_meet`).
    ///
    /// Only with no sequence point between the earlier of the two and now, the end of the
    /// second part (`Access::sp`): a store that a comma operator, `&&`, `||` or `?:` ends,
    /// and every store a called function makes (a call's body is indeterminately sequenced
    /// with the rest of the expression, C11 6.5.2.2p10, and a sequence point follows it),
    /// may be sequenced with the other part, and then nothing is undefined.  That leaves
    /// out some pairs that are unsequenced too (`((*p)++, x) + (*q)++`), of which nothing
    /// is assumed.  Nor of a store made on one way of a merged region only (`guard`), nor
    /// in a Rust function, which evaluates in one order.
    fn effects_apart(&mut self, ctx: &mut Ctx, x: (Activity, Activity), y: (Activity, Activity)) -> R<()> {
        let from = x.0.4.min(y.0.4);
        if x.0.4 == x.1.4 || y.0.4 == y.1.4 || !self.c_orders() {
            return Ok(());
        }
        let sp = self.seq_points;
        let p = self.prog();
        let effect = |a: &&Access| {
            a.store
                && a.sp == sp
                && a.guard.is_none()
                && !a.via.bits
                && p.is_scalar(a.refty)
                && p.size_of(a.refty) == Some(a.size)
        };
        let within = |a: &Access, (lo, hi): (Activity, Activity)| a.seq > lo.4 && a.seq <= hi.4;
        let made: Vec<&Access> = (self.accesses.iter().rev())
            .take_while(|a| a.seq > from)
            .filter(effect)
            .collect();
        let mut apart = Vec::new();
        for a in made.iter().filter(|a| within(a, x)) {
            for b in made.iter().filter(|b| within(b, y)) {
                if one_scalar_object(p, a.refty, b.refty) && !apart.contains(&(a.addr, b.addr)) {
                    apart.push((a.addr, b.addr));
                }
            }
        }
        for (a, b) in apart {
            // (Where the two are known to lie relative to each other, there is nothing to
            // assume: one lvalue stored twice, `i++ + i++`, is held to the orders.)
            if ctx.tm.const_diff(a, b).is_none() {
                let ne = ctx.tm.ne(a, b);
                ctx.assume(ne)?;
            }
        }
        Ok(())
    }

    /// One of two parts of an expression that the language does not sequence (each given by
    /// the `activity` before and after it) stored where the other read or stored: a side
    /// effect and an access of bytes that may be the same.  The store of `p->n++` may affect
    /// a load in the other operand: for `(*size)++ >= *limit` and for `code[p->n++] = *re`
    /// GCC loads after it has stored the count, clang before.  Nothing sequences the two
    /// (C11 6.5p2-3, 6.5.16p3: the operands are unsequenced, and the store of an increment
    /// is sequenced after the value it yields only), so either order is the source's, and
    /// both are tried instead of taking the two places to be distinct (`note_order`).  Where
    /// the two are the same scalar object the behaviour is undefined; where they only share
    /// bytes (a `char` read of an `int` being incremented) it is arguably not, and either
    /// order is what holds in both readings.  What is sequenced stays so: the parts are
    /// those of one order point, never two full expressions or the operands of `&&`, `||`,
    /// `?:` and the comma operator.
    ///
    /// Two accesses may share a byte unless they are known to lie apart: at a known distance
    /// from each other, in two different local objects, or one in a local object that no
    /// pointer of unknown target can point into.  A store to world memory that `rw`
    /// does not have (one made otherwise than through an lvalue) may meet any load.
    fn parts_meet(&mut self, ctx: &mut Ctx, x: (Activity, Activity), y: (Activity, Activity)) -> bool {
        let stores = |s: &Self, (from, to): (Activity, Activity)| {
            let lo = s.rw_stores.partition_point(|&i| i < from.3);
            let hi = s.rw_stores.partition_point(|&i| i < to.3);
            lo..hi.max(lo)
        };
        let (xs, ys) = (stores(self, x), stores(self, y));
        for (mine, (from, to), theirs) in [(xs, x, y), (ys, y, x)] {
            // (Stores to world memory made otherwise: more of them than `rw` has.)
            let world = (self.rw_stores[mine.clone()].iter())
                .filter(|&&i| self.rw.get(i).is_some_and(|t| ctx.region(t.0).is_none()))
                .count() as u64;
            if to.2.saturating_sub(from.2) > world && theirs.1.1 != theirs.0.1 {
                return true;
            }
            let n = self.rw.len();
            let theirs = theirs.0.3.min(n)..theirs.1.3.min(n);
            // (Too many pairs to look at, of two functions followed, say: taken to meet,
            // which only has the other order tried where the binary differs.)
            if mine.len().saturating_mul(theirs.len()) > MEET_PAIRS {
                return true;
            }
            for k in mine {
                let Some(&(a, an, _)) = self.rw.get(self.rw_stores[k]) else {
                    continue;
                };
                for j in theirs.clone() {
                    let (b, bn, _) = self.rw[j];
                    if self.may_share(ctx, (a, an), (b, bn)) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Whether `an` bytes at `a` and `bn` bytes at `b` may have a byte in common, as far as
    /// is known without asking the prover (see `parts_meet`).
    fn may_share(&self, ctx: &mut Ctx, (a, an): (T, u32), (b, bn): (T, u32)) -> bool {
        if an == 0 || bn == 0 {
            return false;
        }
        if let Some(d) = ctx.tm.const_diff(a, b) {
            let d = d as u32;
            return d < bn || d.wrapping_neg() < an;
        }
        match (ctx.region(a), ctx.region(b)) {
            (Some(x), Some(y)) => x == y,
            (Some(r), None) | (None, Some(r)) => self.mem.exposed.iter().any(|e| e.base == r),
            (None, None) => true,
        }
    }

    /// Evaluates `e` now; its next evaluation yields the value without doing anything.
    fn eval_ahead(&mut self, ctx: &mut Ctx, e: &Expr) -> R<()> {
        let v = self.eval(ctx, e)?;
        self.pre.push((e as *const Expr, v));
        Ok(())
    }

    pub fn eval(&mut self, ctx: &mut Ctx, e: &Expr) -> R<T> {
        // (An expression is evaluated from inside the one it is an operand of, and the
        // body of a function that is followed from inside the call: as deep as the source
        // nests them.)
        crate::stack::check("evaluating the expressions and following the calls of the source, one inside the other");
        if !crate::workprof::enabled() {
            return self.eval_inner(ctx, e);
        }
        let pushed = crate::workprof::enter_unique("c-eval", ctx.tm.len() as u64, ctx.prover.counters().3);
        let r = self.eval_inner(ctx, e);
        if pushed {
            ctx.prof_exit();
        }
        r
    }

    fn eval_inner(&mut self, ctx: &mut Ctx, e: &Expr) -> R<T> {
        let want = self.want.take();
        if !self.pre.is_empty()
            && let Some(i) = self.pre.iter().position(|x| std::ptr::eq(x.0, e))
        {
            return Ok(self.pre.swap_remove(i).1);
        }
        let p = self.prog();
        let w = p.bits(e.ty);
        match &e.kind {
            EK::Const(v) => Ok(ctx.tm.konst(w, *v)),
            EK::EntryReg(r) => {
                // (In a function that was called, where the variable still holds what it
                // held when the function under verification was entered.)
                if let Some(inputs) = &self.register_inputs
                    && (self.frames.len() == 1 || self.registers_held)
                {
                    Ok(inputs[usize::from(*r - 4)])
                } else {
                    self.unsupported("file-scope register outside the entry function", e)
                }
            }
            EK::FConst(f) => Ok(ctx.tm.konst(
                w,
                if w == 32 {
                    (*f as f32).to_bits() as u64
                } else {
                    f.to_bits()
                },
            )),
            EK::Str(_)
            | EK::Local(_)
            | EK::Global(_)
            | EK::Func(_)
            | EK::Deref(_)
            | EK::Member(..)
            | EK::BitField(..)
            | EK::Compound { .. }
            | EK::Bits(..) => self.unsupported("unexpected lvalue", e),
            // (Only in the initializer of a static object, never in code: see `SymRef::Label`.)
            EK::LabelAddr(_) => self.unsupported("computed goto (address of a label) is not modelled", e),
            EK::Addr(lv) => {
                let n = self.deref_roots.len();
                self.access_root = None;
                let r = self.borrowed_place(ctx, lv, e.ty);
                self.deref_roots.truncate(n);
                // The address of a member of `*p` past its first lies above `p` (as in
                // `pointer`, see `forward`): `&p->m` is not null.
                if let (Ok((a, _)), Some((x, root))) = (&r, self.access_root.take())
                    && *a == x
                    && ctx.region(root).is_none()
                    && ctx.tm.as_const(root).is_none()
                    && ctx.tm.const_diff(*a, root).is_some_and(|d| (1..1 << 31).contains(&d))
                {
                    self.note_forward(root, *a);
                }
                Ok(r?.0)
            }
            EK::Load(lv) => {
                self.not_atomic(lv)?;
                if let EK::BitField(b, _, bit, bw) = &lv.kind {
                    let (addr, bounds) = self.lvalue(ctx, b)?;
                    if p.is_volatile(lv.ty)
                        && let Some(c) = self.vbf_container(ctx, lv, b, addr)?
                    {
                        return Ok(self.vbf_read(ctx, c, *bw, e.ty));
                    }
                    let addr = self.note_bits(ctx, lv, addr, false)?;
                    return self.bf_read(ctx, addr, bounds, *bit, *bw, e.ty);
                }
                // Finding where to read may store as a side effect (`a[i++]`), which
                // nothing sequences before the read: see `read_first`.
                let (seq0, t0, stores0) = (self.access_seq, self.activity(), self.rw_stores.len());
                let watch = ctx.order & crate::sym::ORDER_STORES != 0 && self.c_orders();
                if self.finding == 0 {
                    self.before.clear();
                }
                self.finding += watch as u32;
                let found = self.lvalue(ctx, lv);
                self.finding -= watch as u32;
                let (addr, bounds) = found?;
                if self.observable(ctx, lv, addr) {
                    return self.volatile_read(ctx, lv, addr);
                }
                self.note_rt_volatile(lv, false);
                match p.ty(e.ty) {
                    Type::Record(_) => Ok(addr),
                    _ => {
                        self.note_lvalue(ctx, lv, addr, false)?;
                        if self.rw_stores.len() > stores0 && self.read_first(ctx, (seq0, t0), e, addr)? {
                            return self.load_first(ctx, t0, addr, e.ty, bounds);
                        }
                        self.load(ctx, addr, e.ty, bounds)
                    }
                }
            }
            EK::Cast(x) => {
                let v = self.eval(ctx, x)?;
                if e.ty == VOID {
                    return Ok(v);
                }
                // A structure passed to a function defined in another translation unit: the two
                // units' declarations of the type must be compatible (C11 6.2.7), so it is the
                // same object representation.
                if matches!(p.ty(e.ty), Type::Record(_))
                    && matches!(p.ty(x.ty), Type::Record(_))
                    && p.size_of(e.ty).is_some()
                    && p.size_of(e.ty) == p.size_of(x.ty)
                {
                    return Ok(v);
                }
                if p.is_vector(e.ty) || p.is_vector(x.ty) {
                    return self.unsupported("cast between a vector and another type", e);
                }
                if !p.is_scalar(e.ty) || !p.is_scalar(x.ty) {
                    return self.unsupported("cast of a non-scalar value", e);
                }
                if p.is_float(e.ty) || p.is_float(x.ty) {
                    return self.float_cast(ctx, e, x, v);
                }
                if e.ty == BOOL {
                    let nz = if self.in_placeless(ctx, v) {
                        ctx.tm.tru()
                    } else {
                        self.not_null(ctx, v);
                        ctx.tm.nonzero(v)
                    };
                    return Ok(ctx.tm.zext(nz, 8));
                }
                Ok(ctx.tm.resize(v, w, p.is_signed(x.ty)))
            }
            EK::Neg(x) => {
                let v = self.eval(ctx, x)?;
                if p.is_float(e.ty) {
                    return Ok(crate::fp::fneg(&mut ctx.tm, v));
                }
                if p.is_signed(e.ty) {
                    let min = ctx.tm.konst(w, 1u64 << (w - 1));
                    let ok = ctx.tm.ne(v, min);
                    self.no_overflow(ctx, ok)?;
                }
                Ok(ctx.tm.neg(v))
            }
            EK::BitNot(x) => {
                let v = self.eval(ctx, x)?;
                Ok(ctx.tm.not(v))
            }
            EK::LogNot(x) => {
                self.want = want.map(|w| !w);
                let v = self.eval(ctx, x)?;
                let nz = self.truth(ctx, v, x.ty);
                let z = ctx.tm.not(nz);
                Ok(self.bool_to_int(ctx, z))
            }
            EK::Bin(op, a, b) => {
                let site = self.contraction(e);
                // The evaluations of the two operands may interleave, being unsequenced
                // (C11 6.5p3), as long as each keeps its own order.  GCC makes one such
                // order, at every level: of `x + (a, b)` it evaluates `a`, then `x`, then
                // `b` (`(a, x + b)`), where clang evaluates one operand after the other.
                // So what a comma operator in an operand sequences before the operand's
                // value is evaluated first, in the order the comma gives it, and then the
                // operands in either order: one more order of the source's, tried as the
                // others are.  (Not of a Rust function, see `c_orders`.)
                let mut early = Vec::new();
                let comma = comma_prefix(a, &mut early).or(comma_prefix(b, &mut early));
                let comma = comma.filter(|_| self.c_orders());
                let s0 = self.activity();
                let early_at = comma.map(|c| ctx.order_point(crate::sym::ORDER_SPLIT, c as *const Expr as usize));
                if let Some((true, _)) = early_at {
                    for x in &early {
                        self.eval_ahead(ctx, x)?;
                    }
                }
                let t0 = self.activity();
                let kind = crate::sym::ORDER_OPERANDS;
                let (other, at) = self.order_point(ctx, kind, e as *const Expr as usize);
                let first = self.events.len();
                let split;
                let mid;
                let ((va, pa), (vb, pb)) = if other {
                    let vb = self.eval_operand(ctx, b)?;
                    split = self.events.len();
                    mid = self.activity();
                    let va = self.eval_operand(ctx, a)?;
                    self.note_order(ctx, (kind, at), t0, mid)?;
                    (va, vb)
                } else {
                    let va = self.eval_operand(ctx, a)?;
                    split = self.events.len();
                    mid = self.activity();
                    let vb = self.eval_operand(ctx, b)?;
                    self.note_order(ctx, (kind, at), t0, mid)?;
                    (va, vb)
                };
                if let Some((ahead, at)) = early_at {
                    // (What was evaluated first and the rest; or, with nothing evaluated
                    // first, the two operands, one of which has it.)
                    let now = self.activity();
                    let (x, y) = if ahead {
                        ((s0, t0), (t0, now))
                    } else {
                        ((t0, mid), (mid, now))
                    };
                    self.note_parts(ctx, (crate::sym::ORDER_SPLIT, at), x, y)?;
                }
                if split == first + 1
                    && self.events.len() == split + 1
                    && let Some(p) = ctx.order_trail.get_mut(at)
                {
                    p.call_pair = Some(first);
                }
                if let Some(site) = site
                    && let Some(v) = self.contract(ctx, *op, site, (va, pa), (vb, pb))
                {
                    return Ok(v);
                }
                if p.is_float(a.ty) || p.is_float(b.ty) {
                    if a.ty != b.ty && p.bits(a.ty) != p.bits(b.ty) {
                        return self.unsupported("floating-point operands of different types", e);
                    }
                    return self.float_binop(ctx, e, *op, va, vb);
                }
                if matches!(op, BinOp::Eq | BinOp::Ne) && p.is_ptr(a.ty) {
                    self.distinct_objects(ctx, va, vb)?;
                    self.distinct_objects(ctx, vb, va)?;
                }
                if matches!(op, BinOp::Eq | BinOp::Ne) && (!ctx.placeless.is_empty() || self.env.link.is_some()) {
                    // The address of an object or function the image gives no address is
                    // not null (`not_null`).
                    for (x, y) in [(va, vb), (vb, va)] {
                        if ctx.tm.as_const(y) == Some(0) && self.in_placeless(ctx, x) {
                            return Ok(ctx.tm.konst(32, matches!(op, BinOp::Ne) as u64));
                        }
                    }
                    // Nor is the address of a byte of one object that of a byte of another,
                    // and where two objects are is otherwise the implementation's choice.
                    match self.by_layout(ctx, va, vb) {
                        Some(Layout::Apart) => return Ok(ctx.tm.konst(32, matches!(op, BinOp::Ne) as u64)),
                        Some(Layout::Open(what)) => {
                            let (eq, ne) = (ctx.tm.eq(va, vb), ctx.tm.ne(va, vb));
                            if !ctx.layout_open.iter().any(|o| o.0 == eq) {
                                ctx.layout_open.push((eq, ne, what));
                            }
                        }
                        // The machine code is run with the object as cverif placed it, and
                        // takes the paths of that placement only: what it does where the
                        // link has the two addresses equal is not compared with anything,
                        // so nothing is proved of a function that asks.
                        Some(Layout::Link(what)) => {
                            return Err(Stop::Unsupported(format!(
                                "depends on {what}: an object file is verified as placed, not for both"
                            )));
                        }
                        None => {}
                    }
                    self.not_null(ctx, va);
                    self.not_null(ctx, vb);
                }
                if matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le) && p.is_ptr(a.ty) && p.is_ptr(b.ty) {
                    self.forward_compared(ctx, va, vb);
                    self.forward_compared(ctx, vb, va);
                }
                self.binop(ctx, *op, va, vb, p.is_signed(a.ty))
            }
            EK::PtrAdd(..) => Ok(self.pointer(ctx, e, true, false)?.0),
            EK::PtrDiff(a, b, es) => {
                // (In either order where one of the two does something, as `EK::PtrAdd`.)
                let t0 = self.activity();
                let open = ((effectful(p, a) || effectful(p, b)) && self.c_orders())
                    .then(|| ctx.order_point(crate::sym::ORDER_OPERANDS, e as *const Expr as usize));
                if let Some((true, _)) = open {
                    self.eval_ahead(ctx, b)?;
                }
                let t1 = self.activity();
                let va = self.eval(ctx, a)?;
                let t1 = if let Some((true, _)) = open {
                    t1
                } else {
                    self.activity()
                };
                let vb = self.eval(ctx, b)?;
                if let Some((_, at)) = open {
                    self.note_order(ctx, (crate::sym::ORDER_OPERANDS, at), t0, t1)?;
                }
                let d = ctx.tm.sub(va, vb);
                // Both point into one array object or one past its end (C11 6.5.6p9), which
                // does not wrap around the end of the address space (see `no_wrap`), and no
                // object is larger than PTRDIFF_MAX bytes (as for `p + n`, see `pointer`; of
                // two pointers to bytes the standard says it itself: a difference that
                // `ptrdiff_t` does not hold is undefined).  So the distance between the two
                // in bytes is `d` read with its sign: `va` is the higher address exactly
                // where `d` is not negative.  Without it `(a + i) - (a + j)` is not `i - j`
                // for an `a + i` and an `a + j` more than 2 GiB apart, which clang returns:
                // what is computed below is the difference of the subscripts only where the
                // 32 bits of `d` are the distance.  A condition for defined behaviour, like
                // those of `p + n`, used where the path condition does not settle a question.
                if ctx.region(va).is_none() && ctx.region(vb).is_none() {
                    let zero = ctx.tm.konst(32, 0);
                    let above = ctx.tm.ule(vb, va);
                    let positive = ctx.tm.sle(zero, d);
                    let ok = ctx.tm.eq(above, positive);
                    if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                        ctx.ub.push(ok);
                    }
                }
                // Pointers into the same array differ by a multiple of the element size, so the
                // division is exact: shift out the power of two, multiply by the inverse of the odd part.
                let tz = es.trailing_zeros();
                let odd = es >> tz;
                if tz > 0 {
                    let low = ctx.tm.extract(d, 0, tz as u8);
                    let z = ctx.tm.konst(tz as u8, 0);
                    let ok = ctx.tm.eq(low, z);
                    ctx.assume(ok)?;
                }
                let q = ctx.tm.ashr_c(d, tz);
                if odd == 1 {
                    return Ok(q);
                }
                let mut inv = 1u32;
                for _ in 0..5 {
                    inv = inv.wrapping_mul(2u32.wrapping_sub(odd.wrapping_mul(inv)));
                }
                let r = ctx.tm.scale(q, inv as u64);
                // r * odd == q modulo 2^32; the signed difference is a multiple of the element
                // size exactly when that product does not wrap, i.e. when r is a small quotient.
                let hi = ctx.tm.konst(32, (i32::MAX / odd as i32) as u32 as u64);
                let lo = ctx.tm.konst(32, (i32::MIN / odd as i32) as u32 as u64);
                let a = ctx.tm.sle(r, hi);
                let b = ctx.tm.sle(lo, r);
                let ok = ctx.tm.and(a, b);
                ctx.assume(ok)?;
                // Equivalently, the truncating division is exact.  Stated as well because a
                // compiler may divide instead of multiplying by the inverse.
                let k = ctx.tm.konst(32, odd as u64);
                let dv = ctx.tm.sdiv(q, k);
                let same = ctx.tm.eq(dv, r);
                ctx.assume(same)?;
                if tz > 0 {
                    // ... or divide the whole difference by the element size.
                    let k = ctx.tm.konst(32, *es as u64);
                    let dv = ctx.tm.sdiv(d, k);
                    let same = ctx.tm.eq(dv, r);
                    ctx.assume(same)?;
                }
                Ok(r)
            }
            EK::LogAnd(a, b) | EK::LogOr(a, b) if self.resumed_operand(b) => {
                // The operation of a resumed activation, whose call is in the right operand
                // (see `resumable`): the left one was evaluated before the call was made, and
                // decided that the right one is, so the value is the right one's.  (Evaluated
                // again, it could read what the callee changed since.)
                let vb = self.eval(ctx, b)?;
                let nz = self.truth(ctx, vb, b.ty);
                Ok(self.bool_to_int(ctx, nz))
            }
            EK::LogAnd(a, b) | EK::LogOr(a, b) => {
                let is_and = matches!(e.kind, EK::LogAnd(..));
                // (Wanted true, an `&&` wants both operands true; wanted false, an `||` wants
                // both false. When either operand can give the wanted outcome, try the
                // right operand first while steering to a goal. A later test may need the
                // left operand's condition to hold, as when scanning up to '%' or NUL.)
                let both = want == Some(is_and);
                let reaching = self.steer.as_ref().is_some_and(|st| st.next < st.goals.len());
                let left = want.filter(|_| both || reaching).map(|_| is_and);
                self.want = left;
                let va = self.eval(ctx, a)?;
                self.seq_points += 1;
                let nz = self.truth(ctx, va, a.ty);
                if ctx.merge && mergeable(b) {
                    // The right operand is evaluated where the left one does not decide.
                    let go = if is_and { nz } else { ctx.tm.not(nz) };
                    let skip = ctx.tm.konst(1, !is_and as u64);
                    let mut arm = |s: &mut Self, ctx: &mut Ctx, taken: bool| -> R<ArmEnd> {
                        if !taken {
                            return Ok(ArmEnd::Val(skip));
                        }
                        let vb = s.eval(ctx, b)?;
                        Ok(ArmEnd::Val(s.truth(ctx, vb, b.ty)))
                    };
                    if let Some(ArmEnd::Val(r)) = self.merge_arms(ctx, go, &mut arm)? {
                        return Ok(self.bool_to_int(ctx, r));
                    }
                }
                ctx.fork_kind = if self.frames.len() > 1 {
                    6
                } else {
                    crate::sym::SRC_LOGICAL
                };
                if !ctx.merge && mergeable(b) {
                    ctx.fork_why = Some(MERGEABLE);
                }
                ctx.steer = left;
                let p0 = ctx.pos;
                let known = ctx.pc.len();
                let go_on = ctx.branch(nz)?;
                self.note_lit(ctx, nz, go_on, ctx.pc.len() > known);
                if let Some(st) = &mut self.steer {
                    // (either operand would do: the decision is open)
                    let open = want.is_some() && !both && st.next < st.goals.len();
                    let b = self.at.last().map_or(0, |a| a.0);
                    st.note_open(open, p0, ctx.pos, b);
                }
                if go_on != is_and {
                    return Ok(ctx.tm.konst(32, !is_and as u64));
                }
                self.want = want;
                let vb = self.eval(ctx, b)?;
                let nz = self.truth(ctx, vb, b.ty);
                Ok(self.bool_to_int(ctx, nz))
            }
            EK::Cond(c, a, b) => {
                let vc = self.eval(ctx, c)?;
                self.seq_points += 1;
                let nz = self.truth(ctx, vc, c.ty);
                if ctx.merge && mergeable(a) && mergeable(b) && p.is_scalar(e.ty) {
                    let mut arm = |s: &mut Self, ctx: &mut Ctx, taken: bool| -> R<ArmEnd> {
                        Ok(ArmEnd::Val(s.eval(ctx, if taken { a } else { b })?))
                    };
                    if let Some(ArmEnd::Val(r)) = self.merge_arms(ctx, nz, &mut arm)? {
                        return Ok(r);
                    }
                }
                ctx.fork_kind = if self.frames.len() > 1 { 6 } else { 2 };
                if !ctx.merge && mergeable(a) && mergeable(b) && p.is_scalar(e.ty) {
                    ctx.fork_why = Some(MERGEABLE);
                }
                let known = ctx.pc.len();
                let taken = ctx.branch(nz)?;
                self.note_lit(ctx, nz, taken, ctx.pc.len() > known);
                if taken { self.eval(ctx, a) } else { self.eval(ctx, b) }
            }
            EK::Comma(a, b) => {
                self.eval(ctx, a)?;
                self.seq_points += 1;
                self.eval(ctx, b)
            }
            EK::Assign(lv, rv) => {
                self.not_atomic(lv)?;
                let seq0 = self.access_seq;
                // Which object is assigned to and what is assigned are found in either
                // order (C11 6.5.16p3).
                let t0 = self.activity();
                let whole = match &lv.kind {
                    EK::BitField(b, ..) => &**b,
                    _ => &**lv,
                };
                let point = (
                    crate::sym::ORDER_ASSIGN,
                    self.order_point(ctx, crate::sym::ORDER_ASSIGN, e as *const Expr as usize),
                );
                // A read through a pointer on the right and a call on the left: the call may
                // come between finding where to read and reading (see `split_read`).
                let split = split_read(p, whole, rv).map(|rlv| {
                    let (other, at) = self.order_point(ctx, crate::sym::ORDER_SPLIT, e as *const Expr as usize);
                    (rlv, other, at)
                });
                if let Some((rlv, true, at)) = split {
                    // (As `EK::Load` reads, and as below the store is made, with the left
                    // side found in between.)
                    let (raddr, rbounds) = self.lvalue(ctx, rlv)?;
                    let t1 = self.activity();
                    let (addr, bounds) = self.lvalue(ctx, whole)?;
                    self.note_order(ctx, (crate::sym::ORDER_SPLIT, at), t0, t1)?;
                    let v = if self.observable(ctx, rlv, raddr) {
                        self.volatile_read(ctx, rlv, raddr)?
                    } else {
                        self.note_rt_volatile(rlv, false);
                        self.note_lvalue(ctx, rlv, raddr, false)?;
                        self.load(ctx, raddr, rv.ty, rbounds)?
                    };
                    if self.observable(ctx, lv, addr) {
                        self.volatile_write(ctx, lv, addr, v)?;
                        return Ok(v);
                    }
                    self.note_rt_volatile(lv, true);
                    self.note_rt_write(lv);
                    let again = self.unsequenced(ctx, (seq0, t0), e, addr, lv.ty)?;
                    self.note_lvalue(ctx, lv, addr, true)?;
                    self.store(ctx, addr, lv.ty, bounds, v)?;
                    self.stores_again(ctx, again);
                    return Ok(v);
                }
                // Keep the destination's pointer arithmetic with its
                // address even if evaluating the source walks another pointer.
                let first = if point.1.0 {
                    Some((self.lvalue(ctx, whole)?, self.access_root.take()))
                } else {
                    None
                };
                let t1 = self.activity();
                let v = self.eval(ctx, rv)?;
                // A direct record load evaluates to its address. The copy
                // below is the access and bypasses scalar load and store.
                let read_root = if matches!(rv.kind, EK::Load(_)) && matches!(p.ty(rv.ty), Type::Record(_)) {
                    self.take_access_root(v)
                } else {
                    None
                };
                let t1 = if first.is_some() { t1 } else { self.activity() };
                let place = |s: &mut Self, ctx: &mut Ctx| -> R<(T, Bounds)> {
                    let r = match first {
                        Some((r, root)) => {
                            s.access_root = root;
                            r
                        }
                        None => s.lvalue(ctx, whole)?,
                    };
                    s.note_order(ctx, (point.0, point.1.1), t0, t1)?;
                    if let Some((_, _, at)) = split {
                        s.note_order(ctx, (crate::sym::ORDER_SPLIT, at), t0, t1)?;
                    }
                    Ok(r)
                };
                if let EK::BitField(b, _, bit, bw) = &lv.kind {
                    let (addr, bounds) = place(self, ctx)?;
                    if p.is_volatile(lv.ty)
                        && let Some(c) = self.vbf_container(ctx, lv, b, addr)?
                    {
                        return Ok(self.vbf_write(ctx, c, *bw, e.ty, v));
                    }
                    let addr = self.note_bits(ctx, lv, addr, true)?;
                    return self.bf_write(ctx, addr, bounds, *bit, *bw, e.ty, v);
                }
                let (addr, bounds) = place(self, ctx)?;
                if self.observable(ctx, lv, addr) {
                    self.volatile_write(ctx, lv, addr, v)?;
                    return Ok(v);
                }
                self.note_rt_volatile(lv, true);
                self.note_rt_write(lv);
                if let Type::Record(_) = p.ty(lv.ty) {
                    let size = p.size_of(lv.ty).unwrap_or(0);
                    // Rust evaluates the entire RHS value before writing.
                    // `copy_bytes` takes that snapshot, including where
                    // the source and destination overlap by only a limb.
                    let write_root = self.take_access_root(addr);
                    if !self.rust_body() {
                        self.same_object(ctx, v, size, read_root)?;
                        self.same_object(ctx, addr, size, write_root)?;
                        no_partial_overlap(ctx, addr, v, size);
                    }
                    self.deref_nonnull(ctx)?;
                    // Both accesses are to whole records. A pointer returned
                    // by a callee can designate a member of an exposed local,
                    // but the copy cannot straddle the local's boundary.
                    // Use the record addresses as roots so the type claims
                    // made on dereference can exclude unrelated locals.
                    // Unlike memcpy, an assignment stores through a typed lvalue, and reads
                    // the structure assigned through one.
                    let from = Via {
                        at: Some(v),
                        span: Some((0, size)),
                        ..Via::default()
                    };
                    if !self.rust_body() {
                        self.note_via(ctx, (v, size), (lv.ty, Some(0), None), lv.ty, (false, from))?;
                    }
                    self.note_lvalue(ctx, lv, addr, true)?;
                    let stored = self.noted.take();
                    if size != 0 {
                        self.whole_object_access(ctx, addr, size, (lv.ty, stored.as_ref()), Some(addr))?;
                        // (The structure read: one of the same type at `v`.)
                        let read = stored.map(|x| Access {
                            addr: v,
                            store: false,
                            off: Some(0),
                            union: None,
                            via: Via {
                                at: Some(v),
                                ..Via::default()
                            },
                            base: lv.ty,
                            ..x
                        });
                        self.whole_object_access(ctx, v, size, (lv.ty, read.as_ref()), Some(v))?;
                    }
                    self.copy_bytes(ctx, addr, v, size);
                    return Ok(addr);
                }
                let again = self.unsequenced(ctx, (seq0, t0), e, addr, lv.ty)?;
                self.note_lvalue(ctx, lv, addr, true)?;
                self.store(ctx, addr, lv.ty, bounds, v)?;
                self.stores_again(ctx, again);
                Ok(v)
            }
            EK::AssignOp(lv, newv, post) => {
                self.not_atomic(lv)?;
                if let EK::BitField(b, _, bit, bw) = &lv.kind {
                    let (addr, bounds) = self.lvalue(ctx, b)?;
                    if p.is_volatile(lv.ty)
                        && let Some(c) = self.vbf_container(ctx, lv, b, addr)?
                    {
                        // A read for the value, then the read and write of the store: an
                        // increment is two reads and a write (AAPCS).
                        let old = self.vbf_read(ctx, c, *bw, e.ty);
                        self.prev.push(old);
                        let nv = self.eval(ctx, newv);
                        self.prev.pop();
                        let nv = self.vbf_write(ctx, c, *bw, e.ty, nv?);
                        return Ok(if *post { old } else { nv });
                    }
                    self.note_rt_volatile(lv, false);
                    let addr = self.note_bits(ctx, lv, addr, true)?;
                    // The value of the bit-field is read and `b` is evaluated in either
                    // order, as for any other `a op= b` (below): in `d->f += (*n)++` GCC
                    // and clang store the count before they read the field.  (Where
                    // finding the field does something itself, it is found first only.)
                    let t0 = self.activity();
                    let (ahead, at) = self.order_point(ctx, crate::sym::ORDER_COMPOUND, e as *const Expr as usize);
                    if ahead {
                        let mut others = Vec::new();
                        if !beside_prev(newv, &mut others) {
                            others.clear();
                        }
                        for o in &others {
                            self.eval_ahead(ctx, o)?;
                        }
                    }
                    let t1 = self.activity();
                    let old = self.bf_read(ctx, addr, bounds, *bit, *bw, e.ty)?;
                    let t2 = self.activity();
                    self.prev.push(old);
                    let nv = self.eval(ctx, newv);
                    self.prev.pop();
                    let nv = nv?;
                    self.note_order(ctx, (crate::sym::ORDER_COMPOUND, at), t0, if ahead { t1 } else { t2 })?;
                    let nv = self.bf_write(ctx, addr, bounds, *bit, *bw, e.ty, nv)?;
                    return Ok(if *post { old } else { nv });
                }
                let seq0 = self.access_seq;
                // Where finding the object `a` of `a op= b` does something itself
                // (`t[p->n++] += *q`), `b` is evaluated after that or before it (C11 6.5.16p3:
                // the operands are unsequenced): GCC finds `a` first, clang evaluates `b` first.
                let mut others = Vec::new();
                let effect = effectful(p, lv) && self.c_orders();
                if effect && !beside_prev(newv, &mut others) {
                    others.clear();
                }
                let f0 = self.activity();
                let finding = (!others.is_empty())
                    .then(|| ctx.order_point(crate::sym::ORDER_COMPOUND, &**lv as *const Expr as usize));
                if let Some((true, _)) = finding {
                    for o in &others {
                        self.eval_ahead(ctx, o)?;
                    }
                }
                let f1 = self.activity();
                let (addr, bounds) = self.lvalue(ctx, lv)?;
                let f2 = self.activity();
                if let Some((true, at)) = finding {
                    self.note_parts(ctx, (crate::sym::ORDER_COMPOUND, at), (f0, f1), (f1, f2))?;
                }
                let vol = self.observable(ctx, lv, addr);
                if !vol {
                    self.note_rt_volatile(lv, false);
                    self.note_rt_volatile(lv, true);
                }
                self.note_rt_write(lv);
                // In `a op= b` the value of `a` is read and `b` is evaluated in either order.
                let t0 = self.activity();
                let (ahead, at) = self.order_point(ctx, crate::sym::ORDER_COMPOUND, e as *const Expr as usize);
                if ahead {
                    if !effect && !beside_prev(newv, &mut others) {
                        others.clear();
                    }
                    for o in &others {
                        self.eval_ahead(ctx, o)?;
                    }
                }
                let t1 = self.activity();
                let old = if vol {
                    self.volatile_read(ctx, lv, addr)?
                } else {
                    self.note_lvalue(ctx, lv, addr, false)?;
                    self.load(ctx, addr, lv.ty, bounds)?
                };
                let t2 = self.activity();
                self.prev.push(old);
                let nv = self.eval(ctx, newv);
                self.prev.pop();
                let nv = nv?;
                self.note_order(ctx, (crate::sym::ORDER_COMPOUND, at), t0, if ahead { t1 } else { t2 })?;
                if let Some((false, at)) = finding {
                    // (`b` was evaluated ahead of the read, or with the new value.)
                    let b = if ahead { (t0, t1) } else { (t2, self.activity()) };
                    self.note_parts(ctx, (crate::sym::ORDER_COMPOUND, at), (f1, f2), b)?;
                }
                if vol {
                    self.volatile_write(ctx, lv, addr, nv)?;
                } else {
                    let again = self.unsequenced(ctx, (seq0, f0), e, addr, lv.ty)?;
                    self.note_lvalue(ctx, lv, addr, true)?;
                    self.store(ctx, addr, lv.ty, bounds, nv)?;
                    self.stores_again(ctx, again);
                }
                Ok(if *post { old } else { nv })
            }
            EK::Prev => Ok(*self.prev.last().expect("EK::Prev outside AssignOp")),
            EK::Call(callee, args) => {
                // The callee runs after its arguments are evaluated, and nothing in the
                // calling expression is interleaved with it.
                let r = self.call(ctx, e, callee, args);
                self.seq_points += 1;
                r
            }
            EK::Asm(a) => {
                self.inline_asm(ctx, a, e)?;
                Ok(ctx.tm.konst(32, 0))
            }
            EK::VaStart(ap) => {
                let (a, _) = self.lvalue(ctx, ap)?;
                let Some(base) = self.frames.last().and_then(|f| f.va) else {
                    return self.unsupported("va_start outside a variadic function", e);
                };
                ctx.mem_write(&mut self.mem, a, 4, base);
                Ok(ctx.tm.konst(32, 0))
            }
            EK::VaArg(ap) => {
                // AAPCS ("Additional Types", "Parameter Passing"): the va_list points into
                // the argument word sequence; an argument whose type needs 8-byte alignment
                // starts at an even word, and every argument takes a whole number of words.
                let (a, _) = self.lvalue(ctx, ap)?;
                let cur = self.read(ctx, a, 4);
                let record = matches!(p.ty(e.ty), Type::Record(_));
                let size = p.size_of(e.ty).unwrap_or(4);
                if size == 0 {
                    return self.unsupported("va_arg of an empty structure", e);
                }
                let wide = p.natural_align_of(e.ty) == 8;
                let slot = size.div_ceil(4) * 4;
                let area = ctx.region(cur).and_then(|b| self.va_areas.get(&b).map(|&v| (b, v)));
                if area.is_none() {
                    // A va_list from the caller points at a word of the argument word sequence
                    // (the registers' save area or the stacked arguments, both on the
                    // word-aligned stack): every value a va_list can be given (by `va_start`,
                    // `va_copy` and `va_arg` itself, which moves it by whole words) is a
                    // multiple of 4, and `va_arg` of any other is undefined (C11 7.16.1).  The
                    // binary's word load of the argument (`ldm r1!, {r6}`) relies on it.
                    let low = ctx.tm.extract(cur, 0, 2);
                    let zero = ctx.tm.konst(2, 0);
                    let ok = ctx.tm.eq(low, zero);
                    ctx.assume(ok)?;
                }
                let at = if let Some((base, (start, words))) = area {
                    let (ts, c) = ctx.tm.linear(cur);
                    if ts.len() != 1 {
                        return self.unsupported("va_list position is not a constant", e);
                    }
                    let mut off = c as u32;
                    if wide && !(start + off / 4).is_multiple_of(2) {
                        off += 4;
                    }
                    if off + slot > 4 * words {
                        return Err(Stop::Truncated("variable arguments beyond the modelled area".into()));
                    }
                    ctx.tm.add_const(base, off as u64)
                } else if wide {
                    // A va_list from the caller: the save area and the stacked arguments are
                    // contiguous and 8-byte aligned, so the AAPCS rounds the pointer itself.
                    let up = ctx.tm.add_const(cur, 7);
                    let mask = ctx.tm.konst(32, 0xffff_fff8);
                    ctx.tm.and(up, mask)
                } else {
                    cur
                };
                let next = ctx.tm.add_const(at, slot as u64);
                // The argument and the va_list object are distinct objects: the compiler may
                // update the va_list before it reads the argument.
                let d1 = ctx.tm.sub(at, a);
                let d2 = ctx.tm.sub(a, at);
                let n4 = ctx.tm.konst(32, 4);
                let nsize = ctx.tm.konst(32, size as u64);
                let after = ctx.tm.ule(n4, d1);
                let before = ctx.tm.ule(nsize, d2);
                let apart = ctx.tm.and(after, before);
                if ctx.tm.as_const(apart).is_none() && !ctx.ub.contains(&apart) {
                    ctx.ub.push(apart);
                }
                if record {
                    // A structure is copied out of the argument words.
                    let t = self.temp(ctx, "va_arg");
                    self.copy(ctx, t, at, size);
                    ctx.mem_write(&mut self.mem, a, 4, next);
                    return Ok(t);
                }
                let raw = self.read(ctx, at, size as u8);
                ctx.mem_write(&mut self.mem, a, 4, next);
                Ok(ctx.tm.trunc(raw, p.bits(e.ty)))
            }
            EK::Alloca(count, es, decl) => {
                let n = self.eval(ctx, count)?;
                let n = ctx.tm.resize(n, 32, false);
                if let Some(d) = decl {
                    // An array has at least one element, and its size is representable.
                    let zero = ctx.tm.konst(32, 0);
                    let some = ctx.tm.ne(n, zero);
                    ctx.assume(some)?;
                    let max = ctx.tm.konst(32, (MAX_DYN / (*es).max(1)) as u64);
                    let fits = ctx.tm.ule(n, max);
                    ctx.assume(fits)?;
                    // Reaching the declaration again ends the life of the previous object.
                    self.kill_vlas(|x| x == *d);
                }
                let bytes = ctx.tm.scale(n, *es as u64);
                let base = self.alloca(ctx, bytes)?;
                // `alloca` memory suits any type; an array's elements are aligned for their
                // size at most.
                let align = match decl {
                    Some(_) => 1u32 << (*es).max(1).trailing_zeros().min(3),
                    None => 8,
                };
                self.obj_aligns.insert(base, align);
                if let Some(d) = decl {
                    self.frames.last_mut().unwrap().vlas.push((*d, base));
                }
                Ok(base)
            }
            EK::VlaLive(live) => {
                self.kill_vlas(|x| !live.contains(&x));
                Ok(ctx.tm.konst(32, 0))
            }
            EK::ScopeEnd(dead) => {
                // The objects' lifetime is over (C11 6.2.4p6: an object without a variable
                // length lives until execution of its block ends in any way), and a pointer to
                // one is indeterminate from then on (6.2.4p2): no later call can use one it
                // was handed, so the objects are no longer among those a callee can reach,
                // and their storage is free for the binary to give to other locals.  Entering
                // the block again begins a new lifetime in the same place, whose value is
                // indeterminate (6.2.4p6) until the block stores one: what the object held is
                // forgotten.
                let frame = self.frames.last().expect("an activation");
                let gone: Vec<T> = dead
                    .iter()
                    .filter_map(|&l| frame.locals.get(l as usize).copied())
                    .collect();
                self.escaped.retain(|e| !gone.contains(e));
                self.ended_locals.extend(gone.iter().copied());
                self.retire(&gone);
                self.mem.exposed.retain(|e| !gone.contains(&e.base));
                for b in &gone {
                    self.mem.private.remove(b);
                }
                Ok(ctx.tm.konst(32, 0))
            }
            EK::RoundEnd(dead) => {
                // The end of a round of the loop body that declares them: the next round
                // begins new lifetimes in the same place, with indeterminate values (C11
                // 6.2.4p6), so what the objects held is forgotten.  They stay among the objects
                // a callee can reach until the loop is left (where a `ScopeEnd` follows), as
                // if their lifetime lasted that long: that only compares more.
                let frame = self.frames.last().expect("an activation");
                let gone: Vec<T> = dead
                    .iter()
                    .filter_map(|&l| frame.locals.get(l as usize).copied())
                    .collect();
                for b in &gone {
                    self.mem.private.remove(b);
                }
                Ok(ctx.tm.konst(32, 0))
            }
            EK::AsmBlock(a) => {
                let mut args = Vec::new();
                if let Some(x) = &a.input {
                    args.push((self.eval(ctx, x)?, false));
                }
                self.pending_masks.clear();
                if a.block && self.frames.len() > 1 {
                    return self.unsupported(
                        "inline assembly compared as a block, in a function inlined into the one under verification",
                        e,
                    );
                }
                let name = format!("asm:{}", a.name);
                let ret = a.output.then_some((32, false));
                let r = if a.memory {
                    // Like a call to an unknown function, as far as memory is concerned.
                    self.event(ctx, &name, args, ret, a.noreturn)
                } else {
                    let k = self.events.len();
                    let ret = ret.map(|(w, signed)| (ctx.event_sym(&format!("ret{k}:{name}"), w), signed));
                    self.events.push(Event {
                        origin: None,
                        name,
                        args,
                        arg_masks: Vec::new(),
                        callbacks: Vec::new(),
                        writes: Vec::new(),
                        epoch: self.mem.epoch,
                        ret,
                        noreturn: false,
                        escaped: Vec::new(),
                        exposed: self.mem.exposed.clone(),
                        asm: Some(false),
                        returns_twice: false,
                        fp: Default::default(),
                        keeps_world: false,
                        can_elide: false,
                        ret_high: None,
                        private_heap: false,
                        kept: Vec::new(),
                        outside: Vec::new(),
                        range: None,
                        copy_member: None,
                        fill: None,
                        library: false,
                        rust_memory: false,
                        builtin: false,
                        ret_at: None,
                        ub_len: ctx.ub.len(),
                        builtins_off: (BuiltinMask::MAX, false),
                        strings: Vec::new(),
                        appends_at: None,
                        appends: None,
                        regs: Vec::new(),
                    });
                    ret.map(|r| r.0)
                };
                if let Some(ev) = self.events.last_mut() {
                    ev.asm = Some(a.memory);
                }
                if a.noreturn {
                    return Err(Stop::Halt);
                }
                Ok(r.unwrap_or_else(|| ctx.tm.konst(32, 0)))
            }
        }
    }

    /// A system instruction (`asm:cpsid i`, `asm:mrs primask`, ...): an event the binary must
    /// perform at the same point, with the same value handed to the system (`args`), ordered
    /// like an access to a volatile object, or with `memory` (the statement clobbers memory)
    /// like a call to an external function.  With `output`, the value the system hands back,
    /// the same unknown on both sides.
    pub(super) fn sys_event(
        &mut self,
        ctx: &mut Ctx,
        name: String,
        args: Vec<(T, bool)>,
        output: bool,
        memory: bool,
    ) -> Option<T> {
        self.pending_masks.clear();
        self.pending_fp = Default::default();
        let ret = output.then_some((32, false));
        let r = if memory {
            // Like a call to an unknown function, as far as memory is concerned.
            self.event(ctx, &name, args, ret, false)
        } else {
            let k = self.events.len();
            let ret = ret.map(|(w, signed)| (ctx.event_sym(&format!("ret{k}:{name}"), w), signed));
            self.events.push(Event {
                origin: None,
                name,
                args,
                arg_masks: Vec::new(),
                callbacks: Vec::new(),
                writes: Vec::new(),
                epoch: self.mem.epoch,
                ret,
                noreturn: false,
                escaped: Vec::new(),
                exposed: self.mem.exposed.clone(),
                asm: Some(false),
                returns_twice: false,
                fp: Default::default(),
                keeps_world: false,
                can_elide: false,
                ret_high: None,
                private_heap: false,
                kept: Vec::new(),
                outside: Vec::new(),
                range: None,
                copy_member: None,
                fill: None,
                library: false,
                rust_memory: false,
                builtin: false,
                ret_at: None,
                ub_len: ctx.ub.len(),
                builtins_off: (BuiltinMask::MAX, false),
                strings: Vec::new(),
                appends_at: None,
                appends: None,
                regs: Vec::new(),
            });
            ret.map(|r| r.0)
        };
        if let Some(ev) = self.events.last_mut() {
            ev.asm = Some(memory);
        }
        r
    }

    /// The condition `v != 0` for a scalar of type `ty`.
    fn truth(&mut self, ctx: &mut Ctx, v: T, ty: TypeId) -> T {
        if self.prog().is_float(ty) {
            crate::fp::nonzero(&mut ctx.tm, v)
        } else {
            // The address of a live object, or of a place in it, is not null.
            if let Some((base, off)) = ctx.private_split(v)
                && let Some(&(size, _)) = self.objs.get(&base)
                && let Some(d) = ctx.tm.as_const(off)
                && d <= if self.dyn_objs.contains_key(&base) {
                    MAX_DYN
                } else {
                    size
                } as u64
            {
                return ctx.tm.tru();
            }
            // So is that of an object or function the image gives no address (`not_null`).
            if self.in_placeless(ctx, v) {
                return ctx.tm.tru();
            }
            self.not_null(ctx, v);
            if self.prog().is_ptr(ty) {
                let zero = ctx.tm.konst(32, 0);
                self.forward_compared(ctx, v, zero);
            }
            ctx.tm.nonzero(v)
        }
    }

    /// A conversion to or from a floating-point type; `v` is the value of `x`.
    fn float_cast(&mut self, ctx: &mut Ctx, e: &Expr, x: &Expr, v: T) -> R<T> {
        use crate::fp;
        let p = self.prog();
        let w = p.bits(e.ty);
        match (p.is_float(x.ty), p.is_float(e.ty)) {
            (true, true) => Ok(fp::convert(&mut ctx.tm, v, w)),
            (false, true) => {
                if !(p.is_integer(x.ty) || x.ty == BOOL) {
                    return self.unsupported("conversion of a pointer to floating point", e);
                }
                // The integer promotions first; long long converts directly.
                let signed = p.is_signed(x.ty);
                let wide = ctx.tm.resize(v, p.bits(x.ty).max(32), signed);
                Ok(fp::from_int(&mut ctx.tm, wide, signed, w))
            }
            (true, false) => {
                if e.ty == BOOL {
                    let nz = fp::nonzero(&mut ctx.tm, v);
                    return Ok(ctx.tm.zext(nz, 8));
                }
                if !p.is_integer(e.ty) {
                    return self.unsupported("conversion of a floating-point value to a pointer", e);
                }
                if self.rust_body() {
                    return Ok(crate::rust::number::float_to_int(&mut ctx.tm, v, p.is_signed(e.ty), w));
                }
                // Undefined unless the truncated value fits the destination type.  Types narrower
                // than int are converted through int, which then holds the value.
                let signed = p.is_signed(e.ty);
                let iw = w.max(32);
                let conv_signed = signed || w < 32;
                let ok = fp::to_int_defined(&mut ctx.tm, v, signed, w);
                ctx.assume(ok)?;
                let r = fp::to_int(&mut ctx.tm, v, conv_signed, iw);
                let t = ctx.tm.trunc(r, w);
                if w < iw {
                    // The value fits the narrow type, so the int holds exactly that value.
                    let back = ctx.tm.resize(t, iw, signed);
                    let fits = ctx.tm.eq(back, r);
                    ctx.assume(fits)?;
                }
                Ok(t)
            }
            (false, false) => unreachable!(),
        }
    }

    /// Whether the function being executed is in a unit whose build may contract
    /// floating-point expressions, and how: the unit's mode (never `Off`), and whether
    /// nothing records it (it is then a guess, see `verify::verify_function`).
    fn contract_mode(&self) -> Option<(crate::c::FpContract, bool)> {
        let p = self.prog();
        let fid = self.frames.last()?.func;
        // A Rust body can implement a C prototype seen in an earlier unit.
        // Its ordinary arithmetic still has a rounding at each operator.
        if p.rust.contains_key(&fid) {
            return None;
        }
        let unit = *p.func_unit.get(fid as usize)? as usize;
        let mode = p.unit_fp_contract.get(unit).copied()?;
        // (Nothing records whether the unit's expressions may be contracted: read as allowed,
        // and again as not, see `verify::verify_function`.)
        let guessed = p.unit_fp_contract_guessed.get(unit).copied().unwrap_or(false);
        if mode == crate::c::FpContract::Off || (guessed && strictest(STRICT_NO_CONTRACT)) {
            return None;
        }
        Some((mode, guessed))
    }

    /// Whether `e` is a sum or difference the build lets the compiler contract, and which
    /// of its operands are, as written, products it may be fused with.
    ///
    /// C11 6.5p8: a floating expression may be contracted, evaluated as though it were an
    /// atomic operation that omits the rounding errors of the source's operations; GCC and
    /// clang then fuse `x * y + c` into a fused multiply-add, rounded once.  It is allowed
    /// where the unit was built with contraction on (see `FpContract`), in two ways:
    ///
    /// - `-ffp-contract=on` (clang's default): within one expression.  The product must be
    ///   an operand of the sum or difference itself, of the same type (negated or not), not
    ///   a value stored in between nor one converted by a cast or an assignment, which
    ///   remove extra precision (6.3.1.8p2).
    /// - `-ffp-contract=fast` (GCC's default in the GNU modes): any product that flows into
    ///   a sum or difference, whether it is written there, was assigned to a variable in an
    ///   earlier statement, or is the result of a function the compiler inlined; negated
    ///   too, a negation being exact.  GCC fuses a product all of whose uses are such sums
    ///   in the same block, and leaves the others alone.  The values that are products are
    ///   those the source computed as one on the path (`note_product`).
    ///
    /// Whether a product is fused is a choice made at each evaluation (`contract`).
    fn contraction(&self, e: &Expr) -> Option<Fusable> {
        let EK::Bin(BinOp::Add | BinOp::Sub, a, b) = &e.kind else {
            return None;
        };
        let p = self.prog();
        if !p.is_float(e.ty) {
            return None;
        }
        // (A negation is exact: `-(x * y) + c` is one expression, the product `(-x) * y`
        // fused.  A quotient is a product where the divisor is a power of two, see
        // `fp::as_product`.)
        fn product(x: &Expr) -> bool {
            match &x.kind {
                EK::Neg(y) => y.ty == x.ty && product(y),
                EK::Bin(BinOp::Mul | BinOp::Div, ..) => true,
                _ => false,
            }
        }
        let same = |x: &Expr| product(x) && p.is_float(x.ty) && p.bits(x.ty) == p.bits(e.ty);
        let (left, right) = (same(a), same(b));
        let (mode, guessed) = self.contract_mode()?;
        let by_value = mode == crate::c::FpContract::Fast;
        (left || right || by_value).then_some(Fusable {
            left,
            right,
            by_value,
            guessed,
        })
    }

    /// An operand of a binary operator: its value, and where its evaluation ended with a
    /// product (the operand is one, or the negation of one), what `note_product` said of it.
    fn eval_operand(&mut self, ctx: &mut Ctx, e: &Expr) -> R<(T, Option<Product>)> {
        self.last_product = None;
        let v = self.eval(ctx, e)?;
        Ok((v, self.last_product.take()))
    }

    /// The value of the sum or difference `site` describes (operator `op`), of operands
    /// `a` and `b` (each with the product its evaluation ended with), where the source
    /// fuses a product with it; None where it fuses nothing.
    ///
    /// `x*y - c` is `x*y + (-c)` and `c - x*y` is `(-x)*y + c` exactly, negation being
    /// exact, as in the binary's VFNMS / VFMS.  Under the plan with nothing fused
    /// (`Ctx::contract`), this only records that there was something to fuse.  Otherwise the
    /// choice is `Ctx::contract_point`'s: one of the results the compiler may produce.
    fn contract(
        &mut self,
        ctx: &mut Ctx,
        op: BinOp,
        site: Fusable,
        a: (T, Option<Product>),
        b: (T, Option<Product>),
    ) -> Option<T> {
        let ((va, ha), (vb, hb)) = (a, b);
        // The operands whose rounded product an operand is: one written there as a product
        // (the product its evaluation ended with), or, with `-ffp-contract=fast`, a value
        // the source computed as a product on the path.
        let mut product = |v: T, written: Option<Product>| {
            let (key, neg) = crate::fp::unsigned(&mut ctx.tm, v);
            let (x, y) = match written {
                Some((k, operands)) if k == key => operands,
                _ if site.by_value => *ctx.products.get(&key)?,
                _ => return None,
            };
            Some(if neg {
                (crate::fp::fneg(&mut ctx.tm, x), y)
            } else {
                (x, y)
            })
        };
        let (pa, pb) = (
            product(va, ha.filter(|_| site.left)),
            product(vb, hb.filter(|_| site.right)),
        );
        let (left, right) = (pa.is_some(), pb.is_some());
        if !left && !right {
            return None;
        }
        ctx.contract_seen |= if left && right {
            crate::sym::CONTRACT_SEEN_ONE | crate::sym::CONTRACT_SEEN_TWO
        } else {
            crate::sym::CONTRACT_SEEN_ONE
        };
        if ctx.contract == crate::sym::CONTRACT_NONE {
            return None;
        }
        let tm = &mut ctx.tm;
        let fa = pa.map(|(x, y)| {
            let c = if op == BinOp::Add { vb } else { crate::fp::fneg(tm, vb) };
            crate::fp::fma(tm, x, y, c)
        });
        let fb = pb.map(|(x, y)| {
            let x = if op == BinOp::Add { x } else { crate::fp::fneg(tm, x) };
            crate::fp::fma(tm, x, y, va)
        });
        let plain = if op == BinOp::Add {
            crate::fp::fadd(tm, va, vb)
        } else {
            crate::fp::fsub(tm, va, vb)
        };
        let fused = match ctx.contract_point(plain, [fa, fb], ctx.contract == crate::sym::CONTRACT_RIGHT) {
            1 => fa,
            2 => fb,
            _ => None,
        }?;
        if site.guessed {
            ctx.contract_guessed = true;
        }
        Some(fused)
    }

    /// `r` is the value of the product, quotient, sum or difference (`op`) of `a` and `b`
    /// the source just computed.  Where it is the rounded product of two operands of this
    /// very operation (`a * b`; `a / b` with `b` a power of two, the product by its
    /// reciprocal; `a + a`, the product by two: all exact, and GCC fuses those products as
    /// well), that is remembered: for the sum the operation is an operand of
    /// (`last_product`, a product or quotient only), and, where the unit's build lets the
    /// compiler fuse a product with any sum it flows into (`-ffp-contract=fast`, see
    /// `contraction`), for every later one of the path (`Ctx::products`).  A value that
    /// merely equals an earlier product (`t * 1.0f`) is not one of this operation.
    fn note_product(&mut self, ctx: &mut Ctx, op: BinOp, r: T, a: T, b: T) {
        let written = matches!(op, BinOp::Mul | BinOp::Div);
        if written {
            self.last_product = None;
        }
        let Some((mode, _)) = self.contract_mode() else {
            return;
        };
        let tm = &mut ctx.tm;
        // (A product of two values known on the path is a constant, which nothing tells
        // from a constant written as one: it is a product for the sum it is written in
        // only, where the binary may fuse it as it does on the paths where it is none.)
        if op == BinOp::Mul && tm.as_const(a).is_some() && tm.as_const(b).is_some() {
            let (key, neg) = crate::fp::unsigned(tm, r);
            let a = if neg { crate::fp::fneg(tm, a) } else { a };
            self.last_product = Some((key, (a, b)));
            return;
        }
        let Some((key, (x, y))) = crate::fp::as_product(tm, r) else {
            return;
        };
        let ((ua, _), (ub, _)) = (crate::fp::unsigned(tm, a), crate::fp::unsigned(tm, b));
        let own = match op {
            BinOp::Mul => (x, y) == (ua, ub) || (x, y) == (ub, ua),
            BinOp::Div => (x == ua && tm.as_const(y).is_some()) || (y == ua && tm.as_const(x).is_some()),
            _ => x == ua && x == ub,
        };
        if !own {
            return;
        }
        if written {
            self.last_product = Some((key, (x, y)));
        }
        if mode == crate::c::FpContract::Fast {
            ctx.products.insert(key, (x, y));
        }
    }

    fn reciprocal_math(&self) -> Option<crate::c::ReciprocalMath> {
        let p = self.prog();
        let fid = self.frames.last()?.func;
        if p.rust.contains_key(&fid) {
            return None;
        }
        let fid = fid as usize;
        let unit = p
            .func_def_unit
            .get(fid)
            .copied()
            .flatten()
            .or_else(|| p.func_unit.get(fid).copied())?;
        Some(p.unit_gcc_facts.get(unit as usize)?.reciprocal_math)
    }

    fn float_binop(&mut self, ctx: &mut Ctx, e: &Expr, op: BinOp, a: T, b: T) -> R<T> {
        use crate::fp;
        let r = match op {
            BinOp::Add => Some(fp::fadd(&mut ctx.tm, a, b)),
            BinOp::Sub => Some(fp::fsub(&mut ctx.tm, a, b)),
            BinOp::Mul => Some(fp::fmul(&mut ctx.tm, a, b)),
            BinOp::Div => {
                let q = fp::fdiv(&mut ctx.tm, a, b);
                if ctx.tm.as_const(q).is_none() {
                    // Identical terms can come from different units on this path.
                    // A relaxed division cannot speak for a stricter one.
                    let mode = self.reciprocal_math().unwrap_or_default();
                    ctx.quotients
                        .entry(q)
                        .and_modify(|m| *m = (*m).min(mode))
                        .or_insert(mode);
                }
                Some(q)
            }
            _ => None,
        };
        if let Some(r) = r {
            self.note_product(ctx, op, r, a, b);
            return Ok(r);
        }
        let tm = &mut ctx.tm;
        let c = match op {
            BinOp::Eq => fp::eq(tm, a, b),
            BinOp::Ne => {
                let c = fp::eq(tm, a, b);
                tm.not(c)
            }
            BinOp::Lt => fp::lt(tm, a, b),
            BinOp::Le => fp::le(tm, a, b),
            _ => return self.unsupported("operator on floating-point operands", e),
        };
        Ok(self.bool_to_int(ctx, c))
    }

    /// By default, every Rust runtime check must be proved to succeed.
    /// With an abort contract, explore both outcomes. The failure is a
    /// distinct terminal event, never a condition on the caller's input.
    fn rust_guard(&mut self, ctx: &mut Ctx, ok: T) -> R<bool> {
        if !ctx.rust_panic_abort || !self.rust_body() {
            return Ok(ctx.implied(ok));
        }
        if ctx.branch(ok)? {
            return Ok(true);
        }
        self.event(ctx, "<Rust panic>", Vec::new(), None, true);
        self.rust_panicked = true;
        Err(Stop::Halt)
    }

    fn rust_body(&self) -> bool {
        self.frames
            .last()
            .is_some_and(|fr| self.prog().rust.contains_key(&fr.func))
    }

    /// The value of a call of `fabs`, `fmax` or `fmin` (`name`, any form of
    /// `fp::c11_signature`) where this reading of the source gives it what C11 says of the
    /// library's function and no more ([`C11`]); None where it is the IEEE 754-2008
    /// operation, which the caller computes.
    ///
    /// Only of a function whose routine the image has code for (a form of the same function:
    /// `fabsl` is `fabs` here), which a call of it in the binary reaches, proved against
    /// the same meaning (`library::SPECS`).  The unknown is named after the function and
    /// its arguments (`fp::c11_open_name`), so the binary's call of the routine with these
    /// arguments, in either order, is given the same value (`verify::model_c11_call`).
    /// Not in Rust code: `f32::abs` is the IEEE operation for every input.
    fn c11_call(&self, ctx: &mut Ctx, name: &str, args: &[T]) -> R<Option<T>> {
        let reading = self.env.c11;
        if reading == C11::Exact || self.rust_body() {
            return Ok(None);
        }
        let Some(sig) = crate::fp::c11_signature(name) else {
            return Ok(None);
        };
        let linked = || (self.env.lib_code.iter()).any(|n| crate::fp::c11_signature(n) == Some(sig));
        if reading != C11::Contract && !linked() {
            return Ok(None);
        }
        if reading == C11::Strict {
            if let Some(open) = crate::fp::c11_open_at(&mut ctx.tm, name, args) {
                let fixed = ctx.tm.not(open);
                ctx.assume(fixed)?;
            }
            return Ok(None);
        }
        let Some(open) = crate::fp::c11_open_name(name, args) else {
            return Ok(None);
        };
        let open = ctx.named_sym(&open, sig.2);
        let Some(v) = crate::fp::c11_math_call(&mut ctx.tm, name, args, open) else {
            return Ok(None);
        };
        ctx.c11_read = true;
        if reading == C11::Contract {
            ctx.c11_open = Some(open);
        }
        if !ctx.c11_source.iter().any(|c| c.open == open) {
            ctx.c11_source.push(crate::sym::C11Call {
                sig,
                args: args.to_vec(),
                open,
                value: v,
            });
        }
        Ok(Some(v))
    }

    /// Whether signed overflow wraps around in the code being evaluated: the options of the
    /// unit that defines the function of the innermost frame (see `Program::unit_wrapv`).
    fn overflow_wraps(&self) -> Option<bool> {
        let p = self.prog();
        let fid = self.frames.last()?.func as usize;
        let unit = (p.func_def_unit.get(fid).copied().flatten()).or_else(|| p.func_unit.get(fid).copied())?;
        p.unit_wrapv.get(unit as usize).copied().flatten()
    }

    /// `ok` is the condition under which a signed operation of the source (`+`, `-`, `*`,
    /// `/`, `%`, negation, `abs`) does not overflow: assumed, as a condition for defined
    /// behaviour (C11 6.5p5), unless the unit was built with `-fwrapv`, where the operation
    /// wraps around and the caller's value (the result modulo 2^width) is the source's on
    /// every path, overflow or not.  Where the unit's options are not known, overflow is
    /// taken to be undefined, which is a guess about how the unit was built: a proof that
    /// relies on it says so (`Ctx::overflow_guessed`), naming the assumption, unless the
    /// function is also proved with overflow wrapping around there (`overflow_wrapping`,
    /// see `verify::verify_function`).
    ///
    /// Sound with -fwrapv because nothing is assumed: the binary is compared on the paths
    /// where the operation overflows too, with the wrapped value, which is what GCC and
    /// clang give it under -fwrapv (two's complement, C23 6.2.6.2).
    fn no_overflow(&mut self, ctx: &mut Ctx, ok: T) -> R<()> {
        match self.overflow_wraps() {
            Some(true) => Ok(()),
            None if strictest(STRICT_WRAP) => Ok(()),
            known => {
                if known.is_none() && ctx.tm.as_const(ok).is_none() {
                    ctx.overflow_guessed = true;
                }
                ctx.assume(ok)
            }
        }
    }

    fn binop(&mut self, ctx: &mut Ctx, op: BinOp, a: T, b: T, signed: bool) -> R<T> {
        let tm = &mut ctx.tm;
        let w = tm.width(a);
        Ok(match op {
            BinOp::Add | BinOp::Sub => {
                let r = if op == BinOp::Add { tm.add(a, b) } else { tm.sub(a, b) };
                if signed {
                    // Signed overflow is undefined (unless the unit was built with -fwrapv,
                    // where `r`, the sum modulo 2^w, is the value).
                    let x = if op == BinOp::Add { tm.xor(a, r) } else { tm.xor(a, b) };
                    let y = if op == BinOp::Add { tm.xor(b, r) } else { tm.xor(a, r) };
                    let both = tm.and(x, y);
                    let ovf = tm.extract(both, w - 1, 1);
                    let ok = tm.not(ovf);
                    self.no_overflow(ctx, ok)?;
                }
                r
            }
            BinOp::Mul => {
                let r = crate::sym::mul64(tm, a, b);
                if signed && w <= 32 {
                    let (wa, wb) = (tm.sext(a, 2 * w), tm.sext(b, 2 * w));
                    let wide = tm.mul(wa, wb);
                    let back = tm.sext(r, 2 * w);
                    let ok = tm.eq(wide, back);
                    self.no_overflow(ctx, ok)?;
                }
                r
            }
            BinOp::Div | BinOp::Rem => {
                self.divides |= division_kind(w, signed);
                let z = tm.konst(w, 0);
                let nz = tm.ne(b, z);
                // Rust's / and % may panic even in a build without
                // overflow checks. A proof has to cover every input.
                let rust = self.rust_body();
                if rust {
                    if !self.rust_guard(ctx, nz)? {
                        return Err(Stop::Unsupported("Rust division or remainder by zero may panic".into()));
                    }
                } else {
                    ctx.assume(nz)?;
                }
                let tm = &mut ctx.tm;
                if signed {
                    // (The quotient of the most negative value by -1 overflows too: with
                    // -fwrapv it is that value, and the remainder 0, as `sdiv` and `srem`
                    // make them, and as SDIV and the run-time library's division compute
                    // them.)
                    let min = tm.konst(w, 1u64 << (w - 1));
                    let m1 = tm.konst(w, mask(w));
                    let (e1, e2) = (tm.eq(a, min), tm.eq(b, m1));
                    let bad = tm.and(e1, e2);
                    let ok = tm.not(bad);
                    if rust {
                        if !self.rust_guard(ctx, ok)? {
                            return Err(Stop::Unsupported("Rust division or remainder may overflow".into()));
                        }
                    } else {
                        self.no_overflow(ctx, ok)?;
                    }
                }
                let tm = &mut ctx.tm;
                match (op, signed) {
                    (BinOp::Div, true) => {
                        // A constant divided by a value of either sign is the quotient of the
                        // magnitudes for either sign (see `Terms::sdiv`): where the path
                        // decides the sign, the quotient for that sign is the value on it.
                        let q = tm.sdiv(a, b);
                        if let crate::term::Node::Ite(c, x, y) = *ctx.tm.node(q)
                            && ctx.tm.as_const(a).is_some()
                        {
                            if ctx.implied(c) {
                                return Ok(x);
                            }
                            let nc = ctx.tm.not(c);
                            if ctx.implied(nc) {
                                return Ok(y);
                            }
                        }
                        q
                    }
                    (BinOp::Div, false) => tm.udiv(a, b),
                    (_, true) => tm.srem(a, b),
                    (_, false) => tm.urem(a, b),
                }
            }
            BinOp::CheckedIndex { allow_end } => {
                // An out-of-range Rust index panics even in an optimized
                // build. Prove it in bounds before forming the pointer.
                // In particular, never treat this as C undefined behavior.
                let ok = if allow_end { tm.ule(a, b) } else { tm.ult(a, b) };
                if !self.rust_guard(ctx, ok)? {
                    return Err(Stop::Unsupported("Rust index may be out of bounds".into()));
                }
                a
            }
            BinOp::And => tm.and(a, b),
            BinOp::Or => tm.or(a, b),
            BinOp::Xor => tm.xor(a, b),
            BinOp::Shl | BinOp::Shr => {
                let wb = tm.width(b);
                let lim = tm.konst(wb, w as u64);
                let ok = tm.ult(b, lim);
                if self.rust_body() {
                    // Wrapping shifts arrive already masked by the front
                    // end. For checked shifts use the full original count.
                    if !self.rust_guard(ctx, ok)? {
                        return Err(Stop::Unsupported("Rust shift count may be out of range".into()));
                    }
                } else {
                    ctx.assume(ok)?;
                }
                let tm = &mut ctx.tm;
                // The amount is below the width (at most 64), so it is its low byte: the
                // amount taken as the machine's shift by a register takes it (`LSL r0, r1`
                // shifts by `r1[7:0]`), and the two sides' shifts are the same term.  (Equal
                // wherever the shift is defined, which is assumed just above; where it is
                // not, any value is the source's.)
                let amt = if tm.width(b) > 8 {
                    let low = tm.extract(b, 0, 8);
                    tm.zext(low, w)
                } else {
                    tm.resize(b, w, false)
                };
                match (op, signed) {
                    (BinOp::Shl, _) => tm.shl(a, amt),
                    (_, true) => tm.ashr(a, amt),
                    (_, false) => tm.lshr(a, amt),
                }
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le => {
                // Two addresses within one local object compare as their offsets do: the
                // object does not wrap around the end of the address space.
                let (a, b) = match (op, w) {
                    (BinOp::Lt | BinOp::Le, 32) if !signed => match (ctx.private_split(a), ctx.private_split(b)) {
                        (Some((ba, oa)), Some((bb, ob))) if ba == bb && self.objs.contains_key(&ba) => {
                            let bias = ctx.tm.konst(32, 0x4000_0000);
                            (ctx.tm.add(oa, bias), ctx.tm.add(ob, bias))
                        }
                        _ => (a, b),
                    },
                    _ => (a, b),
                };
                let tm = &mut ctx.tm;
                let c = match (op, signed) {
                    (BinOp::Eq, _) => tm.eq(a, b),
                    (BinOp::Ne, _) => tm.ne(a, b),
                    (BinOp::Lt, true) => tm.slt(a, b),
                    (BinOp::Lt, false) => tm.ult(a, b),
                    (_, true) => tm.sle(a, b),
                    (_, false) => tm.ule(a, b),
                };
                tm.zext(c, 32)
            }
        })
    }

    // ----- calls ----------------------------------------------------------------

    /// A value of type `from` handed over in a register to code compiled to receive a value of
    /// type `to` there: an argument or a result of a call made through a declaration that
    /// disagrees with the function's definition (declarations of two translation units that
    /// drifted apart).  The language leaves such a call undefined (C11 6.5.2.2p9); each side
    /// was compiled for its own declaration, so what happens is what the calling convention
    /// says: an integer narrower than a register is passed extended to 32 bits as its type
    /// says, by whoever produces it, and whoever receives it relies on that.  Where the
    /// extension of `from` is one of `to` for every value, the receiver sees that value;
    /// otherwise it may see a value outside its type, which has no meaning in the source.
    fn through_abi(&self, ctx: &mut Ctx, v: T, from: TypeId, to: TypeId, f: &Func, what: &str) -> R<T> {
        let p = self.prog();
        if !p.is_scalar(from) || !p.is_scalar(to) {
            return Ok(v);
        }
        let (wf, wt) = (p.bits(from), p.bits(to));
        let (sf, st) = (p.is_signed(from), p.is_signed(to));
        // (A `_Bool` is received as 0 or 1 only from a `_Bool`.)
        let to_bool = p.unqual(to) == BOOL && p.unqual(from) != BOOL;
        if ctx.tm.width(v) != wf {
            // (Not a value of the type it is said to have: left for whoever uses it.)
            return Ok(v);
        }
        if wf == wt && (wf >= 32 || sf == st) && p.is_float(from) == p.is_float(to) && !to_bool {
            return Ok(v);
        }
        let fits = wf <= 32
            && !to_bool
            && !p.is_float(from)
            && !p.is_float(to)
            && (wt == 32 || (wf <= wt && wt < 32 && (sf == st || (!sf && wf < wt))));
        if !fits {
            return Err(Stop::Unsupported(format!(
                "{what} of {}: {} where it is defined and {} in the declaration this call is made through, \
                 which do not hold the same values in a register",
                f.name,
                p.type_name(if what == "result" { from } else { to }),
                p.type_name(if what == "result" { to } else { from }),
            )));
        }
        ctx.abi_calls.insert(f.name.to_string());
        let image = ctx.tm.resize(v, 32, sf);
        Ok(ctx.tm.resize(image, wt, false))
    }

    fn call(&mut self, ctx: &mut Ctx, e: &Expr, callee: &Expr, args: &[Expr]) -> R<T> {
        // (Where this call is one the outermost function makes, what has been done once it
        // returns: see `TailCall`.)
        let (seq, inner_seq, events) = (self.tail_seq, self.inner_seq, self.events.len());
        // An empty inline wrapper following a call need not displace
        // the last observable call in the candidate sibling position.
        let previous = if self.frames.len() == 1 {
            self.tail_call.take_if(|t| t.after.is_some())
        } else {
            None
        };
        self.call_nest += 1;
        let r = self.call_inner(ctx, e, callee, args);
        self.call_nest -= 1;
        let v = r?;
        // (The same for a call a function the source follows made itself.)
        let depth = self.frames.len();
        if depth >= 2
            && let Some(from) = (self.inner_tails.get(depth - 1).and_then(|t| t.as_ref()))
                .filter(|t| t.seq > inner_seq && t.nest == self.call_nest + 1 && !t.reach)
                .map(|t| t.event.max(events).min(self.events.len()))
            // (An object of the frame of one of this function's callers is none of its
            // frame: see `of_a_caller`.)
            && !(self.events[from..].iter())
                .any(|ev| ev.returns_twice || ev.escaped.iter().any(|x| !self.of_a_caller(x.base, depth)))
        {
            let after = self.observed();
            if let Some(Some(t)) = self.inner_tails.get_mut(depth - 1) {
                t.after = Some(after);
            }
        }
        // (The entry this call made, not one a call in its arguments made.)
        let mine = (self.tail_call.as_ref())
            .filter(|t| t.seq > seq && t.nest == self.call_nest + 1 && !t.reach)
            // An earlier call may have kept a pointer to a local. A
            // followed call is still eligible if its whole execution
            // had no accesses through such a pointer, calls out or
            // volatile accesses.
            .filter(|t| {
                t.exposed_accesses.is_none_or(|before| {
                    before == ctx.exposed_accesses && self.events.len() == t.event && self.volatile.len() == t.volatile
                })
            })
            .map(|t| t.event.max(events).min(self.events.len()));
        if let Some(from) = mine
            && !(self.events[from..].iter()).any(|ev| ev.returns_twice || !ev.escaped.is_empty())
        {
            let after = self.observed();
            if let Some(t) = &mut self.tail_call {
                t.after = Some(after);
            }
        }
        if let Some(t) = previous
            && (self.tail_seq == seq || self.tail_call.as_ref().is_some_and(|last| last.after == t.after))
        {
            self.tail_call = Some(t);
        }
        Ok(v)
    }

    fn call_inner(&mut self, ctx: &mut Ctx, e: &Expr, callee: &Expr, args: &[Expr]) -> R<T> {
        let p = self.prog();
        // The function designator of a call through a pointer and the arguments are
        // evaluated in any order (C11 6.5.2.2p10): here the designator after the arguments,
        // or before them (clang loads `stream_p->ioctl` before it calls `mp_obj_get_int` for
        // an argument, which may change memory).  Either is an order the C standard allows,
        // so what the binary is proved to compute in it is what the source may compute.
        let scalar = args.iter().all(|a| p.is_scalar(a.ty));
        let indirect =
            !args.is_empty() && scalar && !matches!(&callee.kind, EK::Addr(f) if matches!(f.kind, EK::Func(_)));
        // The arguments too: here from the first to the last, or the other way round.
        // (That order is chosen first, so that a path that fails turns the designator's round
        // first, the later point: `Ctx::flip_order`.)
        let args_order = (args.len() > 1 && scalar)
            .then(|| self.order_point(ctx, crate::sym::ORDER_ARGS, e as *const Expr as usize));
        let designator = if indirect {
            let point = self.order_point(ctx, crate::sym::ORDER_ARGS, callee as *const Expr as usize);
            let before = self.activity();
            if point.0 {
                self.eval_ahead(ctx, callee)?;
            }
            Some((point, before, self.activity()))
        } else {
            None
        };
        let mut dst_root = None;
        if let Some((back, at)) = args_order {
            let n = args.len();
            let mut seen = Vec::with_capacity(n + 1);
            seen.push(self.activity());
            for i in 0..n {
                let arg = if back { n - 1 - i } else { i };
                if arg == 0 {
                    self.ptr_root = None;
                }
                self.eval_ahead(ctx, &args[arg])?;
                if arg == 0 {
                    // An indexed destination's object at the point of
                    // evaluation, before the next argument (#74).
                    dst_root = self.ptr_root;
                }
                seen.push(self.activity());
            }
            // (Any two of them: one that did something observable, another that looked; or
            // one that stored where another read or stored, see `parts_meet`.)
            let did = |i: usize| seen[i + 1].0 != seen[i].0;
            let looked = |i: usize| seen[i + 1].1 != seen[i].1;
            let part = |i: usize| (seen[i], seen[i + 1]);
            if at != NO_ORDER_POINT
                && ((0..n).any(|i| did(i) && (0..n).any(|j| j != i && (did(j) || looked(j))))
                    || (0..n).any(|i| (i + 1..n).any(|j| self.parts_meet(ctx, part(i), part(j)))))
            {
                ctx.order_noted(crate::sym::ORDER_ARGS, at);
            }
            // (And any two of them that each made a side effect: not on one scalar object.)
            for i in 0..n {
                for j in i + 1..n {
                    self.effects_apart(ctx, part(i), part(j))?;
                }
            }
        } else if indirect {
            for a in args {
                self.eval_ahead(ctx, a)?;
            }
        }
        if let Some(((first, at), before, mid)) = designator {
            if first {
                // (the designator, then the arguments)
                self.note_order(ctx, (crate::sym::ORDER_ARGS, at), before, mid)?;
            } else {
                // (the arguments, then the designator)
                let args_done = self.activity();
                self.eval_ahead(ctx, callee)?;
                self.note_order(ctx, (crate::sym::ORDER_ARGS, at), mid, args_done)?;
            }
        }
        let fid = match &callee.kind {
            EK::Addr(f) if matches!(f.kind, EK::Func(_)) => {
                let EK::Func(id) = f.kind else { unreachable!() };
                id
            }
            _ => {
                let v = self.eval(ctx, callee)?;
                let ft = match p.pointee(callee.ty).map(|t| p.ty(t)) {
                    Some(Type::Func(ft)) => Some(&**ft),
                    _ => None,
                };
                // A call into the non-secure state reaches code of another image: never a
                // function of this program (whose code is secure: it would fault there).
                if ft.is_some_and(|ft| ft.nonsecure) {
                    return self.indirect_call(ctx, e, callee, v, args);
                }
                // The address of a function the binary does not have under a symbol (the compiler
                // saw where the pointer comes from and inlined the function): the pointer is that
                // function, whatever address it would have had.
                if let crate::term::Node::Sym(id) = *ctx.tm.node(v)
                    && let Some((_, f)) = ctx.tm.sym_name(id).strip_prefix('&').and_then(|n| n.rsplit_once("#f"))
                    && let Ok(f) = f.parse::<u32>()
                    && self.env.func_addr.get(f as usize) == Some(&None)
                    && self.prog().funcs.get(f as usize).is_some_and(|g| g.body.is_some())
                {
                    f
                } else if self.modular && ctx.unique_value(v).is_none() {
                    // The binary may test the pointer against a function it has a copy of
                    // inline (speculative devirtualisation): the source makes the same
                    // distinction for the callees it follows.
                    // (Not a function whose activation is running: a call back into it
                    // through a pointer is recursion, which a binary does not inline, and
                    // following it would split again at every level.  Such a call is the
                    // event of a call through a pointer, as for every other target.)
                    let env = self.env;
                    let mut known = None;
                    let active: Vec<u32> = self.frames.iter().map(|f| f.func).collect();
                    for (id, _) in env
                        .callable
                        .iter()
                        .enumerate()
                        .filter(|&(id, &c)| c && !self.opaque[id] && !active.contains(&(id as u32)))
                    {
                        let Some(addr) = env.func_addr[id] else { continue };
                        if ft.is_none_or(|ft| !p.funcs_may_be_compatible_strict(ft, &p.funcs[id].ty, 0)) {
                            continue;
                        }
                        let k = ctx.tm.konst(32, (addr | 1) as u64);
                        let same = ctx.tm.eq(v, k);
                        ctx.fork_kind = 5;
                        if ctx.branch(same)? {
                            known = Some(id as u32);
                            break;
                        }
                    }
                    match known {
                        Some(id) => id,
                        None => return self.indirect_call(ctx, e, callee, v, args),
                    }
                } else {
                    match self.resolve_callee(ctx, v, ft)? {
                        Some(id) => id,
                        None => return self.indirect_call(ctx, e, callee, v, args),
                    }
                }
            }
        };
        if let Some(why) = &p.funcs[fid as usize].return_conflict {
            return Err(Stop::Unsupported(why.clone()));
        }
        // A function the link leaves undefined has a null address (`CEnv::null_funcs`):
        // calling it is undefined (C11 6.3.2.3p3: a null pointer points to no function),
        // once the arguments are evaluated (what they do comes before the call, and stands).
        if self.env.null_funcs.contains(&fid) {
            for a in args {
                self.eval(ctx, a)?;
            }
            return Err(Stop::Undefined);
        }
        let fid = (self.env.alias_of.get(fid as usize).copied().flatten()).unwrap_or(fid);
        let f = &p.funcs[fid as usize];
        let ret_ty = f.ty.ret;
        // A void call has a dummy word solely for discarded expressions.
        // It cannot supply the value a different declaration promised.
        if ret_ty == VOID && e.ty != VOID {
            let file = p.files.get(f.loc.file as usize).map_or("?", String::as_str);
            return self.unsupported(
                &format!(
                    "{} returns void at {file}:{} but this call expects {}",
                    f.name,
                    f.loc.line,
                    p.type_name(e.ty)
                ),
                e,
            );
        }
        // A call that does not pass the arguments the function is defined with, made through
        // a declaration of another unit that drifted from the definition.  The language
        // leaves it undefined (C11 6.5.2.2p6 where that declaration has no prototype, p9
        // where it has one the definition is not compatible with), and each side was
        // compiled for its own declaration, so what happens is what the calling convention
        // says, as where only a type differs (`through_abi`).  With fewer arguments that is
        // nothing the source says: the definition takes a parameter from a register or a
        // stack slot the call did not set.  Compared as a call it was proved all the same,
        // the call for the arguments it has and the definition for every value of its
        // parameters, which says nothing of the two together (issue #251); followed, the
        // parameter was a local nothing had set.  More arguments than the definition has
        // are passed and not looked at: the call means what it does without them, by the
        // calling convention, which the result names.
        if f.body.is_some() && !p.rust.contains_key(&fid) {
            let count = |n: usize, what: &str| match n {
                0 => format!("no {what}"),
                1 => format!("1 {what}"),
                n => format!("{n} {what}s"),
            };
            if args.len() < f.nparams {
                let file = p.files.get(f.loc.file as usize).map_or("?", String::as_str);
                return self.unsupported(
                    &format!(
                        "{} is defined with {} at {file}:{} but this call passes {}: the definition reads an \
                         argument the call does not pass",
                        f.name,
                        count(f.nparams, "parameter"),
                        f.loc.line,
                        count(args.len(), "argument"),
                    ),
                    e,
                );
            }
            if args.len() > f.nparams && !f.variadic_def {
                ctx.abi_calls.insert(f.name.to_string());
            }
        }
        // (The file-scope register variables the callee reads, with what they hold here.)
        let passed = self.call_registers(fid, e)?;
        if p.rust.get(&fid).is_some_and(|a| {
            a.narrow_abi
                || a.boolean_enum_abi
                || a.track_caller
                || a.int128_abi
                || a.non_null_values
                || a.nonzero_values
                || a.integer_pair_abi
                || a.float_pair_abi
                || a.bool_pair_abi
                || a.transparent_abi
                || a.pair_abi
                || a.thin_variant_abi
                || a.slice_return_abi
                || a.slice_abi
                || a.unit_tag_abi
                || a.native_array_abi
                || a.native_record_abi
                || a.native_enum_abi
                || a.c_enum_abi
        }) && self
            .frames
            .last()
            .is_some_and(|caller| !p.rust.contains_key(&caller.func))
        {
            return self.unsupported("C call with an unsupported Rust calling convention", e);
        }
        let void = ctx.tm.konst(32, 0);
        if let Some((g, model)) = self.machine_model.clone()
            && g == fid
        {
            let mut regs = Vec::with_capacity(args.len());
            for (a, &pt) in args.iter().zip(f.ty.params.iter()) {
                if !p.is_scalar(pt) || p.bits(pt) > 32 || p.is_float(pt) {
                    return self.unsupported("argument of a function computed by the binary", a);
                }
                let v = self.eval(ctx, a)?;
                let v = ctx.tm.resize(v, p.bits(pt), p.is_signed(a.ty));
                regs.push(ctx.tm.resize(v, 32, p.is_signed(pt)));
            }
            // (The binary's value is worked out from the argument registers alone.)
            if args.len() != f.ty.params.len()
                || passed != 0
                || p.rust.get(&fid).is_some_and(|a| a.track_caller)
                || regs.len() > 4
                || !p.is_scalar(ret_ty)
                || p.is_float(ret_ty)
                || p.bits(ret_ty) > 32
            {
                return self.unsupported("call of a function computed by the binary", e);
            }
            let r0 = model(ctx, &regs)?;
            return Ok(ctx.tm.trunc(r0, p.bits(ret_ty)));
        }
        let mut opaque = f.body.is_some() && (f.opaque || self.opaque.get(fid as usize).copied().unwrap_or(false));
        // Calls on the same line can share this choice. Each one still
        // executes the function body or has to match a binary call.
        if !f.opaque && self.inline_at == Some((fid, e.loc)) {
            opaque = false;
        }
        // A callee compared as a call whose own code the binary enters past its first test
        // (see `entered_past`): where that test returns at once, the call is followed
        // instead, which is what the binary has inline; elsewhere it is compared as a call.
        // Both are what the source does (following a callee is its meaning, and comparing
        // its call as a call rests on its own proof), so which one a path takes decides only
        // what can be proved.  The test is evaluated with the arguments in place of the
        // parameters: it and the arguments are made only of comparisons, conversions and
        // reads of non-volatile locals (`leading_return`, `plain_arg`), which have no effect
        // and cannot be undefined, so evaluating them once more changes nothing, and the path
        // splits on it like on any other condition (each side explored).
        if opaque
            && self.entered_past.get(fid as usize).copied().unwrap_or(false)
            && args.len() == f.nparams
            && args.iter().all(|a| plain_arg(p, a))
            && let Some((cond, returns)) = leading_return(p, fid)
        {
            let test = with_args(p, fid, cond, args);
            let v = self.eval(ctx, &test)?;
            let nz = ctx.tm.nonzero(v);
            let c = if returns { nz } else { ctx.tm.not(nz) };
            if ctx.branch(c)? {
                opaque = false;
            }
        }
        let opaque = opaque;
        // Compared as a call, one of the program's own `memcpy`, `memmove` or `memset` is
        // the library function of that name; followed, it is what its body says.
        let library = opaque && self.own_library(ctx, fid, f);
        // (Followed, or in a unit that does not take it for the built-in, a `strcmp` of the
        // program's own is what its body says, and a result got so rests on that body and
        // on nothing the name promises: the binary computes the same or calls the function,
        // and is compared with what the definition does.  So a caller is proved where the
        // definition is not the library's function, or has no code here to be compared with
        // it (upy's `split_search_arms`: a `memcmp` of another unit, of which GCC expanded
        // the comparison of one byte), as it is with a function of any other name.  Where
        // the binary's call is given the library's meaning instead, the result rests on the
        // definition being the library's function, and that is recorded where it is given,
        // call by call: `verify::note_meaning`.)
        if library {
            ctx.library_used.insert(fid);
        }
        // CStr::from_ptr means a scan to the first zero even in an
        // unlinked object. Allow literal folding below, then reject an
        // unresolved scan instead of matching two opaque calls.
        let rust_strlen = f.builtin && &*f.name == "strlen" && self.rust_body();
        let here = rust_strlen || self.env.library_here(f, library);
        // (A call not given the library's meaning: one whose code is not here, hosted or not,
        // or a freestanding program's, which is given none.  See `verify::verify_attempt`,
        // where a difference found next to such a call is shown only if it stands with what
        // the library promises.)
        // (Nor a call of the compiler's built-in, which has the library's meaning in a
        // freestanding program too: see `library_call`.)
        if (f.body.is_none() || (library && !here))
            && library_meaning_known(&f.name)
            && (!here || !self.library_call(ctx, f))
        {
            ctx.unlinked_library.insert(f.name.to_string());
            if f.builtin {
                ctx.unlinked_builtin.insert(f.name.to_string());
            }
        }
        // (Likewise a call of a name whose library function does not return (`NORETURN`),
        // which the source does not declare so and whose code is not here: read as a call
        // of an unknown function, after which the source goes on, while a hosted compiler
        // left out what follows the call of its built-in.  A difference found next to it
        // is shown only if it stands where the call does not return, and nothing is proved
        // by that reading.  Not in a freestanding program, whose compiler keeps what
        // follows the call: the difference is one.)
        if f.body.is_none()
            && !here
            && NORETURN.contains(&&*f.name)
            && !self.prog().is_noreturn(fid)
            && self.hosted_program(ctx)
        {
            ctx.unlinked_library.insert(f.name.to_string());
        }
        // (What this call is given of the library's meaning: see `Event::library`.)
        self.pending_library = false;
        if f.body.is_some() && !opaque {
            // (An allocation function of the program's own, followed: noted, #261.)
            self.allocation_followed(ctx, f);
            // Structure arguments are designated by address; `run_function` copies them.
            let mut vals = Vec::with_capacity(args.len());
            for (i, a) in args.iter().enumerate() {
                if !(p.is_scalar(a.ty) || matches!(p.ty(a.ty), Type::Record(_))) {
                    return self.unsupported("non-integer argument", a);
                }
                let v = self.eval(ctx, a)?;
                if i >= f.nparams && f.variadic_def && matches!(p.ty(a.ty), Type::Record(_)) {
                    // A variable structure argument is passed as its words (AAPCS rules
                    // C.3-C.5): a 64-bit first piece if it needs 8-byte alignment, then words.
                    let size = p.size_of(a.ty).unwrap_or(0);
                    let mut off = 0;
                    while off < size {
                        let n = if off == 0 && p.natural_align_of(a.ty) == 8 {
                            8
                        } else {
                            4
                        };
                        let at = ctx.tm.add_const(v, off as u64);
                        let have = n.min(size - off);
                        let w = self.read(ctx, at, have as u8);
                        // A full first piece of 8 bytes stays 64-bit (aligned to an even
                        // word); a short last piece stays short (its padding is not passed).
                        vals.push(if have == 8 || have < 4 { w } else { ctx.tm.zext(w, 32) });
                        off += n;
                    }
                    continue;
                }
                // (The argument was converted to the type the call site knows.)
                // (What the definition is passed: for an old-style one the promoted type.)
                vals.push(match f.ty.params.get(vals.len()) {
                    Some(&t) => self.through_abi(ctx, v, a.ty, t, f, "an argument")?,
                    None => v,
                });
            }
            // (The program's own `strcmp` applied to two string literals, which a compiler for
            // a hosted implementation evaluates itself, taking it for the library's, is
            // followed like any other call: its value is the one the definition computes on
            // those bytes, which the binary's constant must be.)
            // (Where the segment has cut points inside followed functions: which call this is.)
            let site = if self.cut_chains.len() > 1
                && let (Some(fr), Some(&(block, op))) = (self.frames.last(), self.at.last())
                && let Some(blk) = p.funcs[fr.func as usize]
                    .body
                    .as_ref()
                    .and_then(|b| b.blocks.get(block))
            {
                site_calls(blk, op)
                    .iter()
                    .position(|c| std::ptr::eq(*c, e))
                    .map(|call| Site { block, op, call })
            } else {
                None
            };
            self.note_tail_call(ctx, &vals, true);
            let r = self.run_function(ctx, fid, &vals, site)?;
            return match r {
                Some(r) => self.through_abi(ctx, r, ret_ty, e.ty, f, "result"),
                None => Ok(void),
            };
        }
        if p.rust.get(&fid).is_some_and(|a| a.track_caller) {
            // The source-level call has no argument for the hidden word.
            return self.unsupported("out-of-line Rust track_caller call", e);
        }
        if p.rust.get(&fid).is_some_and(|a| a.narrow_abi) {
            // The opaque event ABI would constrain unspecified upper bits.
            return self.unsupported("out-of-line native Rust narrow integer call", e);
        }
        if p.rust.get(&fid).is_some_and(|a| a.boolean_enum_abi) {
            return self.unsupported("out-of-line Rust boolean enum call", e);
        }
        if p.rust
            .get(&fid)
            .is_some_and(|a| a.native_array_abi || a.native_record_abi)
            && f.ty.params.iter().chain([&f.ty.ret]).any(|&t| {
                crate::rust::native_copy(p, fid, t)
                    && (p.size_of(t).is_some_and(|n| n > 4) || crate::hardfp::hfa(p, t).is_ok_and(|h| h.is_some()))
            })
        {
            return self.unsupported("out-of-line native Rust indirect or floating aggregate call", e);
        }
        if p.rust.get(&fid).is_some_and(|a| a.native_enum_abi || a.c_enum_abi) {
            // An opaque event has no way to condition the observable
            // fields on the tag or represent a native enum scalar pair.
            return self.unsupported("out-of-line Rust data enum call", e);
        }
        if p.rust.get(&fid).is_some_and(|a| a.non_null_values) {
            return self.unsupported("out-of-line Rust NonNull call", e);
        }
        if p.rust.get(&fid).is_some_and(|a| a.nonzero_values) {
            return self.unsupported("out-of-line Rust NonZero call", e);
        }
        if p.rust.get(&fid).is_some_and(|a| a.transparent_abi) {
            return self.unsupported("out-of-line Rust transparent wrapper call", e);
        }
        if p.rust.get(&fid).is_some_and(|a| a.slice_abi) {
            return self.unsupported("out-of-line call with a Rust slice argument", e);
        }
        if p.rust.get(&fid).is_some_and(|a| a.unit_tag_abi) {
            return self.unsupported("out-of-line Rust unit variant call", e);
        }
        if p.rust.get(&fid).is_some_and(|a| {
            a.pair_abi
                || a.int128_abi
                || a.integer_pair_abi
                || a.float_pair_abi
                || a.bool_pair_abi
                || a.thin_variant_abi
                || a.slice_return_abi
        }) {
            // Opaque C calls would introduce a hidden structure return
            // pointer or compare the logical record in the wrong order.
            return self.unsupported("out-of-line Rust word pair call", e);
        }
        let vals = self.event_args(ctx, args)?;
        // The same for the program's own `strcmp` where this attempt compares its calls as
        // calls (MP_ERROR_TEXT's chain of comparisons with string literals inside a loop):
        // the value does not depend on whether the body would have been followed, and the
        // compiler of a hosted program makes no call there.  A binary that does call it
        // with the two literals is then a call the source does not make: rejected, not
        // proved.
        // The program's own `strcmp` gives the value its definition computes on those bytes,
        // as where it is followed; the library's, one of the sign the standard gives.
        if opaque
            && &*f.name == "strcmp"
            && vals.len() == 2
            && let Some(r) = self.literal_strcmp(ctx, &[vals[0].0, vals[1].0])
        {
            if f.body.is_some() && !library {
                let args = [vals[0].0, vals[1].0];
                let r = self.run_function(ctx, fid, &args, None)?;
                return match r {
                    Some(r) => self.through_abi(ctx, r, ret_ty, e.ty, f, "result"),
                    None => Ok(void),
                };
            }
            return Ok(r);
        }
        // Built-ins with known semantics (a function the source defines is what its body says).
        // (A function of one of these names declared with other types than the library's,
        // such as an `abs` of the program's own on bytes, is not the library function: its
        // calls are calls.  The `__builtin_` ones have the types the compiler gives them.)
        let as_library = f.name.starts_with("__builtin_")
            || f.name.starts_with("__cverif_")
            || f.name.starts_with("fabs")
            || matches!(&*f.name, "llabs" | "imaxabs" | "ffsll")
            // (A `<math.h>` IEEE operation on doubles, declared with the library's types.)
            || crate::fp::math_signature(&f.name).is_some_and(|(_, n, w)| {
                vals.len() == n && vals.iter().all(|v| ctx.tm.width(v.0) == w) && p.is_float(ret_ty) && p.bits(ret_ty) == w
            })
            || (vals.iter().all(|v| ctx.tm.width(v.0) == 32) && (ret_ty == VOID || p.bits(ret_ty) == 32));
        // (Names that do not start with `__` are the C library's: their values, computed
        // here, are what the library's code is verified to compute, where it is here.)
        match if (opaque && !library) || !as_library || (!f.name.starts_with("__") && !here) {
            ""
        } else {
            &*f.name
        } {
            // A Rust method emitted by the front end. No C identifier can
            // contain the dot, and asm labels are not Rust expressions.
            name if name.starts_with("__builtin_rust.") && self.rust_body() => {
                let method = &name["__builtin_rust.".len()..];
                if method == "non_null.dangling" && vals.len() == 1 && p.rust_non_null.contains_key(&ret_ty) {
                    // core constructs an address with no allocation using
                    // Alignment::of::<T>(). Record this build-specific fact.
                    ctx.rust.non_null_dangling = true;
                    return Ok(vals[0].0);
                }
                if method == "non_null" && vals.len() == 1 && p.rust_non_null.contains_key(&ret_ty) {
                    ctx.rust_layouts.insert(ret_ty);
                    // A reference is non-null, as is the pointer required
                    // by unsafe NonNull::new_unchecked and pointer offsets.
                    let value = vals[0].0;
                    let valid = ctx.tm.nonzero(value);
                    ctx.assume(valid)?;
                    return Ok(value);
                }
                if let Some(op) = method.strip_prefix("bytes.") {
                    return self.rust_bytes_test(ctx, e, op, &vals);
                }
                if method == "deque_capacity"
                    && let &[(cap, _)] = vals.as_slice()
                {
                    // RawVec stores a UsizeNoHighBit. A zero-sized
                    // element would give capacity() a different meaning,
                    // so the Rust front end rejects those deques.
                    ctx.rust.deque_capacity = true;
                    let max = ctx.tm.konst(32, i32::MAX as u64);
                    let valid = ctx.tm.ule(cap, max);
                    ctx.assume(valid)?;
                    return Ok(cap);
                }
                if method == "deque_room"
                    && let &[(len, _), (cap, _)] = vals.as_slice()
                {
                    // Read the current descriptor, after the argument's
                    // effects. A valid deque cannot hold more elements
                    // than fit in its allocation.
                    ctx.rust.deque_push_len = true;
                    let fits = ctx.tm.ule(len, cap);
                    ctx.assume(fits)?;
                    // A full queue can reallocate and move elements. Keep
                    // this path open even with Rust panic=abort, and
                    // continue checking other paths for differences.
                    // VecDeque::is_full tests equality, including cap == 0.
                    let spare = ctx.tm.ne(len, cap);
                    if !ctx.branch(spare)? {
                        return Err(Stop::Truncated("Rust VecDeque growth (no spare capacity)".into()));
                    }
                    return Ok(void);
                }
                if method == "deque_extend" {
                    self.rust_deque_extend(ctx, args, &vals)?;
                    return Ok(void);
                }
                if method == "deque_slot"
                    && let &[(queue, _), (dst, _), ref updated @ ..] = vals.as_slice()
                {
                    let size = |i: usize| p.pointee(args[i].ty).and_then(|ty| p.size_of(ty));
                    let (Some(header), Some(width)) = (size(0), size(1)) else {
                        return self.unsupported("unknown VecDeque element or descriptor size", e);
                    };
                    // Only the successful push writes this slot. Its storage
                    // belongs to the deque, outside the descriptor. Shared
                    // array parameters cannot be overwritten during the call.
                    ctx.rust.deque_slot = true;
                    self.assume_disjoint(ctx, queue, header, dst, width)?;
                    for &borrow in &self.frames.last().unwrap().borrowed_bytes {
                        let BorrowedBytes::Array(src, n) = borrow else {
                            continue;
                        };
                        ctx.rust.deque_borrow = true;
                        for &(field, _) in updated {
                            self.assume_disjoint(ctx, src, n, field, 4)?;
                        }
                        self.assume_disjoint(ctx, src, n, dst, width)?;
                    }
                    return Ok(void);
                }
                if method == "zip_bound" && vals.len() == 1 {
                    // An unproved iterator bound leaves the model
                    // unsupported even with --rust-panic-abort.
                    let fits = ctx.tm.nonzero(vals[0].0);
                    if !ctx.implied(fits) {
                        return self.unsupported("Rust zip callback may run on an unmatched item", e);
                    }
                    return Ok(void);
                }
                if method == "zip_copy"
                    && let &[(n, _), (dst, _), (src, _), (stride, _), (width, _)] = vals.as_slice()
                {
                    if !self.env.rust_zip_copies {
                        return Ok(n);
                    }
                    // Exactly n equal-sized forward steps. In particular,
                    // an unwrap on a chunk must succeed at every step.
                    let equal = ctx.tm.eq(stride, width);
                    let Some(stride @ (1 | 2 | 4 | 8 | 16)) = ctx.tm.as_const(stride) else {
                        return self.unsupported("unknown Rust zip copy stride", e);
                    };
                    if !ctx.implied(equal) {
                        return self.unsupported("Rust zip chunk width may differ from the element size", e);
                    }
                    self.rust_copy_event(ctx, dst, src, n, stride as u32, false)?;
                    // The loop has performed all its writes. Its index
                    // and bounds are private to the generated loop.
                    return Ok(ctx.tm.konst(32, 0));
                }
                if let Some(op) = method.strip_prefix("slice.") {
                    return self.rust_slice_write(ctx, e, op, args, &vals);
                }
                if method == "is_multiple_of" && vals.len() == 2 {
                    self.divides |= division_kind(ctx.tm.width(vals[0].0), false);
                }
                if let Some((
                    field,
                    "div" | "rem" | "div_euclid" | "rem_euclid" | "div_ceil" | "saturating_div" | "next_multiple_of",
                )) = method.split_once('.')
                    && matches!(field, "value" | "wrapped" | "checked" | "strict")
                    && vals.len() == 2
                {
                    self.divides |= division_kind(ctx.tm.width(vals[0].0), vals[0].1);
                    if field == "wrapped" {
                        let nz = ctx.tm.nonzero(vals[1].0);
                        if !self.rust_guard(ctx, nz)? {
                            return Err(Stop::Unsupported("Rust division or remainder by zero may panic".into()));
                        }
                    }
                }
                if let Some((mode @ ("checked" | "strict"), op)) = method.split_once('.')
                    && let Some((value, ok)) = crate::rust::number::checked(&mut ctx.tm, op, &vals)
                {
                    if !self.rust_guard(ctx, ok)? {
                        if op == "float.clamp" {
                            return Err(Stop::Unsupported(
                                "Rust float clamp may panic on NaN or reversed bounds".into(),
                            ));
                        }
                        let op = op.strip_prefix("wide.lo.").unwrap_or(op);
                        if matches!(op, "ilog2" | "ilog10") {
                            return Err(Stop::Unsupported(format!("Rust {op} may panic on a nonpositive input")));
                        }
                        if op == "next_multiple_of" {
                            return Err(Stop::Unsupported(
                                "Rust next_multiple_of may overflow or divide by zero".into(),
                            ));
                        }
                        if matches!(op, "div_ceil" | "saturating_div") {
                            return Err(Stop::Unsupported("Rust division by zero may panic".into()));
                        }
                        if matches!(op, "div" | "rem" | "div_euclid" | "rem_euclid") {
                            return Err(Stop::Unsupported(
                                "Rust division or remainder may panic on zero or signed MIN and -1".into(),
                            ));
                        }
                        let reason = if mode == "strict" {
                            format!("Rust strict_{op} may overflow")
                        } else {
                            format!("Rust {op} may overflow with overflow checks enabled")
                        };
                        return Err(Stop::Unsupported(reason));
                    }
                    return Ok(value);
                }
                // Formatting expressions can have side effects of their own
                // before the panic call. Their failure remains unsupported.
                if matches!(method, "assert_fmt" | "panic_fmt") && vals.len() == 1 {
                    let holds = ctx.tm.nonzero(vals[0].0);
                    if !ctx.implied(holds) {
                        return Err(Stop::Unsupported(
                            if method == "panic_fmt" {
                                "a Rust panic macro may evaluate message arguments"
                            } else {
                                "Rust assertion may panic and evaluate message arguments"
                            }
                            .into(),
                        ));
                    }
                    return Ok(void);
                }
                if matches!(method, "assert" | "panic" | "wide.divisor") && vals.len() == 1 {
                    let holds = ctx.tm.nonzero(vals[0].0);
                    if !self.rust_guard(ctx, holds)? {
                        let why = match method {
                            "wide.divisor" => "Rust division or remainder by zero may panic",
                            "panic" => "a Rust panic macro may be reached",
                            _ => "Rust assertion may panic",
                        };
                        return Err(Stop::Unsupported(why.into()));
                    }
                    return Ok(void);
                }
                if method == "unwrap" && vals.len() == 1 {
                    let present = ctx.tm.nonzero(vals[0].0);
                    if !self.rust_guard(ctx, present)? {
                        return Err(Stop::Unsupported("Rust unwrap or expect may panic".into()));
                    }
                    return Ok(void);
                }
                if let Some(name) = method.strip_prefix("char.")
                    && let Some(ok) = crate::rust::character::radix_valid(&mut ctx.tm, name, &vals)
                    && !ctx.implied(ok)
                {
                    return Err(Stop::Unsupported(
                        "Rust digit conversion may panic for this radix".into(),
                    ));
                }
                // The core Unicode table lives in another object. If it is
                // still an unresolved import, an arbitrary byte at its
                // relocation address is not evidence of a mismatch.
                if method == "char.is_whitespace"
                    && self
                        .env
                        .lib_unresolved
                        .iter()
                        .any(|n| n.contains("white_space14WHITESPACE_MAP"))
                {
                    let limit = ctx.tm.konst(32, 128);
                    let ascii = ctx.tm.ult(vals[0].0, limit);
                    if !ctx.implied(ascii) {
                        return Err(Stop::Unsupported(
                            "link core's Unicode whitespace table to verify char::is_whitespace".into(),
                        ));
                    }
                }
                ctx.rust.float_minmax |= matches!(method, "float.min" | "float.max");
                ctx.rust.float_signum |= method == "float.signum";
                if let Some(v) = crate::rust::number::eval(&mut ctx.tm, method, &vals) {
                    return Ok(v);
                }
                return self.unsupported("unknown Rust numeric method", e);
            }
            "__builtin_return_address" => {
                if vals.len() != 1 || ctx.tm.as_const(vals[0].0) != Some(0) {
                    return self.unsupported("only __builtin_return_address(0) is modelled", e);
                }
                if self.frames.len() == 1
                    && let Some(lr) = self.return_address
                {
                    return Ok(lr);
                }
                return self.unsupported("__builtin_return_address in a followed call", e);
            }
            "__builtin_unreachable" => return Err(Stop::Undefined),
            // The value itself; that it may be revealed concerns only constant-time checking.
            "__cverif_declassify" if vals.len() == 1 => {
                self.declassified.push((vals[0].0, ctx.pc.clone()));
                return Ok(vals[0].0);
            }
            // Memory barriers: the `dmb ish` compilers emit for them, ordered with memory.
            "__sync_synchronize" => {
                self.fence(ctx);
                return Ok(void);
            }
            "__atomic_thread_fence" if vals.len() == 1 => {
                if ctx.tm.as_const(vals[0].0) != Some(0) {
                    self.fence(ctx);
                }
                return Ok(void);
            }
            "__atomic_signal_fence" => return Ok(void),
            // The barriers of an atomic built-in (see `c::parse::atomic_text`): those GCC and
            // clang both put where the memory order asks for one (a non-constant order is
            // taken as sequentially consistent, as GCC does).  Kinds 0 to 3 are the `dmb`s of
            // the code for cores without load-acquire / store-release (ARMv6-M, ARMv7-M);
            // kinds 4 to 6 are what GCC's code for ARMv8-M has instead: the acquire side of
            // the load (LDA, LDAEX), the release side of the store (STL, STLEX), each made by
            // that instruction (see `thumb::exec`), and the `dmb` GCC puts after a `__sync`
            // read-modify-write.
            "__cverif_fence" if vals.len() == 2 => {
                let mo = ctx.tm.as_const(vals[1].0).unwrap_or(5);
                let kind = ctx.tm.as_const(vals[0].0).unwrap_or(0);
                use crate::thumb::arch::Arch;
                let v8 = matches!(self.env.profile.arch, Some(Arch::V8MBase | Arch::V8MMain));
                let acquire = matches!(mo, 1 | 2 | 4 | 5);
                let release = matches!(mo, 3..=5);
                let wanted = match kind {
                    _ if v8 != (kind >= 4) => false,
                    // release, acq_rel, seq_cst
                    0 | 3 | 5 => release,
                    // consume, acquire, acq_rel, seq_cst
                    1 | 4 => acquire,
                    _ => mo == 5,
                };
                if wanted {
                    let name = match kind {
                        3 => FLEXIBLE_FENCE,
                        4 => "asm:acquire",
                        5 => "asm:release",
                        _ => "asm:dmb",
                    };
                    self.sys_event(ctx, name.into(), Vec::new(), false, true);
                }
                return Ok(void);
            }
            "__builtin_trap" => {
                self.event(ctx, "<trap>", Vec::new(), None, true);
                return Err(Stop::Halt);
            }
            "__builtin_bswap16" | "__builtin_bswap32" | "__builtin_bswap64" if vals.len() == 1 => {
                return Ok(ctx.tm.bswap(vals[0].0));
            }
            "__builtin_ctz" | "__builtin_ctzl" | "__builtin_ctzll" if vals.len() == 1 => {
                // Undefined for zero.
                let v = vals[0].0;
                let nz = ctx.tm.nonzero(v);
                ctx.assume(nz)?;
                let c = ctx.tm.ctz(v);
                return Ok(ctx.tm.trunc(c, 32));
            }
            "__builtin_clzl" | "__builtin_clzll" if vals.len() == 1 => {
                let v = vals[0].0;
                let nz = ctx.tm.nonzero(v);
                ctx.assume(nz)?;
                let c = ctx.tm.clz(v);
                return Ok(ctx.tm.trunc(c, 32));
            }
            "__builtin_popcount" | "__builtin_popcountl" | "__builtin_popcountll" if vals.len() == 1 => {
                let c = ctx.tm.popcount(vals[0].0);
                return Ok(ctx.tm.trunc(c, 32));
            }
            "__builtin_parity" | "__builtin_parityl" | "__builtin_parityll" if vals.len() == 1 => {
                let b = ctx.tm.parity(vals[0].0);
                return Ok(ctx.tm.zext(b, 32));
            }
            "__builtin_ffsl" | "__builtin_ffsll" | "ffsll" if vals.len() == 1 => {
                return Ok(ffs(&mut ctx.tm, vals[0].0));
            }
            "__builtin_clrsb" | "__builtin_clrsbl" | "__builtin_clrsbll" if vals.len() == 1 => {
                return Ok(clrsb(&mut ctx.tm, vals[0].0));
            }
            "__builtin_llabs" | "__builtin_imaxabs" | "llabs" | "imaxabs"
                if vals.len() == 1 && ctx.tm.width(vals[0].0) == 64 =>
            {
                let v = vals[0].0;
                let min = ctx.tm.konst(64, 1 << 63);
                let ok = ctx.tm.ne(v, min);
                self.no_overflow(ctx, ok)?;
                let z = ctx.tm.konst(64, 0);
                let neg = ctx.tm.slt(v, z);
                let n = ctx.tm.neg(v);
                return Ok(ctx.tm.ite(neg, n, v));
            }
            n if (n.starts_with("__builtin_rotateleft") || n.starts_with("__builtin_rotateright"))
                && vals.len() == 2 =>
            {
                let (v, by) = (vals[0].0, vals[1].0);
                let w = ctx.tm.width(v);
                let by = ctx.tm.resize(by, w, false);
                let m = ctx.tm.konst(w, w as u64 - 1);
                let k = ctx.tm.and(by, m);
                let nk = ctx.tm.neg(k);
                let back = ctx.tm.and(nk, m);
                let (k, back) = if n.contains("left") { (k, back) } else { (back, k) };
                let hi = ctx.tm.shl(v, k);
                let lo = ctx.tm.lshr(v, back);
                return Ok(ctx.tm.or(hi, lo));
            }
            // A string constant searched for a known character: a hosted program's
            // compiler does the search.
            "strchr" if vals.len() == 2 && self.library_call(ctx, f) => {
                let known = (self.literal(ctx, vals[0].0).and_then(c_str))
                    .map(|s| s.to_vec())
                    .or_else(|| self.constant_string(ctx, vals[0].0));
                if let Some(s) = known
                    && let Some(c) = ctx.tm.as_const(vals[1].0)
                {
                    return Ok(match strchr_index(&s, c) {
                        Some(i) => {
                            // (A pointer into the string, which is not a null pointer.)
                            let at = ctx.tm.add_const(vals[0].0, i as u64);
                            let ok = ctx.tm.nonzero(at);
                            ctx.assume(ok)?;
                            at
                        }
                        None => ctx.tm.konst(32, 0),
                    });
                }
            }
            "__builtin_ffs" if vals.len() == 1 => {
                // One plus the index of the lowest set bit; zero for zero.
                let v = vals[0].0;
                let c = ctx.tm.ctz(v);
                let c1 = ctx.tm.add_const(c, 1);
                let z = ctx.tm.konst(32, 0);
                let nz = ctx.tm.nonzero(v);
                return Ok(ctx.tm.ite(nz, c1, z));
            }
            "memset" | "memcpy" | "memmove" if vals.len() == 3 => 'inline: {
                if &*f.name == "memset" && self.pending_malloc.is_some() && self.fold_zero_fill(ctx, f, &vals)? {
                    return Ok(vals[0].0);
                }
                // With a known length these are plain memory effects (the compiler may expand them inline).
                // (A length that is a choice made by a merged region is one length on each
                // side of it.)
                let len = ctx.settle(vals[2].0)?;
                // (Whether the block is at a fixed address is asked only for a long one.)
                if let Some(n) = ctx.unique_value(len)
                    && (n <= MAX_MEM_INLINE
                        || (n <= MAX_MEM_FIXED
                            && ctx.unique_value(vals[0].0).is_some()
                            && (&*f.name == "memset" || ctx.unique_value(vals[1].0).is_some())))
                {
                    let dst = vals[0].0;
                    // A known partial overlap (e.g. 55 bytes from p+9 to p)
                    // cannot be expanded as a snapshot of the source bytes.
                    // The built-in leaves this path undefined (C11 7.24.2.1).
                    // For an ordinary freestanding call keep the event so its
                    // arguments are checked against the actual call (#278).
                    if &*f.name == "memcpy" && !no_partial_overlap(ctx, dst, vals[1].0, n as u32) {
                        if self.memory_builtin_on(ctx, f) {
                            return Err(Stop::Undefined);
                        }
                        break 'inline;
                    }
                    if n > 0 {
                        // A null pointer is no argument of the library's function: "if an
                        // argument to a function has an invalid value (such as [...] a null
                        // pointer [...]), the behavior is undefined" (C11 7.1.4p1, which
                        // 7.24.1p2 keeps for these).  The compiler whose built-in the
                        // function is takes it so: GCC drops a test of the pointer that
                        // follows the call, and where it makes `calloc` of a `malloc` and
                        // the `memset` of the new block, it stores nothing where the block
                        // is null, also on a path that reaches the `memset` (through a call
                        // that reports the failure and returns).  So the path on which one
                        // of the pointers is null is undefined, like one that stores through
                        // a null pointer (`deref_nonnull`), where the call is the built-in's
                        // (`memory_builtin_on`): the source's fill of 8 bytes at address 0
                        // was a store the binary does not make, a difference.  Only for a
                        // count that is not zero, which is what every edition of the
                        // standard leaves undefined, and not for a pointer into a local,
                        // which is not null (asked of the others only: the answer may rest
                        // on a reading of the build).
                        for a in [Some(dst), (&*f.name != "memset").then_some(vals[1].0)] {
                            let Some(a) = a.filter(|&a| ctx.tm.width(a) == 32 && ctx.region(a).is_none()) else {
                                continue;
                            };
                            let ok = ctx.tm.nonzero(a);
                            if !ctx.tm.is_true(ok) && self.memory_builtin_on(ctx, f) {
                                ctx.assume(ok)?;
                            }
                        }
                        // Both ranges lie in the objects their pointers point into (#81).
                        let nk = ctx.tm.konst(32, n);
                        self.range_in_object(ctx, dst, nk)?;
                        if &*f.name != "memset" {
                            self.range_in_object(ctx, vals[1].0, nk)?;
                        }
                        // For a copy into a private local, the library model
                        // must establish separation before the binary has
                        // given the destination a slot (#308). A source read
                        // too large for an exposed local must miss it entirely
                        // (C11 7.24.1p1). whole_object_access leaves these
                        // cases open in general, notably for writes through
                        // a pointer a callee returned.
                        let src = vals[1].0;
                        if &*f.name == "memcpy"
                            && ctx.tm.width(src) == 32
                            && ctx.region(src).is_none()
                            && let Some(base) = ctx.region(dst)
                            && !self.mem.exposed.iter().any(|e| e.base == base)
                        {
                            for e in &self.mem.exposed {
                                if e.dyn_size.is_none()
                                    && e.size > 0
                                    && u64::from(e.size) < n
                                    && ctx.may_point_into(src, e)
                                {
                                    self.assume_disjoint(ctx, src, n as u32, e.base, e.size)?;
                                }
                            }
                        }
                        // (Neither wraps around the end of the address space, as no object
                        // does: the library's contract has it, `verify::qualify`, like a
                        // load or a store of the bytes, `no_wrap`.  A `memmove` that chooses
                        // its direction by comparing the pointers is the library's on
                        // these blocks only.)
                        for a in [Some(dst), (&*f.name != "memset").then_some(vals[1].0)] {
                            if let Some(a) = a.filter(|&a| ctx.tm.width(a) == 32) {
                                self.no_wrap(ctx, a, n as u32, None);
                            }
                        }
                        if self.not_const_object(ctx, dst, n as u32) {
                            return Err(Stop::Undefined);
                        }
                        if ctx.tm.width(dst) == 32 && ctx.region(dst).is_none() && self.library_call(ctx, f) {
                            let len = ctx.tm.konst(32, n);
                            self.sealed_apart(ctx, dst, len);
                        }
                    }
                    let name = match &*f.name {
                        "memset" => "memset",
                        "memcpy" => "memcpy",
                        _ => "memmove",
                    };
                    self.inline_mem.push((self.events.len(), name, n));
                    if &*f.name == "memset" {
                        let byte = ctx.tm.trunc(vals[1].0, 8);
                        mem_fill(ctx, &mut self.mem, dst, byte, n as u32);
                    } else {
                        self.copy(ctx, dst, vals[1].0, n as u32);
                    }
                    return Ok(dst);
                }
            }
            // A string literal copied, or formatted alone (see `literal_copy`).
            "strcpy" | "strcat" | "sprintf" | "snprintf" if self.library_call(ctx, f) => {
                if let Some(r) = self.literal_copy(ctx, &f.name, &vals) {
                    return Ok(r);
                }
                // (Or appended to a string whose length the path does not show.)
                if let Some(r) = self.literal_append(ctx, fid, e, args, &vals)? {
                    return Ok(r);
                }
            }
            // Library string functions on string literals have a value known at compile time.
            // (The library's functions: a freestanding program's `strlen` is a function like
            // another, and code that returns 3 for its call on "abc" has not called it.)
            "strlen" if vals.len() == 1 && self.library_call(ctx, f) => {
                if let Some(s) = self.literal(ctx, vals[0].0)
                    && let Some(s) = c_str(s)
                {
                    let v = ctx.tm.konst(32, s.len() as u64);
                    self.folded.push(("strlen", v));
                    return Ok(v);
                }
                if rust_strlen {
                    if self.env.lib_unresolved.contains("strlen") {
                        return self.unsupported("Rust CStr::from_ptr needs the linked code of strlen", e);
                    }
                    // Even an empty CStr borrows its terminator. Restrict
                    // only paths that reach the unsafe constructor.
                    ctx.rust.cstr_ptr = true;
                    let valid = ctx.tm.nonzero(vals[0].0);
                    ctx.assume(valid)?;
                }
            }
            "strcmp" if vals.len() == 2 && self.library_call(ctx, f) => {
                if let (Some(a), Some(b)) = (self.literal(ctx, vals[0].0), self.literal(ctx, vals[1].0))
                    && let (Some(a), Some(b)) = (c_str(a), c_str(b))
                {
                    let v = compare_result(ctx, a, b);
                    self.folded.push(("strcmp", v));
                    return Ok(v);
                }
                // A string compared with the empty string: what the compiler of a hosted program
                // computes in place of the call, the first byte of the other (negated when the
                // empty string is the first argument): `strcmp(s, "") != 0` is `s[0] != 0`.
                // The magnitude of the result is the library's to choose (C11 7.24.4.2 gives
                // only its sign), so the binary that makes the call is given the same value
                // under the named assumption that the library computes it so, as GCC and
                // LLVM do (see `verify::model_value_call`).
                if f.body.is_none()
                    && let Some(empty_first) = self.empty_operand(ctx, vals[0].0, vals[1].0)
                {
                    let other = if empty_first { vals[1].0 } else { vals[0].0 };
                    let c = self.read(ctx, other, 1);
                    let z = ctx.tm.konst(8, 0);
                    ctx.library_values.insert(STRCMP_EMPTY);
                    return Ok(if empty_first {
                        byte_difference(ctx, z, c)
                    } else {
                        byte_difference(ctx, c, z)
                    });
                }
            }
            "memcmp" if vals.len() == 3 && self.library_call(ctx, f) => {
                if let Some(n) = ctx.tm.as_const(vals[2].0)
                    && let (Some(a), Some(b)) = (self.literal(ctx, vals[0].0), self.literal(ctx, vals[1].0))
                    && let (Some(a), Some(b)) = (a.get(..n as usize), b.get(..n as usize))
                {
                    let v = compare_result(ctx, a, b);
                    self.folded.push(("memcmp", v));
                    return Ok(v);
                }
                // One byte: what a hosted program's compiler expands the call to.
                if ctx.tm.as_const(vals[2].0) == Some(1) {
                    let a = self.read(ctx, vals[0].0, 1);
                    let b = self.read(ctx, vals[1].0, 1);
                    return Ok(byte_difference(ctx, a, b));
                }
            }
            "__builtin_clz" | "__builtin_clzl" if vals.len() == 1 => {
                let v = vals[0].0;
                let nz = ctx.tm.nonzero(v);
                ctx.assume(nz)?;
                return Ok(ctx.tm.clz(v));
            }
            "__builtin_clzll" if vals.len() == 1 => {
                let v = vals[0].0;
                let nz = ctx.tm.nonzero(v);
                ctx.assume(nz)?;
                return Ok(clz64(ctx, v));
            }
            "__builtin_ctz" | "__builtin_ctzl" | "__builtin_ctzll" if vals.len() == 1 => {
                let v = vals[0].0;
                let nz = ctx.tm.nonzero(v);
                ctx.assume(nz)?;
                return Ok(ctz(ctx, v));
            }
            "__builtin_ffs" | "__builtin_ffsl" if vals.len() == 1 => {
                let v = vals[0].0;
                let nz = ctx.tm.nonzero(v);
                let t = ctz(ctx, v);
                let t1 = ctx.tm.add_const(t, 1);
                let zero = ctx.tm.konst(32, 0);
                return Ok(ctx.tm.ite(nz, t1, zero));
            }
            "__builtin_popcount" | "__builtin_popcountl" | "__builtin_popcountll" if vals.len() == 1 => {
                return Ok(popcount(ctx, vals[0].0));
            }
            // What a hosted program's compiler computes in place of the call.
            "isdigit" | "isascii" | "toascii" | "ffs" | "ffsl" if vals.len() == 1 && self.library_call(ctx, f) => {
                if let Some(v) = library_value(ctx, &f.name, vals[0].0) {
                    return Ok(v);
                }
            }
            "__builtin_isdigit" | "__builtin_isascii" | "__builtin_toascii" if vals.len() == 1 => {
                if let Some(v) = library_value(ctx, &f.name["__builtin_".len()..], vals[0].0) {
                    return Ok(v);
                }
            }
            "__builtin_fabsf" | "__builtin_fabs" | "__builtin_fabsl" | "fabsf" | "fabs" | "fabsl"
                if vals.len() == 1 && p.is_float(ret_ty) && ctx.tm.width(vals[0].0) == p.bits(ret_ty) =>
            {
                if let Some(v) = self.c11_call(ctx, &f.name, &[vals[0].0])? {
                    return Ok(v);
                }
                return Ok(crate::fp::fabs(&mut ctx.tm, vals[0].0));
            }
            // The floating-point classification built-ins (newlib's `signbit`, `isinf`, `isnan`,
            // `isfinite`), on the bits of the IEEE 754 value, which is what they test:
            // `signbit` the sign bit (C11 7.12.3.6: nonzero exactly when it is set, the
            // nonzero value being the implementation's: GCC's code gives the bit in place,
            // clang's 1, see `Program::signbit_is_one`); `isinf_sign` -1 for -inf, 1 for
            // +inf, 0 otherwise (GCC's manual); `isinf`, `isnan`, `isfinite` 1 or 0 (C11
            // 7.12.3 asks for nonzero; both compilers compute a comparison, 0 or 1).  The
            // argument is a float or a double as written (the parser picks the built-in of
            // its type), so no conversion changes what is tested.
            "__builtin_signbitf"
            | "__builtin_signbit"
            | "__builtin_isinf_signf"
            | "__builtin_isinf_sign"
            | "__builtin_isinff"
            | "__builtin_isinf"
            | "__builtin_isnanf"
            | "__builtin_isnan"
            | "__builtin_isfinitef"
            | "__builtin_isfinite"
                if vals.len() == 1
                    && p.bits(ret_ty) == 32
                    && f.ty.params.first().is_some_and(|&t| p.is_float(t))
                    && ctx.tm.width(vals[0].0) == p.bits(f.ty.params[0]) =>
            {
                let x = vals[0].0;
                let w = ctx.tm.width(x);
                let fmt = crate::fp::Fmt::of(w);
                let sign = ctx.tm.extract(x, w - 1, 1);
                let mag = crate::fp::fabs(&mut ctx.tm, x);
                let inf = ctx.tm.konst(w, fmt.inf());
                let is_inf = ctx.tm.eq(mag, inf);
                let (zero, one) = (ctx.tm.konst(32, 0), ctx.tm.konst(32, 1));
                // (The nonzero value is the choice of the compiler of the code that is
                // running: its unit's.)
                let signbit_is_one = || {
                    let fid = self.frames.last().map(|f| f.func as usize)?;
                    let u = (p.func_def_unit.get(fid).copied().flatten()).or_else(|| p.func_unit.get(fid).copied())?;
                    p.signbit_is_one(u as usize)
                };
                return Ok(match &*f.name {
                    "__builtin_signbitf" | "__builtin_signbit" => {
                        let Some(one) = signbit_is_one() else {
                            return Err(Stop::Unsupported(
                                "__builtin_signbit: its nonzero value is the compiler's choice (GCC's code gives the \
                                 sign bit in place, clang's 1) and the compiler that built the unit is not known: \
                                 name it with --compiler"
                                    .into(),
                            ));
                        };
                        if one {
                            return Ok(ctx.tm.zext(sign, 32));
                        }
                        let bit = ctx.tm.konst(32, 1 << 31);
                        ctx.tm.ite(sign, bit, zero)
                    }
                    "__builtin_isinf_signf" | "__builtin_isinf_sign" => {
                        let m1 = ctx.tm.konst(32, 0xffff_ffff);
                        let s = ctx.tm.ite(sign, m1, one);
                        ctx.tm.ite(is_inf, s, zero)
                    }
                    "__builtin_isinff" | "__builtin_isinf" => ctx.tm.zext(is_inf, 32),
                    "__builtin_isnanf" | "__builtin_isnan" => {
                        let n = crate::fp::is_nan(&mut ctx.tm, x);
                        ctx.tm.zext(n, 32)
                    }
                    _ => {
                        let finite = ctx.tm.ult(mag, inf);
                        ctx.tm.zext(finite, 32)
                    }
                });
            }
            // `<math.h>` functions that are IEEE operations (`sqrt`, `fma`, `fmin`, `trunc`,
            // `copysign`, ...).
            name if p.is_float(ret_ty) && crate::fp::math_signature(name).is_some() => {
                let args: Vec<T> = vals.iter().map(|v| v.0).collect();
                if let Some(v) = self.c11_call(ctx, name, &args)? {
                    return Ok(v);
                }
                if let Some(v) = crate::fp::math_call(&mut ctx.tm, name, &args) {
                    return Ok(v);
                }
            }
            "__builtin_abs" | "__builtin_labs" | "abs" | "labs" if vals.len() == 1 => {
                let v = vals[0].0;
                let min = ctx.tm.konst(32, 1 << 31);
                let ok = ctx.tm.ne(v, min);
                self.no_overflow(ctx, ok)?;
                let z = ctx.tm.konst(32, 0);
                let neg = ctx.tm.slt(v, z);
                let n = ctx.tm.neg(v);
                return Ok(ctx.tm.ite(neg, n, v));
            }
            _ => {}
        }
        // (A function declared `noreturn` that returns is undefined: what the declaration
        // says of the source.  The library's `abort` without that declaration is the
        // library's meaning of the name, which needs its code.)
        // (`here`: no function of that list is one the program's own definition stands
        // for, so this is `library_here` as `CEnv::noreturn_by_name` asks it.)
        // (Declared so: this function, not another of its name, `Program::is_noreturn`.)
        let by_name = NORETURN.contains(&&*f.name) && here && !p.is_noreturn(fid);
        let noreturn = by_name || p.is_noreturn(fid);
        let twice = RETURNS_TWICE.contains(&&*f.name) || p.returns_twice.contains(&f.name);
        self.pending_library |= by_name;
        self.fp_sig(&f.ty);
        // A compiler may omit a call along a path where it returns immediately. A known
        // result derived from the source body also lets us compare the call if it remains.
        if opaque
            && !library
            && !noreturn
            && !twice
            && !self.env.replaceable.get(fid as usize).copied().unwrap_or(false)
            && (self.same_unit(fid) || PURE_WRITES_NOTHING.iter().any(|entry| entry.0 == &*f.name))
            && self.env.writes_no_memory(fid as usize)
            && let Some(value) = self.early_value(ctx, fid, args)?
        {
            self.pending_pure = true;
            self.pending_borrow = vec![true; vals.len()];
            self.event(ctx, &f.name, vals, None, false);
            self.note_callbacks(args, 0);
            let event = self.events.last_mut().expect("the call event");
            event.can_elide = true;
            event.ret = Some((value, p.is_signed(ret_ty)));
            return Ok(value);
        }
        if let Some(size) = p.base_result_buffer(ret_ty)
            && !noreturn
        {
            // A larger structure comes back through memory: the caller passes the address of a
            // temporary as a hidden first argument and the callee fills it in.  The temporary is
            // reachable by the callee for the duration of this call only.
            let t = self.temp(ctx, "ret");
            // A loop step can reuse the symbolic name of the previous result slot. This
            // call starts with unwritten result storage regardless of the previous contents.
            self.mem.private.remove(&t);
            self.objs.insert(t, (size, format!("&tmp.ret#{}", self.temps)));
            // (Aligned as its type requires, which may be less than a word.)
            self.obj_aligns.insert(t, p.align_of(ret_ty).clamp(1, 8));
            let mut vals = vals;
            vals.insert(0, (t, false));
            self.pending_masks.iter_mut().for_each(|m| m.0 += 1);
            self.pending_fp.groups.insert(0, (1, None));
            self.pending_borrow.insert(0, true);
            self.event(ctx, &f.name, vals, None, false);
            self.note_callbacks(args, 1);
            self.events.last_mut().expect("the call event").builtin = f.builtin;
            self.escaped.retain(|&b| b != t);
            self.objs.remove(&t);
            return Ok(t);
        }
        // The ranges the C library's `memcpy`, `memmove`, `memset` and `strncpy` access lie in
        // the objects their pointers point into (see `range_in_object`; `strncpy` writes
        // exactly `n` characters, C11 7.24.2.4, and reads its source only up to a null
        // character, so only its destination is bounded so).
        if (f.body.is_none() || library)
            && here
            && as_library
            && vals.len() == 3
            && matches!(&*f.name, "memcpy" | "memmove" | "memset" | "strncpy")
            && self.hosted_program(ctx)
        {
            self.pending_library = true;
            let len = vals[2].0;
            self.range_in_object(ctx, vals[0].0, len)?;
            if matches!(&*f.name, "memcpy" | "memmove") {
                self.range_in_object(ctx, vals[1].0, len)?;
            }
        }
        let ret = self.event_ret(e, ret_ty)?.filter(|_| !noreturn);
        // What the C library promises about the result, which a compiler of a hosted
        // program relies on whoever provides the function: the formatted length.
        // (Whoever provides the function, a hosted compiler relies on it: only where the call
        // reaches code verified against that, see `verify::library_meaning`.)
        let at_least = match (&*f.name, here) {
            ("sprintf", true) if self.library_call(ctx, f) => vals.get(1),
            ("snprintf", true) if self.library_call(ctx, f) => vals.get(2),
            _ => None,
        }
        .and_then(|fmt| self.literal(ctx, fmt.0))
        .map(printf_min_len);
        self.pending_library |= at_least.is_some();
        // These return their first argument.
        let returns_dest = ((!opaque || library) && here)
            .then(|| match (&*f.name, vals.len()) {
                ("memcpy" | "memmove" | "memset" | "strncpy" | "strncat", 3) | ("strcpy" | "strcat", 2)
                    if self.library_call(ctx, f) =>
                {
                    Some(vals[0].0)
                }
                _ => None,
            })
            .flatten()
            // A freestanding program's `memcpy`, `memmove` and `memset` (not defined in its
            // sources) return their destination too, as an assumption the results name (#42).
            // The C standard says so of the hosted library only (C11 7.24.2.1, 7.24.2.2,
            // 7.24.6.1), but GCC and clang require these functions of a freestanding
            // environment as well, with their standard meaning (GCC's manual, "Standards":
            // "GCC requires the freestanding environment provide memcpy, memmove, memset and
            // memcmp"), and rely on it there: GCC at -Os -ffreestanding reads through the
            // value `memcpy` returned where the source reads its destination.  Sound under
            // that assumption: the source's call then returns its first argument.
            .or_else(|| {
                let name = match &*f.name {
                    "memcpy" => FREESTANDING_MEMCPY,
                    "memmove" => FREESTANDING_MEMMOVE,
                    "memset" => FREESTANDING_MEMSET,
                    _ => return None,
                };
                let library = f.body.is_none()
                    && here
                    && vals.len() == 3
                    && vals.iter().all(|v| ctx.tm.width(v.0) == 32)
                    && !self.library_call(ctx, f);
                library.then(|| {
                    ctx.library_values.insert(name);
                    vals[0].0
                })
            })
            // A function of the program that is compared as a call returns what its source
            // says: where that is plainly one of its parameters, the caller's compiler knew.
            // (Read from the function's own returns, through no call it makes.  Of a call
            // read as the library's function, `library`, this is the body's answer where
            // the library's function has none above: the result then rests on the program's
            // definition being the library's, `Ctx::library_used`, which says it.)
            .or_else(|| {
                // (Not of a definition the linker may replace: the one that runs may differ.)
                let fixed = !self.env.replaceable.get(fid as usize).copied().unwrap_or(false);
                let k = (opaque && fixed).then(|| p.returns_param(fid)).flatten()?;
                vals.get(k).filter(|v| ctx.tm.width(v.0) == 32).map(|v| v.0)
            });
        if opaque
            && !twice
            // (a definition the linker may replace says nothing about the one that runs)
            && !self.env.replaceable.get(fid as usize).copied().unwrap_or(false)
            && args.len() == vals.len()
            && let Some(b) = self.env.borrowed.get(fid as usize)
            && b.len() == vals.len()
        {
            // The callee's own source shows which pointers it does not keep; the caller's
            // compiler may have relied on that.
            // (Read through the calls the callee makes, each as the function it is read
            // as: `borrow::LibraryNames`.  Where nothing says whether the program is
            // hosted and that changes what is said of this callee, the path says that it
            // was read as a hosted program's.)
            self.pending_borrow = b.clone();
            ctx.hosted_guessed |= self.env.borrowed_guessed.get(fid as usize).copied().unwrap_or(false);
            // (And where it says less than the bodies alone, the calls the callee makes
            // being taken either way, a difference found with it is one of that way of
            // taking them: `verify::verify_calls`.)
            if let Some(through) = self.env.borrowed_through.get(fid as usize).filter(|t| !t.is_empty()) {
                let mut noted = (self.env.borrowed_by_reading.lock()).unwrap_or_else(|e| e.into_inner());
                noted.extend(through);
            }
        }
        // A pure function of the C library called again with the same arguments, nothing
        // stored and nothing else called since: the value of the first call (see
        // `PURE_LIBRARY`).  (Also the program's own `strlen`, which callers compiled for a
        // hosted program take for the library's: see `CEnv::is_library`.)
        let pure = ((f.body.is_none() || library) && here && as_library && !noreturn)
            .then(|| PURE_LIBRARY.iter().find(|x| x.0 == &*f.name))
            .flatten()
            .filter(|_| self.library_call(ctx, f));
        let own_pure = self.own_pure(fid, opaque, library, twice || noreturn);
        let again = (pure.is_some() || own_pure)
            .then(|| self.pure_again(ctx, &f.name, own_pure.then_some(fid), &vals))
            .flatten();
        let pure_args: Vec<T> = vals.iter().map(|v| v.0).collect();
        let allocator = self.allocation_call(ctx, f, &pure_args);
        self.pending_library |= allocator.is_some();
        let r = match again {
            Some(r) => {
                if let Some(&(_, what)) = pure {
                    ctx.library_values.insert(what);
                }
                self.pending_library = false;
                Some(r)
            }
            None => {
                // `memcpy`, `memmove`, `memset` and `strncpy` write their destination range
                // and nothing else (C11 7.24.2.1, 7.24.2.2, 7.24.6.1, 7.24.2.4: `strncpy`
                // writes exactly `n` characters, the copied ones and then null characters
                // up to `n`): what a hosted program's compiler relies on (GCC keeps a value
                // loaded before such a call: OneKey's `is_sorted` keeps `json->buffer` across
                // `strncpy` into a local).
                // (Only for a destination in a local, which `escapes` makes unknown: world
                // memory is then not changed at all.  A range of world memory made unknown
                // would be sound too, but every later read would have to be placed against
                // it, which costs more than it gains.)
                if (!opaque || library)
                    && here
                    && vals.len() == 3
                    && matches!(&*f.name, "memcpy" | "memmove" | "memset" | "strncpy")
                    && vals.iter().all(|v| ctx.tm.width(v.0) == 32)
                    && ctx.region(vals[0].0).is_some()
                    && self.library_call(ctx, f)
                {
                    self.pending_range = Some((vals[0].0, Some(vals[2].0)));
                } else if !opaque
                    && here
                    && let Some(fmt) = self.string_into_local(ctx, f, &vals)
                {
                    // The C library's string copies, concatenations and formatting into a
                    // local write in that local only, from its destination on (see
                    // `string_into_local`): world memory is as it was (KeepKey's
                    // `dsConfirm` keeps a global it loaded before `strncat` into a local).
                    if fmt {
                        ctx.library_values.insert(PRINTF_INTO_LOCAL);
                    }
                    self.pending_range = Some((vals[0].0, None));
                } else if (!opaque || library)
                    && here
                    && vals.len() == 3
                    && matches!(&*f.name, "memcpy" | "memmove" | "memset" | "strncpy")
                    && vals.iter().all(|v| ctx.tm.width(v.0) == 32)
                    && self.library_call(ctx, f)
                {
                    // Into memory of the world: what it cannot reach keeps its value (see
                    // `keep_statics`; `strncpy` writes exactly its `n` bytes, as above).
                    self.pending_world = Some((vals[0].0, vals[2].0));
                    // A destination formed by a step forward lies above its operand (see
                    // `forward`): `memcpy(p + 3, s, n)` cannot reach `p[0]`.
                    let dst = vals[0].0;
                    let found: Vec<T> = (self.forward.iter()).filter(|f| f.1 == dst).map(|f| f.0).collect();
                    for root in found {
                        let ok = ctx.tm.ule(root, dst);
                        if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                            ctx.ub.push(ok);
                        }
                    }
                } else if !opaque
                    && here
                    && let Some((range, fmt)) = self.string_into_world(ctx, f, args, &vals)
                {
                    // A string copy, concatenation or formatting call into memory of the world
                    // writes only in a range of it (see `string_into_world`): what the path
                    // stored or loaded outside it keeps its value (clang keeps a count it
                    // loaded across `strncpy` into an element of an array beside it).
                    if fmt {
                        ctx.library_values.insert(PRINTF_INTO_LOCAL);
                    }
                    self.pending_string = Some(range);
                }
                // Of a character argument the C library converts, only the byte it is
                // converted to is compared (see `byte_arg`).
                if (f.body.is_none() || library)
                    && here
                    && as_library
                    && let Some(i) = byte_arg(&f.name, vals.len())
                    && !self.pending_masks.iter().any(|m| m.0 == i)
                    && self.library_call(ctx, f)
                {
                    self.pending_library = true;
                    self.pending_masks.push((i, 0xff));
                }
                // A pure function writes no memory at all (see `PURE_WRITES_NOTHING`).
                if let Some(&(name, _)) = pure
                    && let Some(&(_, what)) = PURE_WRITES_NOTHING.iter().find(|x| x.0 == name)
                {
                    self.pending_pure = true;
                    ctx.library_values.insert(what);
                    // Nor does it keep a pointer it is given, unless it returns one: a pointer
                    // outlives the call only stored in memory or returned.  So a local it is
                    // handed is reachable by this call only, not by later ones (GCC knows the
                    // same of these built-ins and frees the local's storage, or tail-calls,
                    // after the call: Trezor's `parse_boardloader_capabilities`, #48).
                    if !matches!(p.ty(ret_ty), Type::Ptr(_)) {
                        self.pending_borrow = vec![true; vals.len()];
                    }
                } else if opaque
                    && !library
                    && !self.env.replaceable.get(fid as usize).copied().unwrap_or(false)
                    && (self.same_unit(fid) || PURE_WRITES_NOTHING.iter().any(|x| x.0 == &*f.name))
                    && self.env.writes_no_memory(fid as usize)
                {
                    // A function of the program whose source writes no memory (see
                    // `results::writes_nothing`): the caller's compiler may have seen that and
                    // kept a value it loaded before the call.  The caller's proof rests on the
                    // callee being its source, as for every call compared as a call.  (Only
                    // for a callee defined in the caller's translation unit, or one with the
                    // name of a C library function the compiler knows writes nothing, such as
                    // the program's own `memcmp`, which GCC treats as its built-in in every
                    // unit (MicroPython's `qstr_find_strn` keeps `pool->lengths` across its
                    // calls): a compiler that sees neither assumes a callee may write
                    // anything, and the memory kept across such calls cost more proofs, in
                    // budget, than it gained.  Which of the two applies only decides when the
                    // fact is used; what makes it true is the callee's source, whose code
                    // stands for it as for every call compared as a call.)
                    // (And only where the answer is one of every way of taking the calls
                    // the callee makes: one that calls the program's own `memset` writes
                    // what the library's `memset` does where that call is the library's,
                    // whatever the body of the program's says, `CEnv::writes_no_memory`.)
                    self.pending_pure = true;
                } else if let Some(locals) = self.written_locals(ctx, fid, opaque && !library && !twice, args, &vals) {
                    // A function of the program whose source stores only through pointer
                    // parameters that are given locals of the caller here.
                    self.pending_locals = Some(locals);
                }
                // (Every meaning given above is the library's: the binary's call rests on the
                // code it reaches, see `verify`.)
                self.pending_library |= self.pending_range.is_some()
                    || self.pending_world.is_some()
                    || self.pending_string.is_some()
                    || self.pending_pure && pure.is_some()
                    || (returns_dest.is_some() && !opaque && here);
                let member = if !self.rust_body()
                    && self.pending_world.is_some()
                    && matches!(&*f.name, "memcpy" | "memmove")
                    && vals.len() == 3
                    && args.len() == 3
                    && ctx.tm.as_const(vals[2].0).is_none()
                {
                    self.copy_member(ctx, &args[0], vals[0].0, dst_root)
                } else {
                    None
                };
                // A call of an output function that writes nothing: one the binary may leave
                // out, and that changes no memory (see `silent_output`).
                let silent = !noreturn && !twice && self.silent_output(ctx, &f.name, &vals);
                self.pending_pure |= silent;
                // (A function of the program whose source writes no memory, compared as a
                // call: see the quotient below.)
                let quiet = opaque
                    && !library
                    && !twice
                    && !noreturn
                    && !self.env.replaceable.get(fid as usize).copied().unwrap_or(false)
                    && self.env.writes_no_memory(fid as usize);
                if &*f.name == "free" && !indirect && !twice && !noreturn {
                    self.pending_free = self.hosted_free(ctx, f, &pure_args);
                }
                let malloc = allocator == Some("malloc")
                    && !indirect
                    && !f.opaque
                    && !twice
                    && !noreturn
                    && !self.env.canon.contains_key("malloc")
                    && self.builtins_off().0 & alloc_builtin("malloc") == 0;
                let block = self.private_block(ctx, malloc, &pure_args);
                let mut r = self.event(ctx, &f.name, vals, ret, noreturn);
                self.note_callbacks(args, 0);
                if let Some(block) = block {
                    self.defer_heap_stores(ctx, malloc, block);
                } else if malloc
                    && let Some(base) = r
                    && let Some(size) = ctx.tm.as_const(pure_args[0])
                {
                    self.private_malloc = Some((base, size as u32));
                }
                let event = self.events.last_mut().expect("the call event");
                event.copy_member = member;
                event.can_elide |= silent;
                // (A call of the compiler's built-in, not of the program's function of the
                // name: see `Event::builtin`.)
                event.builtin = f.builtin;
                if opaque {
                    event.origin = Some((fid, e.loc));
                    // Keep the call, its argument checks and the dependency on the
                    // callee's proof. Both executions get the same quotient (#227).
                    if quiet && let Some(q) = quotient_result(ctx, p, f, args, &pure_args) {
                        event.ret = Some((q, false));
                        r = Some(q);
                    }
                }
                if pure.is_some() || own_pure {
                    let counts = (self.mem.stores, self.mem.private_stores.clone());
                    self.pure_calls.push((self.events.len() - 1, counts.0, counts.1));
                }
                r
            }
        };
        if noreturn {
            return Err(Stop::Halt);
        }
        if let (Some(name), Some(r)) = (allocator, r) {
            self.allocation_result(ctx, name, &pure_args, r)?;
            if name == "malloc" && self.env.trial_calloc.is_some_and(|k| k + 1 == self.events.len()) {
                self.pending_malloc = Some((self.observed(), self.world_loads));
            }
        }
        // (What the library promises of the alignment of a new block: #261.)
        if let Some(r) = r.filter(|_| again.is_none()) {
            self.allocation_alignment(ctx, f, &pure_args, r)?;
        }
        // The C library's searches return a null pointer or a pointer into what they search
        // (see `searched_at`).
        let r = match r {
            Some(r)
                if pure.is_some()
                    && again.is_none()
                    && self.search_split
                    && matches!((&*f.name, pure_args.len()), ("strchr" | "strrchr", 2) | ("memchr", 3))
                    && matches!(p.ty(ret_ty), Type::Ptr(_))
                    && ctx.tm.width(r) == 32
                    && pure_args.iter().all(|&v| ctx.tm.width(v) == 32) =>
            {
                Some(self.searched_at(ctx, &f.name, args, &pure_args)?)
            }
            r => r,
        };
        if let (Some(dest), Some(r)) = (returns_dest, r)
            && ctx.tm.width(r) == 32
        {
            let same = ctx.tm.eq(r, dest);
            ctx.assume(same)?;
        }
        // A string is an object, and no object is larger than PTRDIFF_MAX bytes (GCC and
        // clang create none, and both compile on it: `(int)strlen(s) <= 8` is an unsigned
        // comparison), so its length with the terminator is at most that.
        if pure.is_some()
            && matches!(&*f.name, "strlen" | "strnlen")
            && let Some(r) = r
            && ctx.tm.width(r) == 32
        {
            let most = ctx.tm.konst(32, i32::MAX as u64 - 1);
            let ok = ctx.tm.ule(r, most);
            ctx.assume(ok)?;
        }
        if pure.is_some()
            && let Some(r) = r
            && ctx.tm.width(r) == 32
            && pure_args.iter().all(|&v| ctx.tm.width(v) == 32)
        {
            self.pure_facts(ctx, &f.name, args, &pure_args, r)?;
        }
        if let (Some(n), Some(r)) = (at_least, r)
            && ctx.tm.width(r) == 32
        {
            let lo = ctx.tm.konst(32, n as u64);
            let ok = ctx.tm.sle(lo, r);
            ctx.assume(ok)?;
        }
        if twice && let Some(ev) = self.events.last_mut() {
            ev.returns_twice = true;
            let k = self.events.len() - 1;
            self.rt_open.push((k, self.frames.len()));
            if self.frames.len() == 1
                && let Some(r) = r
            {
                self.rt_seen = true;
                self.rt_dirty.clear();
                let cands = self.rt_cands.clone();
                let mut list: Vec<RtLocal> = (self.rt_values(ctx, &cands).into_iter())
                    .map(|(i, n, v)| (i, n, v, v))
                    .collect();
                let model = self.rt_model.clone();
                let modelled = self.rt_values(ctx, &model);
                if !modelled.is_empty() {
                    // A second return never yields zero: decide here which return this is,
                    // and after the second give each modelled local the value it has when
                    // the later call jumps back, unknown here and the same on both sides.
                    let w = ctx.tm.width(r);
                    let zero = ctx.tm.konst(w, 0);
                    let first = ctx.tm.eq(r, zero);
                    if !ctx.branch(first)? {
                        let frame = self.frames[0].locals.clone();
                        for (i, size, old) in modelled {
                            let u = ctx.event_sym(&format!("rt{k}.{i}"), size * 8);
                            let (local, off) = self.rt_members.place(i);
                            let a = ctx.tm.add_const(frame[local as usize], u64::from(off));
                            ctx.mem_write(&mut self.mem, a, size, u);
                            list.retain(|c| c.0 != i);
                            list.push((i, size, old, u));
                        }
                    }
                }
                self.rt_locals.push((k, list));
                if self.rt_probe {
                    return Err(Stop::Halt);
                }
            }
        }
        let had = r.is_some();
        let r = self.event_result(ctx, ret_ty, r)?;
        if had
            && opaque
            && !library
            && !self.env.replaceable.get(fid as usize).copied().unwrap_or(false)
            && self.env.nonzero_result.get(fid as usize).copied().unwrap_or(false)
            && p.is_scalar(ret_ty)
            && !p.is_float(ret_ty)
        {
            // The callee's own source never returns zero; the caller's compiler may have
            // relied on that (a caller compared as a call relies on its callees being their
            // sources in any case).
            let nz = ctx.tm.nonzero(r);
            ctx.assume(nz)?;
        }
        if had
            && opaque
            && !library
            && !self.env.replaceable.get(fid as usize).copied().unwrap_or(false)
            && p.is_integer(ret_ty)
            && let Some(set) = self.env.result_range.get(fid as usize)
            && !set.is_empty()
        {
            // The callee's own source returns one of these values (see
            // `results::result_ranges`); the caller's compiler may have relied on that, as
            // above.  (`set` holds values of the result type, which `r` has the width of.)
            let w = ctx.tm.width(r);
            let signed = p.is_signed(ret_ty);
            let mut any = ctx.tm.konst(1, 0);
            for &(lo, hi) in set {
                let (lo, hi) = (ctx.tm.konst(w, lo as u64), ctx.tm.konst(w, hi as u64));
                let (a, b) = if signed {
                    (ctx.tm.sle(lo, r), ctx.tm.sle(r, hi))
                } else {
                    (ctx.tm.ule(lo, r), ctx.tm.ule(r, hi))
                };
                let both = ctx.tm.and(a, b);
                any = ctx.tm.or(any, both);
            }
            ctx.assume(any)?;
        }
        if had && p.unqual(ret_ty) == BOOL {
            // A `_Bool` comes back as 0 or 1 (AAPCS 7.1.1), which the caller's code relies on
            // the way it relies on a narrow integer coming back extended.
            let two = ctx.tm.konst(ctx.tm.width(r), 2);
            let ok = ctx.tm.ult(r, two);
            ctx.assume(ok)?;
        }
        if had {
            self.through_abi(ctx, r, ret_ty, e.ty, f, "result")
        } else {
            Ok(r)
        }
    }

    /// The value of an earlier call of the pure library function `name` (see `PURE_LIBRARY`)
    /// with the arguments `vals`, if nothing it can read has been stored to since it returned
    /// and every event since is a call of a pure library function too.
    ///
    /// What it can read: world memory, and of the private objects (locals) those whose
    /// address an argument is computed from, and those the outside world can reach (escaped,
    /// exposed: a pointer to them may be in memory).  No valid pointer to another local can
    /// be formed from the arguments.
    ///
    /// The earlier call has to be one of the same function, which the name does not tell
    /// where several functions have it: two units may each have a static function of one
    /// name, and a static one may have the name of a library function that another unit
    /// calls.  `callee` is the program's function called now, where the call is read as
    /// what its source defines (`own_pure`): the earlier call is then one of that function
    /// (`Event::origin`).  Otherwise the call now is of the library's function of the name
    /// (or the value is asked for by name, `pure_now`): an earlier call of a function of
    /// the program is one of it where that function is the program's definition of the
    /// library's (`CEnv::is_library`: of external linkage, so the one function of the
    /// name, C11 6.2.2p2), or where the name is of one function only.  The values a
    /// segment starts with (`carry_pure`) are kept by name, and are those of calls found
    /// so: a function of the program takes one where its name is of one function only.
    fn pure_again(&self, ctx: &mut Ctx, name: &str, callee: Option<u32>, vals: &[(T, bool)]) -> Option<T> {
        let p = self.env.prog;
        let one = || p.funcs.iter().filter(|g| *g.name == *name).count() == 1;
        let same = |earlier: Option<u32>| match (callee, earlier) {
            (Some(f), Some(g)) => f == g,
            (Some(_), None) => false,
            (None, Some(g)) => self.env.is_library(&p.funcs[g as usize]) || one(),
            (None, None) => true,
        };
        let mut read: Vec<T> = self.escaped.clone();
        read.extend(self.mem.exposed.iter().map(|e| e.base));
        for v in vals {
            read.extend(ctx.address_bases(v.0));
        }
        let mut regions: Vec<T> = read.into_iter().filter_map(|b| ctx.region(b)).collect();
        regions.sort_unstable();
        regions.dedup();
        let count = |m: &HashMap<T, u64>, r: &T| m.get(r).copied().unwrap_or(0);
        // (No other event since the latest pure call, nor between the pure calls searched.)
        let mut next = self.events.len();
        for (j, stores, private) in self.pure_calls.iter().rev() {
            if j + 1 != next {
                return None;
            }
            next = *j;
            let ev = &self.events[*j];
            if *stores == self.mem.stores
                && regions
                    .iter()
                    .all(|r| count(private, r) == count(&self.mem.private_stores, r))
                && ev.name == name
                && ev.asm.is_none()
                && ev.args.len() == vals.len()
                && same(ev.origin.map(|o| o.0))
                && (ev.args.iter().zip(vals).all(|(a, b)| a.0 == b.0)
                    || (callee.is_some()
                        && ev.plain_pure_call(ctx)
                        && ev.args.iter().zip(vals).all(|(a, b)| ctx.same_pure_arg(a.0, b.0))))
            {
                return ev.ret.map(|r| r.0);
            }
        }
        // Every event of the segment is such a call: the values it started with (see
        // `carry_pure`) on the same terms.
        if next != 0 || (callee.is_some() && !one()) {
            return None;
        }
        (self.pure_carried.iter().rev())
            .find(|(n, args, _, stores, private)| {
                *stores == self.mem.stores
                    && regions
                        .iter()
                        .all(|r| count(private, r) == count(&self.mem.private_stores, r))
                    && n == name
                    && args.len() == vals.len()
                    && args.iter().zip(vals).all(|(a, b)| *a == b.0)
            })
            .map(|c| c.2)
    }

    /// The value a call of the pure library function `name` with arguments `args` would
    /// have now, as an earlier call's (see `pure_again`), if there is one.
    pub(crate) fn pure_now(&self, ctx: &mut Ctx, name: &str, args: &[T]) -> Option<T> {
        let vals: Vec<(T, bool)> = args.iter().map(|&a| (a, false)).collect();
        self.pure_again(ctx, name, None, &vals)
    }

    /// The calls of pure library functions whose value a call with the same arguments
    /// would have now (see `pure_again`): name, arguments, value.
    pub(crate) fn pure_values(&self, ctx: &mut Ctx) -> Vec<(String, Vec<T>, T)> {
        let mut out: Vec<(String, Vec<T>, T)> = Vec::new();
        let mut next = self.events.len();
        let mut calls: Vec<(String, Vec<T>)> = Vec::new();
        for &(j, ..) in self.pure_calls.iter().rev() {
            if j + 1 != next {
                break;
            }
            next = j;
            let ev = &self.events[j];
            if ev.asm.is_none() {
                calls.push((ev.name.clone(), ev.args.iter().map(|a| a.0).collect()));
            }
        }
        if next == 0 {
            calls.extend(self.pure_carried.iter().map(|c| (c.0.clone(), c.1.clone())));
        }
        for (name, args) in calls {
            if out.iter().any(|o| o.0 == name && o.1 == args) {
                continue;
            }
            if let Some(r) = self.pure_now(ctx, &name, &args) {
                out.push((name, args, r));
            }
        }
        out
    }

    /// Start the segment knowing that a call of the pure library function `name` with
    /// arguments `args` over the memory as it is now has the value `ret`: a call the source
    /// makes with the same arguments before anything it can read is stored to, and with no
    /// other event before it, is given that value (see `pure_again`).  For the start of a
    /// loop's step, whose relation says so of the source's state (`verify::loops`, where the
    /// relation is proved on every arrival, and why that is sound).
    pub(crate) fn carry_pure(&mut self, name: &str, args: Vec<T>, ret: T) {
        let counts = (self.mem.stores, self.mem.private_stores.clone());
        self.pure_carried
            .push((name.to_string(), args, ret, counts.0, counts.1));
    }

    /// Make the event `j` come before the events `k..j`, which then each come one later:
    /// the binary makes the calls of pure library functions in another order (GCC at -O2
    /// computes `strlen(b)` before `strlen(a)`: Trezor One's `nem_mosaicCompare`).  Only where
    /// every event of `k..=j` is a call of a pure library function made with nothing stored
    /// between (the same counts of stores to world memory and to every private object when
    /// each returned), reaching no local, and nothing else of the path is recorded between
    /// them (no memory routine taken as an effect, volatile access, call that may return
    /// twice or through a pointer, arrival at a loop head): then each was made over the same memory, and the order
    /// in which such calls are made, which write nothing, is not observable.  (Whoever
    /// matches the binary's calls with them still compares the arguments and the memory of
    /// each: see `verify::commute_target`.)  Returns false, changing nothing, otherwise.
    pub(crate) fn commute_pure(&mut self, ctx: &Ctx, k: usize, j: usize) -> bool {
        if k >= j || j >= self.events.len() {
            return false;
        }
        let range = k..=j;
        let after = k + 1..=j;
        let (Some(first), Some(last)) = (
            self.pure_calls.iter().find(|c| c.0 == k),
            self.pure_calls.iter().find(|c| c.0 == j),
        ) else {
            return false;
        };
        // What the calls can read, as `pure_again` takes it: world memory, and the private
        // objects their arguments' addresses are computed from or that are exposed (none
        // escaped).  Stores are counted, so none between the first's return and the last's
        // is none between any two of them.
        let mut regions: Vec<T> = Vec::new();
        for e in &self.events[range.clone()] {
            regions.extend(e.exposed.iter().filter_map(|x| ctx.region(x.base)));
            for a in &e.args {
                regions.extend(ctx.address_bases(a.0).into_iter().filter_map(|b| ctx.region(b)));
            }
        }
        let count = |m: &HashMap<T, u64>, r: &T| m.get(r).copied().unwrap_or(0);
        if first.1 != last.1
            || regions.iter().any(|r| count(&first.2, r) != count(&last.2, r))
            || !range.clone().all(|i| self.pure_calls.iter().any(|c| c.0 == i))
            || !self.events[range.clone()]
                .iter()
                .all(|e| e.escaped.is_empty() && e.asm.is_none())
            || self
                .inline_mem
                .iter()
                .any(|x| !is_local_fill(x.1) && after.contains(&x.0))
            || self.volatile.iter().any(|v| after.contains(&v.event))
            || self.indirect.iter().any(|x| range.contains(&x.0))
            || self.rt_snaps.iter().any(|x| range.contains(&x.0))
            || self.rt_locals.iter().any(|x| range.contains(&x.0))
            || self
                .rt_ended
                .iter()
                .any(|x| range.contains(&x.0) || after.contains(&x.1))
            || self.rt_open.iter().any(|x| range.contains(&x.0))
            || self.cut_snaps.iter().any(|c| after.contains(&(c.nev as usize)))
        {
            return false;
        }
        // (The lengths of `ub` stay with the places: each still counts the conditions
        // recorded before the call made at its place, see `Ctx::ub_held`.  The calls moved
        // all return and write nothing, see `verify::skippable`.)
        let lens: Vec<usize> = self.events[range.clone()].iter().map(|e| e.ub_len).collect();
        self.events[range.clone()].rotate_right(1);
        for (e, n) in self.events[range].iter_mut().zip(lens) {
            e.ub_len = n;
        }
        for c in &mut self.pure_calls {
            c.0 = match c.0 {
                i if i == j => k,
                i if (k..j).contains(&i) => i + 1,
                i => i,
            };
        }
        self.pure_calls.sort_by_key(|c| c.0);
        true
    }

    /// `strcpy(d, s)`, `sprintf(d, f)` and `snprintf(d, n, f)` with a format without
    /// conversions, and the same with a format of `"%s"` and one more argument `s`, where `s`
    /// (or `f`) is a string literal and `n` a constant: the bytes they write are known, and
    /// this makes them the memory effect they are (as `memcpy` of a known length is), with the
    /// result they return.  A compiler for a hosted implementation does: GCC copies the bytes
    /// inline, or calls `strcpy` or `memcpy` (OneKey's `snprintf(dot_start + 6, 5, "%s", " CFX")`),
    /// clang stores them; `verify::model_mem_call` and `verify::model_printf_call` give a
    /// binary that calls the library the same effect.
    ///
    /// What they write (C11 7.24.2.3, 7.21.6.6, 7.21.6.5): the characters of the string and a
    /// null character, `snprintf` only the first `n - 1` of them and the null character, and
    /// nothing at all for `n` zero; they return the destination (`strcpy`) or the length of
    /// the string (whatever `n` is).  `%s` without flags, width or precision converts the
    /// characters as they are, and a format without `%` is copied as it is.  Writing into the
    /// string literal is undefined (`not_const_object`).  None where the call is not one of
    /// these: it is then an event.
    ///
    /// `strcat(d, s)` with a known destination length copies the bytes of
    /// `s` and its NUL starting at the old terminator, and returns the
    /// original `d` (C11 7.24.3.1). GCC folds this into stores even when
    /// the old terminator is from an array initializer (#221).
    fn literal_copy(&mut self, ctx: &mut Ctx, name: &str, vals: &[(T, bool)]) -> Option<T> {
        let (dest, bound, fmt_at) = match (name, vals.len()) {
            ("strcpy" | "strcat", 2) => (vals[0].0, None, None),
            ("sprintf", 2 | 3) => (vals[0].0, None, Some(1)),
            ("snprintf", 3 | 4) => (vals[0].0, Some(ctx.tm.as_const(vals[1].0)?), Some(2)),
            _ => return None,
        };
        let text: &[u8] = match fmt_at {
            None => self.literal(ctx, vals[1].0).and_then(c_str).or_else(|| {
                // A constant array may serve as the suffix, too.
                if name != "strcat" {
                    return None;
                }
                let a = ctx.tm.as_const(vals[1].0)? as u32;
                self.env
                    .rom
                    .iter()
                    .find_map(|(base, bytes)| c_str(bytes.get(a.checked_sub(*base)? as usize..)?))
            })?,
            Some(at) => match (c_str(self.literal(ctx, vals[at].0)?)?, vals.len() - at) {
                (b"%s", 2) => c_str(self.literal(ctx, vals[at + 1].0)?)?,
                (f, 1) if !f.contains(&b'%') => f,
                _ => return None,
            },
        };
        let len = text.len() as u64;
        let copied = match bound {
            None => len,
            Some(0) => 0,
            Some(n) => len.min(n - 1),
        };
        let written = if bound == Some(0) { 0 } else { copied + 1 };
        if written > MAX_MEM_INLINE {
            return None;
        }
        let written = written as u32;
        let dst = if name == "strcat" {
            let offset = known_strlen(ctx, dest, |ctx, addr| self.read_raw(ctx, addr, 1))?;
            ctx.tm.add_const(dest, offset)
        } else {
            dest
        };
        if written > 0 {
            if self.not_const_object(ctx, dst, written) {
                // (Undefined: left to the call, which finds it as for any copy.)
                return None;
            }
            let _ = self.note_access(ctx, (dst, written), (UCHAR, None, None), UCHAR, true);
        }
        // (The binary may keep strcat or lower it to a plain copy.)
        if name == "strcat" {
            self.inline_mem.push((self.events.len(), "strcat", written as u64));
        }
        for routine in ["strcpy", "memcpy"] {
            self.inline_mem.push((self.events.len(), routine, written as u64));
        }
        for i in 0..written {
            let byte = text
                .get(i as usize)
                .copied()
                .filter(|_| (i as u64) < copied)
                .unwrap_or(0);
            let a = ctx.tm.add_const(dst, i as u64);
            let v = ctx.tm.konst(8, byte as u64);
            ctx.mem_write(&mut self.mem, a, 1, v);
        }
        Some(if fmt_at.is_none() { dest } else { ctx.tm.konst(32, len) })
    }

    /// `strcat(d, s)` of the C library where `s` is a string literal (or a constant array)
    /// and the bytes at `d` are not constants that show how long the string there is.
    /// (Where they are, `literal_copy` makes the call the stores it is.)
    ///
    /// The call appends a copy of the string `s`, its terminating null character included,
    /// to the end of the string at `d`, the first character of `s` overwriting the null
    /// character there, and returns `d` (C11 7.24.3.1).  With `n` the length of the string at
    /// `d` when the call is made, what `strlen(d)` would return there (7.24.6.3), it reads
    /// the string at `d` up to its terminator and stores the characters of `s` and a null
    /// character from `d + n` on, and nothing else.  The call is made exactly that: an event
    /// that stands for the reading, writes nothing (`Event::keeps_world`) and names `n`
    /// with a symbol of its own (`Event::appends`), and then the stores, which are the
    /// path's own.  `n` is given what the standard says of the value of `strlen(d)`
    /// (`pure_facts`, `strlen_grown`), and is the value of an earlier call of `strlen(d)`
    /// where nothing it reads was stored to since (`pure_again`).
    ///
    /// A compiler for a hosted implementation does the same: GCC at -O1, -O2 and -O3 and
    /// clang at every level call `strlen(d)` and store the characters at the end, or copy
    /// them there with `memcpy`; GCC at -Os calls `strcat`.  The binary's call of `strlen`
    /// is matched with the event, the string it reads being the one the source's call
    /// reads and its value `n` (`verify::CallMap::length`); its call of `strcat` is matched
    /// as the call it is and given the stores (`verify::appended`).  Either rests on the
    /// code it reaches being the library's routine, as every call given the library's
    /// meaning does (`Event::library`).  A binary that makes neither (`Event::can_elide`)
    /// has no value for `n` but what the facts above leave it, and must store the
    /// characters where the source does for every such value: GCC makes one call of
    /// `strlen` for `strcat(d, "x"); strcat(d, "y");`.
    ///
    /// The bytes stored lie in the object `d` points into, and in no string literal or
    /// `const` object (7.24.1p1, 6.4.5p7, 6.7.3p6: undefined otherwise, as for a store of the
    /// characters, `range_in_object`, `not_const_object`).  An empty literal is the null
    /// character stored over the one at `d + n`, which `n` being the length says is there
    /// (the compilers make nothing of such a call).  None where the call is not one of
    /// these: it is then an event like any other.
    fn literal_append(&mut self, ctx: &mut Ctx, fid: u32, e: &Expr, args: &[Expr], vals: &[(T, bool)]) -> R<Option<T>> {
        let p = self.prog();
        let f = &p.funcs[fid as usize];
        if &*f.name != "strcat"
            || vals.len() != 2
            || args.len() != 2
            || f.body.is_some()
            || p.is_noreturn(fid)
            || p.returns_twice.contains(&f.name)
        {
            return Ok(None);
        }
        let (d, s) = (vals[0].0, vals[1].0);
        let text = self.literal(ctx, s).and_then(c_str).or_else(|| {
            let a = ctx.tm.as_const(s)? as u32;
            self.env
                .rom
                .iter()
                .find_map(|(base, bytes)| c_str(bytes.get(a.checked_sub(*base)? as usize..)?))
        });
        let Some(text) = text.filter(|t| (t.len() as u64) < MAX_MEM_INLINE) else {
            return Ok(None);
        };
        let written = text.len() as u32 + 1;
        let earlier = self.pure_now(ctx, "strlen", &[d]);
        let ret = self.event_ret(e, f.ty.ret)?;
        self.fp_sig(&f.ty);
        self.pending_pure = true;
        self.pending_library = true;
        let r = self.event(ctx, &f.name, vals.to_vec(), ret, false);
        let k = self.events.len() - 1;
        let n = ctx.event_sym(&format!("len{k}:strcat"), 32);
        let event = &mut self.events[k];
        event.builtin = f.builtin;
        event.can_elide = true;
        event.appends = Some((n, text.to_vec()));
        self.pure_calls
            .push((k, self.mem.stores, self.mem.private_stores.clone()));
        if let Some(r) = r.filter(|&r| ctx.tm.width(r) == 32) {
            let same = ctx.tm.eq(r, d);
            ctx.assume(same)?;
        }
        // What `strlen(d)` returns here (no object is larger than PTRDIFF_MAX bytes).
        let most = ctx.tm.konst(32, i32::MAX as u64 - 1);
        let ok = ctx.tm.ule(n, most);
        ctx.assume(ok)?;
        if let Some(m) = earlier.filter(|&m| ctx.tm.width(m) == 32) {
            let same = ctx.tm.eq(n, m);
            ctx.assume(same)?;
        }
        self.pure_facts(ctx, "strlen", &args[..1], &[d], n)?;
        // The string ends at `d + n`: the byte there is its terminating null character,
        // which is what makes `n` its length.  (Read as the facts above read: it is the
        // call that reads the string.)
        let end = ctx.tm.add(d, n);
        let loads = self.loads;
        let last = self.read(ctx, end, 1);
        self.loads = loads;
        let null = ctx.tm.konst(8, 0);
        let ends = ctx.tm.eq(last, null);
        ctx.assume(ends)?;
        // The characters and the null character, from there on.
        let len = ctx.tm.konst(32, written as u64);
        self.range_in_object(ctx, end, len)?;
        if self.not_const_object(ctx, end, written) {
            return Err(Stop::Undefined);
        }
        let _ = self.note_access(ctx, (end, written), (UCHAR, None, None), UCHAR, true);
        // (The binary may copy them with `memcpy`.)
        self.inline_mem.push((self.events.len(), "memcpy", written as u64));
        for (i, &b) in text.iter().chain(&[0]).enumerate() {
            let a = ctx.tm.add_const(end, i as u64);
            let v = ctx.tm.konst(8, b as u64);
            ctx.mem_write(&mut self.mem, a, 1, v);
        }
        Ok(Some(d))
    }

    /// What the C standard says of the result `r` of a call of the pure library function
    /// `name` (see `PURE_LIBRARY`) with arguments `args` (values `vals`), which the compiler of
    /// a hosted program folds the call with: `strlen(s) == 0` is `s[0] == 0`, `memcmp(p, "abcd",
    /// 4) == 0` a comparison of one word, `strlen` of an array is less than its size.  Each is
    /// a fact of the function's definition, true of the value the call returns whatever the
    /// library is, so the binary that makes the call is given a value it holds of, and the one
    /// that makes no call (see `verify::skip_pure`) must compute what the source does for
    /// every value it holds of:
    ///
    /// * `strlen(s)` is the number of characters before the terminating null (C11 7.24.6.3):
    ///   zero exactly when `s[0]` is null, and less than the size of the array `s` designates
    ///   (accessing beyond the end of an array is undefined, 7.24.1p1; only for a whole
    ///   variable or a member followed by another, not a trailing member that may be used as
    ///   a flexible one).  And greater than `i` exactly when the first `i + 1` characters are
    ///   not null, for the characters that follow ones the path shows not to be
    ///   (`strlen_lead`).  And the length an earlier call found plus that of what the path
    ///   appended since (`strlen_grown`).
    /// * `strnlen(s, n)` is `strlen(s)` but at most `n` (POSIX), so at most `n`, and zero
    ///   exactly when `n` is zero or `s[0]` is null.  And greater than `i` exactly when `i`
    ///   is below `n` and the first `i + 1` characters are not null, likewise (`strlen_lead`).
    /// * `memcmp(a, b, n)` is zero exactly when the first `n` bytes are equal (7.24.4.1), and
    ///   `strcmp(s, t)` when the strings are (7.24.4.2): with a string literal `t`, the first
    ///   `strlen(t) + 1` bytes; `strncmp(s, t, n)` likewise up to `n` (7.24.4.4).  (For a short
    ///   constant length or literal only: the bytes are read here.)
    ///
    /// The bytes are read as memory is after the call, which these functions do not change.
    fn pure_facts(&mut self, ctx: &mut Ctx, name: &str, args: &[Expr], vals: &[T], r: T) -> R<()> {
        const MAX: usize = 32;
        let loads = self.loads;
        let zero32 = ctx.tm.konst(32, 0);
        let is_zero = ctx.tm.eq(r, zero32);
        // The bytes [0, n) at `a` and `b` are equal.
        let equal = |this: &mut Self, ctx: &mut Ctx, a: T, b: T, n: usize| {
            let mut all = ctx.tm.konst(1, 1);
            for i in 0..n as u64 {
                let pa = ctx.tm.add_const(a, i);
                let pb = ctx.tm.add_const(b, i);
                let x = this.read(ctx, pa, 1);
                let y = this.read(ctx, pb, 1);
                let e = ctx.tm.eq(x, y);
                all = ctx.tm.and(all, e);
            }
            all
        };
        let fact = match (name, vals.len()) {
            ("strlen", 1) => {
                let b = self.read(ctx, vals[0], 1);
                let z = ctx.tm.konst(8, 0);
                let first = ctx.tm.eq(b, z);
                let mut f = ctx.tm.eq(is_zero, first);
                let extent = args.first().and_then(|a| self.array_extent(a)).filter(|&n| n > 0);
                if let Some(n) = extent {
                    let most = ctx.tm.konst(32, n as u64 - 1);
                    let le = ctx.tm.ule(r, most);
                    f = ctx.tm.and(f, le);
                }
                let lead = self.strlen_lead(ctx, vals[0], b, r, extent, None);
                let f = ctx.tm.and(f, lead);
                let grown = self.strlen_grown(ctx, vals[0], r);
                Some(ctx.tm.and(f, grown))
            }
            ("strnlen", 2) => {
                let le = ctx.tm.ule(r, vals[1]);
                let b = self.read(ctx, vals[0], 1);
                let z = ctx.tm.konst(8, 0);
                let first = ctx.tm.eq(b, z);
                let none = ctx.tm.eq(vals[1], zero32);
                let empty = ctx.tm.or(none, first);
                let iff = ctx.tm.eq(is_zero, empty);
                let f = ctx.tm.and(le, iff);
                let extent = args.first().and_then(|a| self.array_extent(a)).filter(|&n| n > 0);
                let lead = self.strlen_lead(ctx, vals[0], b, r, extent, Some(vals[1]));
                Some(ctx.tm.and(f, lead))
            }
            ("memcmp" | "bcmp", 3) => match ctx.tm.as_const(vals[2]) {
                Some(n) if n as usize <= MAX => {
                    let e = equal(self, ctx, vals[0], vals[1], n as usize);
                    Some(ctx.tm.eq(is_zero, e))
                }
                _ => None,
            },
            ("strcmp", 2) | ("strncmp", 3) => {
                let lit = |this: &Self, ctx: &mut Ctx, v: T| this.literal(ctx, v).and_then(c_str).map(<[u8]>::len);
                let len = lit(self, ctx, vals[1]).or_else(|| lit(self, ctx, vals[0]));
                let bound = match vals.get(2) {
                    Some(&n) => ctx.tm.as_const(n),
                    None => Some(u64::MAX),
                };
                match (len, bound) {
                    (Some(l), Some(n)) if l < MAX => {
                        let n = (l as u64 + 1).min(n) as usize;
                        let e = equal(self, ctx, vals[0], vals[1], n);
                        Some(ctx.tm.eq(is_zero, e))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        self.loads = loads;
        match fact {
            Some(f) => ctx.assume(f),
            None => Ok(()),
        }
    }

    /// What a call of `strlen(s)` returning `r` says where an earlier call of `strlen(s)`
    /// returned `n` and the path has only appended to the string since: GCC returns `n + 1`
    /// for `n = strlen(p); p[n] = 'x'; p[n + 1] = 0; return strlen(p);` and makes one call.
    ///
    /// The `n` bytes from `s` were not null when the earlier call returned (C11 7.24.6.3).
    /// Where nothing has stored to them since, the string still starts with them, and its
    /// length is `n` plus the length of the string at `s + n`: `r` is at least `n`, it is
    /// `n` exactly when the byte at `s + n` is null, and `r - n` is what `strlen(s + n)`
    /// would return, with what `strlen_lead` says of that from the bytes the path stored
    /// there.
    ///
    /// Nothing has stored to them, where all of this holds:
    ///
    /// * the earlier call is one of the library's function (`Event::library`: in a program
    ///   where `strlen` is another function, its value says nothing of the bytes), and every
    ///   event since that call is a call of a pure function (as `pure_again` asks), so world
    ///   memory is that of the same snapshot and no callee wrote a local;
    /// * for a string in world memory (no address of a local is in `s`), world memory is
    ///   what it was when the earlier call returned with the path's stores
    ///   since on top: the log of then (`Event::writes`) is the first part of the log of
    ///   now, entry for entry.  (Memory is read from the log alone, so this holds however
    ///   the log came to be what it is; where a store since replaced an older entry, the
    ///   logs differ and nothing is said.)
    /// * each of those stores is at `s + n + c` for a constant `c` from 0, by the form of its
    ///   address and not by what the solver could find equal: it lies above the `n` bytes,
    ///   no object wrapping around the end of the address space and `n` being below 2^31
    ///   (the fact is stated for such an `n` only);
    /// * a local that a pointer of unknown origin may point into (the string may be in one)
    ///   was stored to only by those stores, which are noted in its log too where their
    ///   pointer may point into it: its log holds as many of them as it has had stores
    ///   since the earlier call (the counts `pure_again` compares).  Each of them was made
    ///   since: its address has the earlier call's value in it, a symbol that did not exist
    ///   before.  So a store to the local by its name, or one that replaced its contents,
    ///   leaves the count greater;
    /// * for a string in a local (`s` is an offset in one object, `Ctx::private_split`), the
    ///   same of that local, its own stores included: every store to it since the earlier
    ///   call is one at `s + n + c`.  A local's bytes change by a store to it or through a
    ///   pointer that may point into it, each counted and noted in its log (`Ctx::mem_write`,
    ///   `Ctx::mem_havoc`), or where its lifetime ends, after which `s` points to nothing.
    ///   (World memory is not looked at: the string lies in the local, C11 7.24.1p1.)
    /// * nothing was accessed through a volatile lvalue: such a store is kept out of the log.
    ///
    /// A store through another pointer, a store below the end, a call that may write, and a
    /// local changed in between each fail one of them, and the call is then given nothing
    /// here.  The `n` bytes are not read: the fact is about the earlier call's value, which
    /// is what says they are not null.
    ///
    /// The earlier call may also be one of `strcat(s, literal)`, whose event names the
    /// length it found at `s` (`literal_append`, `length_named`): the same holds of that
    /// length, the stores of the literal being the first of those at `s + n + c`.  And the
    /// call whose value this is may be one too: GCC stores `"x"` at `d + n` and `"y"` at
    /// `d + n + 1` for `strcat(d, "x"); strcat(d, "y");` with one call of `strlen`.
    fn strlen_grown(&mut self, ctx: &mut Ctx, s: T, r: T) -> T {
        let tru = ctx.tm.tru();
        // (Only at the call's own event: a value taken from an earlier call has that call's.)
        let Some(k) = self.events.len().checked_sub(1) else {
            return tru;
        };
        // (A string in a local is at an offset in one object, whose own log tells of every
        // store to it.)
        let own = ctx.private_split(s).map(|x| x.0);
        if length_named(&self.events[k], s) != Some(r) || (own.is_none() && ctx.mentions_private(s)) {
            return tru;
        }
        let mut next = self.events.len();
        let mut earlier = None;
        for (j, _, private) in self.pure_calls.iter().rev() {
            if j + 1 != next {
                break;
            }
            next = *j;
            let ev = &self.events[*j];
            if *j != k
                && ev.library
                && let Some(n) = length_named(ev, s)
                && ctx.tm.width(n) == 32
            {
                earlier = Some((*j, n, private));
                break;
            }
        }
        let Some((j, n, private)) = earlier else {
            return tru;
        };
        // (A store through a volatile lvalue is not in the log of world memory.)
        if self.volatile.iter().any(|v| v.event > j) {
            return tru;
        }
        // (The earlier call's value is a symbol of its own, which no address formed before
        // the call returned has in it.)
        if self.events[j].epoch != self.mem.epoch || !matches!(ctx.tm.node(n), crate::term::Node::Sym(..)) {
            return tru;
        }
        let end = ctx.tm.add(s, n);
        // A store at `s + n + c`.
        let above = |ctx: &Ctx, w: &crate::sym::Write| {
            w.havoc.is_none() && matches!(ctx.tm.const_diff_by_forms(w.addr, end), Ok(Some(c)) if c < 1 << 30)
        };
        let (then, now) = (&self.events[j].writes, &self.mem.world);
        let same = |a: &crate::sym::Write, b: &crate::sym::Write| {
            (a.addr, a.size, a.val, a.guard, a.havoc, a.float) == (b.addr, b.size, b.val, b.guard, b.havoc, b.float)
        };
        let appended = own.is_some()
            || (now.len() > then.len()
                && then.iter().zip(now).all(|(a, b)| same(a, b))
                && now[then.len()..].iter().all(|w| above(ctx, w)));
        // The locals the string may be in, and the one it is in: as many stores to each
        // since the earlier call as its log has stores at `s + n + c`, through a pointer
        // that may point into it or, for the string's own, to the local itself.
        let count = |m: &HashMap<T, u64>, r: &T| m.get(r).copied().unwrap_or(0);
        let reached = (self.escaped.iter().copied()).chain(self.mem.exposed.iter().map(|e| e.base));
        let untouched = own.into_iter().chain(reached).all(|b| {
            ctx.region(b).is_some_and(|r| {
                let log = self.mem.private.get(&r).map_or(&[][..], Vec::as_slice);
                let through = (log.iter())
                    .filter(|w| (w.guard.is_some() || Some(b) == own) && above(ctx, w))
                    .count();
                count(private, &r) + through as u64 == count(&self.mem.private_stores, &r)
            })
        });
        if !appended || !untouched {
            return tru;
        }
        let rest = ctx.tm.sub(r, n);
        let grew = ctx.tm.ule(n, r);
        let b = self.read(ctx, end, 1);
        let z = ctx.tm.konst(8, 0);
        let ends = ctx.tm.eq(b, z);
        let as_it_was = ctx.tm.eq(r, n);
        let iff = ctx.tm.eq(as_it_was, ends);
        let lead = self.strlen_lead(ctx, end, b, rest, None, None);
        let fact = ctx.tm.and(grew, iff);
        let fact = ctx.tm.and(fact, lead);
        let most = ctx.tm.konst(32, i32::MAX as u64);
        let long = ctx.tm.ult(most, n);
        ctx.tm.or(long, fact)
    }

    /// What the definition of `strlen` says of the result `r` of `strlen(s)` for the bytes
    /// after the first (`first`, the byte at `s`): the result is the number of characters
    /// that precede the terminating null character (C11 7.24.6.3), so for every `i` it is
    /// greater than `i` exactly when the bytes `s[0]` to `s[i]` are all non-zero.  `pure_facts`
    /// says so for `i == 0`; this says it for the bytes that follow, as far as the path
    /// shows each byte before them to be non-zero (#238).
    ///
    /// The compiler of a hosted program computes the call from the stores before it: GCC
    /// returns 2 for `p[0] = 'f'; p[1] = '0' + v % 10; p[2] = 0; return strlen(p);` and makes
    /// no call, and `strlen(p) < 2` after two non-zero stores is 0 without one.  The binary
    /// that makes no call must then compute what the source does for every value these
    /// facts allow, as for the first byte (see `verify::skip_pure`).
    ///
    /// Sound: each fact is the definition for one `i`, true of what the call returns whatever
    /// the bytes are.  Whether the path shows a byte to be non-zero only decides how far the
    /// facts go, never what they say: a byte the path never stored (a load of memory as it
    /// was) is not asked about, and the fact for it ends them, as the one for the first byte
    /// does for a string nothing is known of.  A byte is read only where the bytes before it
    /// are shown not to be null, so the function reads it as well; only bytes of the array
    /// `s` designates where that is known (`extent`, see `array_extent`: the string ends in
    /// it), at most `MAX_MEM_INLINE` of them, and at most `STRLEN_ASKED` are asked about.
    ///
    /// With `limit`, `r` is the result of `strnlen(s, limit)`, the least of the length and
    /// `limit` (POSIX): greater than `i` exactly when `i` is below `limit` and the bytes
    /// `s[0]` to `s[i]` are all non-zero.  GCC returns 2 for `strnlen(p, 2)` after three
    /// stores of bytes that are not null, and the least of `n` and 2 for `strnlen(p, n)`
    /// after `p[0] = 'f'; p[1] = 'g'; p[2] = 0;`.  No byte at or beyond a constant `limit`
    /// is read; with another, a byte counts in its fact only where its index is below it,
    /// where the function reads it too.
    fn strlen_lead(&mut self, ctx: &mut Ctx, s: T, first: T, r: T, extent: Option<u32>, limit: Option<T>) -> T {
        /// Most bytes whose being non-zero is asked of the solver for one call.
        const STRLEN_ASKED: u32 = 32;
        let mut most = extent.map_or(MAX_MEM_INLINE, |n| u64::from(n).min(MAX_MEM_INLINE));
        if let Some(n) = limit.and_then(|n| ctx.tm.as_const(n)) {
            most = most.min(n);
        }
        // `i` is below the limit.
        let inside = |ctx: &mut Ctx, i: u64| match limit {
            Some(n) => {
                let ki = ctx.tm.konst(32, i);
                ctx.tm.ult(ki, n)
            }
            None => ctx.tm.tru(),
        };
        let mut fact = ctx.tm.tru();
        let mut byte = first;
        // The bytes `s[0]` to `s[i]` are all non-zero.
        let mut all = ctx.tm.nonzero(first);
        // The last `i` for which that is plainly so: one fact says it for those before.
        let mut plain = None;
        let mut asked = 0;
        for i in 0..most {
            if i > 0 {
                let nz = ctx.tm.nonzero(byte);
                all = ctx.tm.and(all, nz);
                if ctx.tm.is_true(all) {
                    plain = Some(i);
                } else {
                    let ki = ctx.tm.konst(32, i);
                    let longer = ctx.tm.ult(ki, r);
                    let within = inside(ctx, i);
                    let counted = ctx.tm.and(within, all);
                    let e = ctx.tm.eq(longer, counted);
                    fact = ctx.tm.and(fact, e);
                }
            }
            if i + 1 == most {
                break;
            }
            let known = ctx.tm.is_true(all) || {
                let stored = !matches!(ctx.tm.node(byte), crate::term::Node::Load(..));
                let ask = stored && !ctx.tm.is_false(all) && asked < STRLEN_ASKED;
                asked += u32::from(ask);
                ask && ctx.implied_briefly(all)
            };
            if !known {
                break;
            }
            let a = ctx.tm.add_const(s, i + 1);
            byte = self.read(ctx, a, 1);
        }
        if let Some(i) = plain {
            // (The facts of every index up to `i` in one: beyond `i` where the limit is, the
            // limit itself where it is not, the result being at most the limit.)
            let ki = ctx.tm.konst(32, i);
            let longer = ctx.tm.ult(ki, r);
            let f = match limit {
                Some(n) => {
                    let within = inside(ctx, i);
                    let whole = ctx.tm.eq(r, n);
                    ctx.tm.ite(within, longer, whole)
                }
                None => longer,
            };
            fact = ctx.tm.and(fact, f);
        }
        fact
    }

    /// The value of the call of the C library's `strchr(s, c)`, `strrchr(s, c)` or `memchr(s,
    /// c, n)` (`name`, arguments `args`, values `vals`) just made, the last event: a null
    /// pointer, or `s + o` for an unknown offset `o`, the two cases taken as two paths.  The
    /// event's value becomes that term (`Event::ret_at`: the binary's value is the pointer
    /// it passed plus the same `o`).  On the second path `o` is the offset of a byte equal to
    /// `c` converted to a character (its low byte), below `n` for `memchr` and within the
    /// array `s` designates where that is known for the string searches (`array_extent`, as
    /// for `strlen`), and at most `PTRDIFF_MAX - 1`, and `s + o` is not null; on the first,
    /// `c`'s low byte is not zero for the string searches, and none of the `n` bytes is `c`
    /// for `memchr` with a short constant `n`.
    ///
    /// Sound: C11 7.24.5.1, 7.24.5.2 and 7.24.5.5 say each returns a pointer to the character
    /// it located (the terminating null being part of the string, so a search for it finds
    /// it), or a null pointer where there is none.  The located character is one of the `n`
    /// characters of the object `memchr` is given, and one of the string's (with its
    /// terminator) for the others, which lies in the object `s` points into; no object is
    /// larger than `PTRDIFF_MAX` bytes (as for `strlen`); the routines write nothing, so the
    /// byte at `s + o` is read in memory as it is now.  Every value the call can return is
    /// one of the two cases with some value of `o`, so the two paths cover every execution.
    /// The call is given this meaning only where the source gives it the library's (`pure`,
    /// a hosted program's call of a function it does not define): the event is then the
    /// library's (`Event::library`), and a result rests on the routine's code in the image
    /// doing what the library's does (`verify::unproved_library`).  The binary passes its own
    /// pointer, which the comparison of the call's arguments proves to be the source's (or
    /// the binary's place of the same local), so `o` past it is the same byte.
    ///
    /// The point: the pointer is then seen to lie in what was searched.  A store through it
    /// into a local is a store into that local, not anywhere in memory of the world: GCC
    /// knows it points into its first argument and keeps a value it loaded from elsewhere
    /// across such a store.
    fn searched_at(&mut self, ctx: &mut Ctx, name: &str, args: &[Expr], vals: &[T]) -> R<T> {
        let k = self.events.len() - 1;
        let zero = ctx.tm.konst(32, 0);
        let byte = ctx.tm.trunc(vals[1], 8);
        let zb = ctx.tm.konst(8, 0);
        let string = name != "memchr";
        let found = ctx.event_sym(&format!("ret{k}:{name}.found"), 1);
        if !ctx.branch(found)? {
            if string {
                let not_terminator = ctx.tm.ne(byte, zb);
                ctx.assume(not_terminator)?;
            } else if let Some(n) = ctx.tm.as_const(vals[2]).filter(|&n| n <= 32) {
                // `memchr` returns a null pointer only where the character does not occur in
                // the `n` characters it is given (C11 7.24.5.1p3), all of which it has then
                // read: none of them is `c`.  (For a short constant length: the bytes are read
                // here, as memory is now, which the routine does not change.)  clang makes
                // `memchr(s, c, 1)` a test of `s[0]`.
                let loads = self.loads;
                for i in 0..n {
                    let a = ctx.tm.add_const(vals[0], i);
                    let b = self.read(ctx, a, 1);
                    let other = ctx.tm.ne(b, byte);
                    ctx.assume(other)?;
                }
                self.loads = loads;
            }
            if let Some(ev) = self.events.last_mut() {
                ev.ret = Some((zero, false));
            }
            return Ok(zero);
        }
        // (Named as the call's result, which exists from the call on: see `Ctx::young`.)
        let o = ctx.event_sym(&format!("ret{k}:{name}.at"), 32);
        let r = ctx.tm.add(vals[0], o);
        let most = ctx.tm.konst(32, i32::MAX as u64 - 1);
        let ok = ctx.tm.ule(o, most);
        ctx.assume(ok)?;
        // (A pointer to a byte of an object is not a null pointer: C11 6.3.2.3p3.)
        let not_null = ctx.tm.ne(r, zero);
        ctx.assume(not_null)?;
        if string {
            if let Some(n) = args.first().and_then(|a| self.array_extent(a)).filter(|&n| n > 0) {
                let most = ctx.tm.konst(32, n as u64 - 1);
                let ok = ctx.tm.ule(o, most);
                ctx.assume(ok)?;
            }
        } else {
            let ok = ctx.tm.ult(o, vals[2]);
            ctx.assume(ok)?;
        }
        let loads = self.loads;
        let b = self.read(ctx, r, 1);
        self.loads = loads;
        let is_c = ctx.tm.eq(b, byte);
        ctx.assume(is_c)?;
        if let Some(ev) = self.events.last_mut() {
            ev.ret = Some((r, false));
            ev.ret_at = Some((0, o));
        }
        Ok(r)
    }

    /// The size of the array the argument `e` of a string function designates, when it is a
    /// whole array: a variable, or a member of a structure that another member follows (a
    /// trailing array may be used as a flexible one, which GCC allows for).
    fn array_extent(&self, e: &Expr) -> Option<u32> {
        let p = self.prog();
        let mut e = e;
        while let EK::Cast(x) = &e.kind {
            e = x;
        }
        let EK::Addr(lv) = &e.kind else { return None };
        if !matches!(p.ty(lv.ty), Type::Array(..)) {
            return None;
        }
        let n = p.size_of(lv.ty)?;
        match &lv.kind {
            EK::Local(_) | EK::Global(_) => Some(n),
            EK::Member(outer, off) => {
                let Type::Record(r) = p.ty(outer.ty) else { return None };
                let rec = &p.records[*r as usize];
                (!rec.is_union && rec.fields.iter().any(|f| f.offset >= off + n)).then_some(n)
            }
            _ => None,
        }
    }

    /// An array member passed directly as a copy destination, optionally
    /// advanced by a byte offset. C11 7.24.1p1 requires a defined copy
    /// to stay in the array. As for inner_array_size, skip unions and
    /// trailing members. Do not recover a member from a numeric address
    /// or from arithmetic on a pointer to the whole structure.
    fn copy_member(&self, ctx: &mut Ctx, dst: &Expr, addr: T, root: Option<T>) -> Bounds {
        let p = self.prog();
        fn pointer_casts<'e>(p: &Program, mut e: &'e Expr) -> &'e Expr {
            while let EK::Cast(x) = &e.kind
                && p.is_ptr(e.ty)
                && p.is_ptr(x.ty)
            {
                e = x;
            }
            e
        }
        let dst = pointer_casts(p, dst);
        let (array, step) = match &dst.kind {
            EK::PtrAdd(ptr, idx, 1) if matches!(idx.kind, EK::Load(_)) => (pointer_casts(p, ptr), true),
            _ => (dst, false),
        };
        let EK::Addr(arr) = &array.kind else { return None };
        let EK::Member(record, off) = &arr.kind else {
            return None;
        };
        let EK::Deref(ptr) = &record.kind else { return None };
        if *off == 0 || !matches!(ptr.kind, EK::Load(_)) {
            return None;
        }
        let Type::Array(elem, _) = *p.ty(p.unqual(arr.ty)) else {
            return None;
        };
        let size = inner_array_size(p, arr, p.size_of(elem)?)?;
        let base = if step {
            // Only the root captured while evaluating this argument.
            let base = ctx.tm.add_const(root?, *off as u64);
            if ctx.tm.const_diff(addr, base).is_some_and(|d| d >= size as u64) {
                return None;
            }
            base
        } else {
            addr
        };
        Some((base, size))
    }

    /// Keep the function's identity for a directly passed callback (#301).
    /// A numeric constant equal to the chosen address carries no such identity.
    /// Walk the completed event's groups so nested calls, structure arguments
    /// and the hidden result pointer all leave the right argument index.
    fn note_callbacks(&mut self, args: &[Expr], hidden: usize) {
        if self.env.shared_callbacks.is_empty() {
            return;
        }
        let p = self.prog();
        let ev = self.events.last_mut().expect("the call event");
        let mut index = hidden;
        for (mut arg, &(words, _)) in args.iter().zip(ev.fp.groups.iter().skip(hidden)) {
            while let EK::Cast(inner) | EK::Addr(inner) = &arg.kind
                && p.is_ptr(arg.ty)
            {
                arg = inner;
            }
            if words == 1
                && let EK::Func(fid) = arg.kind
                && self.env.shared_callbacks.contains_key(&fid)
            {
                ev.callbacks.push((index, fid));
            }
            index += words;
        }
    }

    /// Argument values of a call to unknown code, as the sequence of integers the AAPCS passes.
    fn event_args(&mut self, ctx: &mut Ctx, args: &[Expr]) -> R<Vec<(T, bool)>> {
        let p = self.prog();
        let mut vals = Vec::with_capacity(args.len());
        self.pending_masks.clear();
        // An argument may itself contain a call, which has a signature of its own: collect
        // this call's locally and hand it over once every argument has been evaluated.
        let mut fp = crate::sym::FpSig::default();
        for a in args {
            let before = vals.len();
            let class = match crate::hardfp::candidate(p, a.ty) {
                Ok(class) => class,
                Err(crate::hardfp::UnionFp) => {
                    fp.unmodelled = true;
                    fp.unmodelled_why = Some(crate::hardfp::unmodelled(p, a.ty));
                    None
                }
            };
            self.event_arg(ctx, a, &mut vals)?;
            fp.groups.push((vals.len() - before, class));
        }
        self.pending_fp = fp;
        let words: Vec<T> = vals.iter().map(|v| v.0).collect();
        self.note_tail_call(ctx, &words, false);
        Ok(vals)
    }

    /// One argument of a call to unknown code, as the integers the AAPCS passes.
    fn event_arg(&mut self, ctx: &mut Ctx, a: &Expr, vals: &mut Vec<(T, bool)>) -> R<()> {
        let p = self.prog();
        {
            if let Some(why) = p.vector_call_refused(a.ty) {
                return self.unsupported(why, a);
            }
            if let Type::Record(_) = p.ty(a.ty) {
                let addr = self.eval(ctx, a)?;
                // A structure is passed as its words; one that needs 8-byte alignment starts like a 64-bit integer.
                let size = p.size_of(a.ty).unwrap_or(0);
                if size == 0 {
                    return self.unsupported("empty structure passed by value to an external function", a);
                }
                // Padding (inside the structure and up to the next word) holds unspecified
                // bits: only the value bits of each word are compared with what the binary passes.
                let vm = p.value_mask(a.ty);
                let mut off = 0;
                while off < size {
                    let n = if off == 0 && p.natural_align_of(a.ty) == 8 {
                        8
                    } else {
                        4
                    };
                    let have = n.min(size - off);
                    let w = ctx.tm.add_const(addr, off as u64);
                    let v = self.read(ctx, w, have as u8);
                    let v = ctx.tm.zext(v, (n * 8) as u8);
                    let m = (0..n).fold(0u64, |m, i| {
                        m | (vm.get((off + i) as usize).copied().unwrap_or(0) as u64) << (8 * i)
                    });
                    if m != mask((n * 8) as u8) {
                        self.pending_masks.push((vals.len(), m));
                    }
                    vals.push((v, false));
                    off += n;
                }
                return Ok(());
            }
            if !p.is_scalar(a.ty) {
                return self.unsupported("non-integer argument", a);
            }
            vals.push((self.eval(ctx, a)?, p.is_signed(a.ty)));
        }
        Ok(())
    }

    /// How a call to unknown code returns a value of type `ret_ty`: (bits, signed) of the register value.
    fn event_ret(&self, e: &Expr, ret_ty: TypeId) -> R<Option<(u8, bool)>> {
        let p = self.prog();
        if ret_ty == VOID {
            return Ok(None);
        }
        if let Some(why) = p.vector_call_refused(ret_ty) {
            return self.unsupported(why, e);
        }
        if p.is_vector(ret_ty) {
            // AAPCS32 §6.4: a 64-bit containerized vector comes back in r0-r1 and a
            // 128-bit one in r0-r3. This symbol is r0-r1; `event_result` adds r2-r3.
            return Ok(Some((64, false)));
        }
        if let Type::Record(_) = p.ty(ret_ty) {
            // Up to four bytes come back in r0; anything larger through a hidden pointer argument.
            return match p.size_of(ret_ty) {
                Some(1..=4) => Ok(Some((32, false))),
                _ => self.unsupported("external function returning a structure larger than 4 bytes", e),
            };
        }
        if !p.is_scalar(ret_ty) {
            return self.unsupported("call returning a non-integer value", e);
        }
        Ok(Some((p.bits(ret_ty), p.is_signed(ret_ty))))
    }

    /// The value of a call expression given the register value the callee returned.
    fn event_result(&mut self, ctx: &mut Ctx, ret_ty: TypeId, r: Option<T>) -> R<T> {
        let p = self.prog();
        let Some(r) = r else { return Ok(ctx.tm.konst(32, 0)) };
        if p.is_vector(ret_ty) {
            // The registers hold the vector as if loaded from the address of its
            // first lane: r0-r1 are its first eight bytes, r2-r3 the next eight.
            let t = self.temp(ctx, "call");
            ctx.mem_write(&mut self.mem, t, 8, r);
            if p.size_of(ret_ty) == Some(16) {
                // (The event that returned `r`: the latest, or an earlier call of a
                // pure function whose value this one repeats.)
                let Some(k) = (self.events.iter()).rposition(|ev| ev.ret.is_some_and(|x| x.0 == r)) else {
                    return Err(Stop::Unsupported("vector result of a call that is not compared".into()));
                };
                let high = match self.events[k].ret_high {
                    Some(high) => high,
                    None => {
                        let high = ctx.event_sym(&format!("ret{k}.high:{}", self.events[k].name), 64);
                        self.events[k].ret_high = Some(high);
                        high
                    }
                };
                let a = ctx.tm.add_const(t, 8);
                ctx.mem_write(&mut self.mem, a, 8, high);
            }
            return Ok(t);
        }
        if let Type::Record(_) = p.ty(ret_ty) {
            let size = p.size_of(ret_ty).unwrap_or(4) as u8;
            let t = self.temp(ctx, "call");
            let v = ctx.tm.trunc(r, size * 8);
            ctx.mem_write(&mut self.mem, t, size, v);
            return Ok(t);
        }
        if p.is_float(ret_ty) {
            ctx.input_float(r)?;
        }
        Ok(r)
    }

    /// Which function does the pointer value `v` designate?  A value the path condition pins is
    /// looked up directly; otherwise every function of the program that the binary contains is
    /// tried in address order, as far as its type allows calling it through this pointer.  None
    /// when the pointer is none of them: the callee is unknown code.
    fn resolve_callee(&mut self, ctx: &mut Ctx, v: T, ft: Option<&FuncType>) -> R<Option<u32>> {
        if let Some(a) = ctx.unique_value(v) {
            let a = a as u32;
            return Ok(match self.env.addr_to_func.get(&(a & !1)) {
                Some(&id) => Some(id),
                None => self.env.ext_funcs.get(&(a | 1)).copied(),
            });
        }
        for &(addr, id) in &self.env.targets {
            let k = ctx.tm.konst(32, (addr | 1) as u64);
            let c = ctx.tm.eq(v, k);
            if ft.is_some_and(|ft| {
                !self
                    .prog()
                    .funcs_may_be_compatible_strict(ft, &self.prog().funcs[id as usize].ty, 0)
            }) {
                // Calling a function through a pointer to an incompatible type is undefined
                // (C11 6.5.2.2p9): under the assumption that the source has none, the pointer
                // is not this function.  (A pointer to `void` is no more compatible with a
                // pointer to a structure here than anywhere else: see
                // `Program::may_be_compatible_strict`; #83.)
                let ne = ctx.tm.not(c);
                ctx.assume(ne)?;
            } else {
                ctx.fork_kind = 5;
                if ctx.branch(c)? {
                    return Ok(Some(id));
                }
            }
        }
        Ok(None)
    }

    /// A call through a pointer to unknown code: an observable event whose target (compared
    /// with the address the binary branches to) is the pointer value itself.
    fn indirect_call(&mut self, ctx: &mut Ctx, e: &Expr, callee: &Expr, target: T, args: &[Expr]) -> R<T> {
        let p = self.prog();
        let ft = match p.pointee(callee.ty).map(|t| p.ty(t)) {
            Some(Type::Func(ft)) => ft.clone(),
            _ => return self.unsupported("call through a non-function pointer", e),
        };
        let vals = self.event_args(ctx, args)?;
        let ret = self.event_ret(e, ft.ret)?;
        self.fp_sig(&ft);
        // A non-secure call (`cmse_nonsecure_call`) is an event of its own kind: the binary
        // must make it as one (`verify::nonsecure_call`), to the address with bit 0 cleared,
        // which is what the architecture's `BLXNS` takes to mean "switch to the non-secure
        // state" (ACLE, the security extension's `cmse_nonsecure_call`).
        let (name, target) = if ft.nonsecure {
            let even = ctx.tm.konst(32, !1u32 as u64);
            (NONSECURE, ctx.tm.and(target, even))
        } else {
            (INDIRECT, target)
        };
        self.indirect.push((self.events.len(), target));
        let r = self.event(ctx, name, vals, ret, false);
        self.note_callbacks(args, 0);
        let had = r.is_some();
        let r = self.event_result(ctx, ft.ret, r)?;
        if had && self.prog().unqual(ft.ret) == BOOL {
            // A `_Bool` comes back as 0 or 1, whoever the callee is (see `call`).
            let two = ctx.tm.konst(ctx.tm.width(r), 2);
            let ok = ctx.tm.ult(r, two);
            ctx.assume(ok)?;
        }
        Ok(r)
    }

    /// Complete the hard-float signature of the pending call from the callee's type.
    fn fp_sig(&mut self, ft: &FuncType) {
        self.pending_fp.variadic = ft.variadic;
        match crate::hardfp::candidate(self.prog(), ft.ret) {
            Ok(r) => self.pending_fp.ret = r,
            Err(crate::hardfp::UnionFp) => {
                self.pending_fp.unmodelled = true;
                self.pending_fp.unmodelled_why = Some(crate::hardfp::unmodelled(self.prog(), ft.ret));
            }
        }
    }

    /// An integer result reached from entry by parameter-only tests that are already
    /// decided on this path. A block with operations needs the ordinary call model.
    fn early_value(&mut self, ctx: &mut Ctx, fid: u32, args: &[Expr]) -> R<Option<T>> {
        let p = self.prog();
        let f = &p.funcs[fid as usize];
        if f.variadic_def || !p.is_integer(f.ty.ret) || args.len() != f.nparams || !args.iter().all(|a| plain_arg(p, a))
        {
            return Ok(None);
        }
        let Some(body) = &f.body else { return Ok(None) };
        let mut b = 0;
        for _ in 0..8 {
            let Some(block) = body.blocks.get(b) else { break };
            if !block.ops.is_empty() {
                break;
            }
            b = match &block.term {
                Term::Jump(to) => *to,
                Term::Br(e, yes, no) => match self.early_test(ctx, fid, args, e)? {
                    Some(true) => *yes,
                    Some(false) => *no,
                    None => break,
                },
                Term::Ret(Some(e)) if plain(p, e, Some(f.nparams)) => {
                    let result = Expr {
                        kind: EK::Cast(Box::new(with_args(p, fid, e, args))),
                        ty: f.ty.ret,
                        loc: e.loc,
                    };
                    return self.eval(ctx, &result).map(Some);
                }
                _ => break,
            };
        }
        Ok(None)
    }

    /// Follow short-circuit evaluation through the operands the call actually evaluates.
    fn early_test(&mut self, ctx: &mut Ctx, fid: u32, args: &[Expr], e: &Expr) -> R<Option<bool>> {
        let p = self.prog();
        match &e.kind {
            EK::LogAnd(a, b) | EK::LogOr(a, b) => {
                let short = matches!(e.kind, EK::LogOr(..));
                match self.early_test(ctx, fid, args, a)? {
                    Some(value) if value != short => self.early_test(ctx, fid, args, b),
                    known => Ok(known),
                }
            }
            EK::LogNot(a) => Ok(self.early_test(ctx, fid, args, a)?.map(|value| !value)),
            _ if plain(p, e, Some(args.len())) => {
                let test = with_args(p, fid, e, args);
                let value = self.eval(ctx, &test)?;
                let cond = ctx.tm.nonzero(value);
                if ctx.tm.is_true(cond) || ctx.implied_briefly(cond) {
                    return Ok(Some(true));
                }
                let other = ctx.tm.not(cond);
                Ok((ctx.tm.is_true(other) || ctx.implied_briefly(other)).then_some(false))
            }
            _ => Ok(None),
        }
    }

    fn event(
        &mut self,
        ctx: &mut Ctx,
        name: &str,
        args: Vec<(T, bool)>,
        ret: Option<(u8, bool)>,
        noreturn: bool,
    ) -> Option<T> {
        let name = self.env.canon.get(name).map_or(name, |n| n.as_str());
        let k = self.events.len();
        self.private_malloc = None;
        // An arbitrary callee may release storage. Do not carry the
        // disjointness of a live allocation across such a call.
        if !self.allocations.is_empty()
            && !(self.pending_library
                && matches!(
                    name,
                    "malloc" | "calloc" | "realloc" | "aligned_alloc" | "memcpy" | "memset" | "memmove" | "memcmp"
                ))
        {
            self.allocations.clear();
        }
        if (self.rt_seen || self.rt_watch_all) && !self.rt_model.is_empty() {
            // The callee may jump back to a call that may return twice: the binary must then
            // hold the values the modelled locals have now (see `verify::RtPath`).
            let p = self.prog();
            let f = &p.funcs[self.frames[0].func as usize];
            // Member slots are always volatile and never marked dirty.
            let model: Vec<(u32, u8)> = (self.rt_model.iter().copied())
                .filter(|&(i, _)| {
                    !self.rt_dirty.contains(&i) || f.locals.get(i as usize).is_none_or(|l| p.is_volatile(l.ty))
                })
                .collect();
            let vals = self.rt_values(ctx, &model);
            self.rt_snaps.push((k, vals.into_iter().map(|v| (v.0, v.2)).collect()));
        }
        let ret = ret.map(|(w, signed)| (ctx.event_sym(&format!("ret{k}:{name}"), w), signed));
        if noreturn {
            self.pending_range = None;
            self.pending_pure = false;
            self.pending_locals = None;
            self.pending_world = None;
            self.pending_string = None;
        }
        // The statics a copy, fill or trial of `free` cannot reach, with their values now.
        let kept = match (self.pending_world, self.pending_free.take()) {
            (Some((dst, n)), _) => self.sealed_apart(ctx, dst, n),
            (_, Some(unknown)) => self.free_statics(ctx, unknown),
            _ => Vec::new(),
        };
        let kept = self.keep_statics(ctx, kept);
        // The range of world memory a copy, fill or string call writes in.
        let range = self.pending_world.or(self.pending_string.take());
        // And what this path stored or loaded in world memory, with its values now (see
        // `world_outside`).
        let outside = match range {
            Some(_) => self.world_outside(ctx),
            None => Vec::new(),
        };
        let dst_n = self.pending_world;
        // A fill: what world memory after the call holds in the range (see `Ctx::filled`).
        let fill = (dst_n.filter(|_| name == "memset" && args.len() == 3))
            .map(|(dst, n)| (dst, n, ctx.tm.trunc(args[1].0, 8)));
        // What an output function of the library is given to write, where it is a string of
        // constants at a constant address (see `verify::output_call`).
        let mut strings = Vec::new();
        if crate::c::ast::output_builtin(name) != 0 {
            for (i, &(v, _)) in args.iter().enumerate() {
                if ctx.tm.width(v) == 32
                    && ctx.tm.as_const(v).is_some()
                    && self.literal(ctx, v).is_none()
                    && let Some(s) = self.constant_string(ctx, v)
                {
                    strings.push((i, s));
                }
            }
        }
        // Where the string the library's `strcat` appends to ends (before `escapes` makes
        // the local it may be in unknown).
        let strcat = name == "strcat" && args.len() == 2 && self.pending_library && ctx.tm.width(args[0].0) == 32;
        let appends_at = strcat.then(|| self.string_end(ctx, args[0].0)).flatten();
        let escaped = self.escapes(ctx, &args, k, noreturn);
        self.pending_world = None;
        // A library function that writes only a local, or nothing at all, or a function of
        // the program that stores only in locals of the caller (`written_locals`): world
        // memory is what it was.  (The local is one of the objects the call can reach, which
        // `escapes` made unknown where the call may write it.)
        let keeps_world = self.pending_range.take().is_some()
            | std::mem::take(&mut self.pending_pure)
            | self.pending_locals.take().is_some();
        let writes = if keeps_world {
            self.mem.world.clone()
        } else {
            std::mem::take(&mut self.mem.world)
        };
        self.events.push(Event {
            origin: None,
            name: name.to_string(),
            args,
            arg_masks: std::mem::take(&mut self.pending_masks),
            callbacks: Vec::new(),
            writes,
            epoch: self.mem.epoch,
            ret,
            noreturn,
            escaped,
            exposed: self.mem.exposed.clone(),
            asm: None,
            returns_twice: false,
            fp: std::mem::take(&mut self.pending_fp),
            keeps_world,
            can_elide: false,
            ret_high: None,
            private_heap: false,
            kept: kept.iter().map(|&(a, n, _)| (a, n)).collect(),
            outside: outside.iter().map(|&(a, n, _, _)| (a, n)).collect(),
            range: range.filter(|_| !keeps_world),
            copy_member: None,
            fill: fill.filter(|_| !keeps_world),
            library: std::mem::take(&mut self.pending_library),
            rust_memory: false,
            builtin: false,
            ret_at: None,
            ub_len: ctx.ub.len(),
            builtins_off: self.builtins_off(),
            strings,
            appends_at,
            appends: None,
            regs: self.reserved.clone(),
        });
        if !keeps_world {
            // The callee may have changed any world memory.
            self.mem.epoch += 1;
            self.mem.fill = fill.map(|(d, n, b)| (self.mem.epoch, d, n, b));
            // But for the bytes outside the range a copy, fill or string call writes.
            if let Some((dst, n)) = range {
                for (a, size, v, float) in outside {
                    let after = self.peek_raw(ctx, a, size);
                    let after = ctx.indet_read(after);
                    let v = outside_value(ctx, a, size, v, after, dst, n);
                    ctx.mem_write_typed(&mut self.mem, a, size, v, float);
                }
            }
            // But for what it cannot reach.
            for (a, n, v) in kept {
                ctx.mem_write(&mut self.mem, a, n, v);
            }
        }
        ret.map(|r| r.0)
    }

    /// The length of the string at `d` where the path shows it: the index of the first byte
    /// that is a null constant, every byte before it being shown not to be null, by its
    /// value or by what the path leaves possible for it (`'0' + v % 10`), as `strlen_lead`
    /// takes a byte to be.  A byte the path did not store ends the search without a length.
    ///
    /// For the destination of the library's `strcat(d, s)`: with a length of `k` the call
    /// writes what `strcpy(d + k, s)` writes (C11 7.24.3.1p2, 7.24.2.3p2), which GCC calls
    /// (see `verify::appended_at`).
    ///
    /// The bytes are read as memory holds them (`read_raw`: contents a merged region left
    /// indeterminate on one of its ways are not known), at most 256 of them and at most
    /// `ASKED` asked of the solver; these reads are not the program's, and are not counted.
    fn string_end(&mut self, ctx: &mut Ctx, d: T) -> Option<u64> {
        const ASKED: u32 = 8;
        let counts = (self.loads, self.world_loads, ctx.exposed_accesses);
        let mut asked = 0;
        let mut end = None;
        for i in 0..256u64 {
            let a = ctx.tm.add_const(d, i);
            let b = self.read_raw(ctx, a, 1);
            let nz = ctx.tm.nonzero(b);
            match ctx.tm.as_const(nz) {
                Some(0) => {
                    end = Some(i);
                    break;
                }
                Some(_) => {}
                None => {
                    let stored = !matches!(ctx.tm.node(b), crate::term::Node::Load(..));
                    if !stored || asked == ASKED || !ctx.implied_briefly(nz) {
                        break;
                    }
                    asked += 1;
                }
            }
        }
        (self.loads, self.world_loads, ctx.exposed_accesses) = counts;
        end
    }

    /// The rest of the string literal `ptr` points into, if it is a constant pointer into one.
    /// The string at `ptr` (without its terminator) if every byte of it is a constant of the
    /// program: a `const` array as well as a string literal.
    fn constant_string(&mut self, ctx: &mut Ctx, ptr: T) -> Option<Vec<u8>> {
        let mut s = Vec::new();
        for i in 0..256u64 {
            let a = ctx.tm.add_const(ptr, i);
            let loads = self.loads;
            let b = self.read(ctx, a, 1);
            self.loads = loads;
            match ctx.tm.as_const(b)? {
                0 => return Some(s),
                c => s.push(c as u8),
            }
        }
        None
    }

    /// Of two operands of `strcmp`, is one the empty string literal: `Some(true)` for the
    /// first, `Some(false)` for the second (`None` for both: the call is a constant).
    fn empty_operand(&self, ctx: &mut Ctx, a: T, b: T) -> Option<bool> {
        let empty =
            |this: &Self, ctx: &mut Ctx, v: T| this.literal(ctx, v).and_then(c_str).is_some_and(<[u8]>::is_empty);
        match (empty(self, ctx, a), empty(self, ctx, b)) {
            (true, false) => Some(true),
            (false, true) => Some(false),
            _ => None,
        }
    }

    /// The value of a call of the library's `strcmp` on two string literals, which a compiler
    /// for a hosted implementation computes itself.  Any value of the right sign is a correct
    /// result (C11 7.24.4.2); the proof accepts one of them (the one compilers produce), which
    /// can only make it stricter.  (None unless both are literals.)
    fn literal_strcmp(&self, ctx: &mut Ctx, vals: &[T]) -> Option<T> {
        if vals.len() != 2 {
            return None;
        }
        let (a, b) = (self.literal(ctx, vals[0])?, self.literal(ctx, vals[1])?);
        let (a, b) = (c_str(a)?, c_str(b)?);
        // (A hosted program's compiler: where nothing says the program is one, the path
        // says that it was read so.)
        ctx.hosted_guessed |= !self.env.hosted_known;
        if !self.env.hosted {
            return None;
        }
        Some(match a.cmp(b) {
            std::cmp::Ordering::Equal => ctx.tm.konst(32, 0),
            std::cmp::Ordering::Less => ctx.tm.konst(32, u32::MAX as u64),
            std::cmp::Ordering::Greater => ctx.tm.konst(32, 1),
        })
    }

    pub(crate) fn literal(&self, ctx: &mut Ctx, ptr: T) -> Option<&'a [u8]> {
        let p = self.prog();
        if let Some(a) = ctx.tm.as_const(ptr) {
            return p.strings.iter().zip(&self.env.str_addr).find_map(|(s, sa)| {
                let o = (a as u32).checked_sub((*sa)?)? as usize;
                s.get(o..).filter(|r| !r.is_empty())
            });
        }
        let (base, off) = ctx.private_split(ptr)?;
        let sid = *self.str_bases.get(&base)?;
        let o = ctx.tm.as_const(off)? as usize;
        p.strings[sid as usize].get(o..)
    }

    /// If `v` is computed from the address of a live local object, that object is from now on
    /// reachable from outside.
    ///
    /// Not only a pointer into the object: any value computed from its address, such as one byte
    /// of it (code that serialises a pointer into a byte buffer stores it a byte at a time).
    /// Whoever reads the bytes back can put the pointer together again, and the object lives
    /// until the end of its block whatever copies of its address there are: code outside the
    /// function may read and write it through any of them while it does.  Treating more objects
    /// as reachable than can be is safe: the source then lets the callee change them, so the
    /// binary must keep them in memory, where the callee can, and read them back after the call.
    fn note_escape(&mut self, ctx: &mut Ctx, v: T) {
        for base in ctx.address_bases(v) {
            // For example, a value saved from a load in an earlier block
            // can still contain a test for aliasing a local of that block.
            if !self.objs.contains_key(&base) || self.ended_locals.contains(&base) {
                continue;
            }
            if let Some(i) = self.borrowing.iter().position(|&b| b == base) {
                // Reachable some other way than through the borrowed pointer: handed over.
                self.borrowing.swap_remove(i);
            } else if !self.escaped.contains(&base) {
                self.escaped.push(base);
            }
        }
    }

    /// Local objects the callee of call number `k` can reach: those whose address is passed now or was
    /// passed to an earlier call, and those pointed to from inside such objects.  Their contents are
    /// recorded for comparison with the binary's stack and then replaced by fresh symbols, since the
    /// callee may have written to them.
    ///
    /// Bytes the C program never wrote hold indeterminate values; no conforming callee can depend on
    /// them, so the binary is free to hold anything there and they are not compared.
    fn escapes(&mut self, ctx: &mut Ctx, args: &[(T, bool)], k: usize, noreturn: bool) -> Vec<Escaped> {
        let borrow = std::mem::take(&mut self.pending_borrow);
        self.borrowing.clear();
        for (i, &(v, _)) in args.iter().enumerate() {
            if borrow.get(i) == Some(&true)
                && ctx.tm.width(v) == 32
                && let Some((base, _)) = ctx.private_split(v)
                && self.objs.contains_key(&base)
                && !self.ended_locals.contains(&base)
                && !self.dyn_objs.contains_key(&base)
                && !self.escaped.contains(&base)
            {
                // For the duration of this call only, unless something below says otherwise.
                self.escaped.push(base);
                self.borrowing.push(base);
            } else {
                self.note_escape(ctx, v);
            }
        }
        // A pointer to a local stored in memory the callee can read hands the local over as well.
        let stored: Vec<T> = self
            .mem
            .world
            .iter()
            .filter(|w| w.havoc.is_none())
            .map(|w| w.val)
            .collect();
        for v in stored {
            self.note_escape(ctx, v);
        }
        // A call of `memcpy`, `memmove`, `memset` or `strncpy` writes only its destination
        // range, and a string copy or formatting call into a local only that local from its
        // destination on (see `copy_range`, `string_into_local`): every other byte of the
        // objects it can reach keeps its value.  A pure library function writes none of them
        // (`Some(None)`).
        let range = match self.pending_range {
            Some((dst, n)) if !noreturn => self.copy_range(ctx, dst, n).map(Some),
            _ if self.pending_pure && !noreturn => Some(None),
            _ => None,
        };
        // A copy or fill into memory of the world writes only inside the object its
        // destination points into (see `copy_range`), and a pointer that cannot point into a
        // local (see `Ctx::may_point_into`: computed before anyone outside the function knew
        // the local's address, and not from the address itself) points into another object:
        // the local keeps every byte.
        let untouched: Vec<T> = match self.pending_world {
            Some((dst, _)) if !noreturn && !ctx.mentions_private(dst) => (self.escaped.iter().copied())
                .filter(|b| {
                    (self.mem.exposed.iter())
                        .find(|x| x.base == *b)
                        .is_none_or(|x| !ctx.may_point_into(dst, x))
                })
                .collect(),
            _ => Vec::new(),
        };
        // A function of the program that stores only in some locals of the caller (see
        // `written_locals`): every other local it can reach keeps every byte, and those are
        // unknown after it, whole.
        let written = self.pending_locals.clone().filter(|_| !noreturn);
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.escaped.len() {
            let base = self.escaped[i];
            i += 1;
            let (size, name) = self.objs[&base].clone();
            if let Some(&total) = self.dyn_objs.get(&base) {
                // Every byte the program wrote is in the object's log; a pointer stored there
                // hands over what it points to.
                let log = ctx
                    .region(base)
                    .and_then(|r| self.mem.private.get(&r))
                    .cloned()
                    .unwrap_or_default();
                for w in &log {
                    if w.havoc.is_none() {
                        self.note_escape(ctx, w.val);
                    }
                }
                out.push(Escaped {
                    base,
                    align: self.obj_aligns.get(&base).copied().unwrap_or(4),
                    size: 0,
                    dynamic: Some(Box::new(crate::sym::DynEscaped {
                        size: total,
                        log,
                        havoc: None,
                    })),
                    name,
                    pre: Vec::new(),
                    post: Vec::new(),
                    ty: self.obj_types.get(&base).copied(),
                });
                continue;
            }
            let mut pre = Vec::new();
            let mut off = 0;
            while off < size {
                let n: u8 = if size - off >= 4 { 4 } else { 1 };
                let a = ctx.tm.add_const(base, off as u64);
                // (Contents a merged region left indeterminate on one way only are compared
                // on the other: see `Ctx::indet_join`.)
                let v = self.read_raw(ctx, a, n);
                if !ctx.mentions_uninit(v) {
                    pre.push((off, n, Some(v)));
                    self.note_escape(ctx, v);
                } else {
                    for j in 0..n as u32 {
                        let a = ctx.tm.add_const(base, (off + j) as u64);
                        let b = self.read_raw(ctx, a, 1);
                        let b = if ctx.mentions_uninit(b) { None } else { Some(b) };
                        if let Some(b) = b {
                            self.note_escape(ctx, b);
                        }
                        pre.push((off + j, 1, b));
                    }
                }
                off += n as u32;
            }
            out.push(Escaped {
                base,
                size,
                align: self.obj_aligns.get(&base).copied().unwrap_or(4),
                dynamic: None,
                name,
                pre,
                post: Vec::new(),
                ty: self.obj_types.get(&base).copied(),
            });
        }
        // What the callee only borrowed is the caller's own again when it returns.
        let lent = std::mem::take(&mut self.borrowing);
        self.escaped.retain(|b| !lent.contains(b));
        // From the callee's return on, pointers of unknown origin may point into these objects.
        for e in &out {
            if !lent.contains(&e.base) && !self.mem.exposed.iter().any(|x| x.base == e.base) {
                // The object is aligned as its type requires (C11 6.2.8), as every local is
                // (see where locals are made: there it is said only of arrays and
                // structures, to keep a fact per scalar off every question).  Said here too
                // of an exposed scalar: a read through a pointer of unknown target that may
                // land in it is then known to either coincide with it or miss it when the
                // pointer is aligned for the same size, and is built as one word rather than
                // byte by byte (`Ctx::read_log`), as the binary's is (its stack slots are
                // aligned by the stack pointer).  The binary's placement of the object is
                // checked against this alignment where the two are identified
                // (`verify::aligned`), so the assumption is one the binary must meet.
                if e.dynamic.is_none() && e.align > 1 && e.align.is_power_of_two() {
                    let bits = e.align.clamp(1, 8).trailing_zeros() as u8;
                    let low = ctx.tm.extract(e.base, 0, bits);
                    let zero = ctx.tm.konst(bits, 0);
                    let ok = ctx.tm.eq(low, zero);
                    // (`base` is the object's own symbol, never a constant: `ok` is not false.)
                    if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                        ctx.ub.push(ok);
                    }
                }
                // (A new lifetime of an object that ended one: see `retire`.)
                self.dead_exposed.retain(|d| d.base != e.base);
                self.mem.exposed.push(crate::sym::Exposed {
                    base: e.base,
                    size: e.size,
                    dyn_size: e.dynamic.as_ref().map(|d| d.size),
                    // (After a call that leaves world memory as it was, pointers read
                    // from it may be read again: from the snapshot it is in on.)
                    since: self.mem.epoch
                        + u32::from(
                            self.pending_range.is_none() && !self.pending_pure && self.pending_locals.is_none(),
                        ),
                    since_event: (k as u32).saturating_add(1),
                    alias: None,
                    old: Vec::new(),
                });
            }
        }
        if !noreturn {
            for (j, e) in out.iter_mut().enumerate() {
                if let Some(d) = &mut e.dynamic {
                    // The callee may have written all of it: unknown contents from here on.
                    let id = crate::sym::HAVOC_BASE
                        + ((ctx.seg & 0xff) << 20)
                        + ((k as u32 & 0x3fff) << 6)
                        + (j as u32 & 63);
                    d.havoc = Some(id);
                    ctx.mem_havoc(&mut self.mem, e.base, d.size, id, e.base);
                    continue;
                }
                let range = if untouched.contains(&e.base) { Some(None) } else { range };
                let range = match &written {
                    Some(locals) if !locals.contains(&e.base) => Some(None),
                    _ => range,
                };
                if let Some(written) = range {
                    // Bytes outside [lo, hi) of the destination's object, and every byte of
                    // the other objects, keep the value they had (the same value on both
                    // sides: the binary's was found equal to it at the call, see
                    // `Escaped::kept`).  A byte the program left indeterminate is indeterminate
                    // after the call as before it: it gets no symbol, which only a call the
                    // binary makes would give the binary's byte too (GCC computes the `strlen`
                    // of a local it has stored the first bytes of, makes no call, and leaves
                    // the rest of the local as it is), and no later callee is shown it.
                    // A word of the record that the range covers in part is recorded as its
                    // bytes first: those outside the range keep their values too (OneKey's
                    // `se_verifyPin`: `pin_buf[0]`, below `memcpy(pin_buf + 1, ...)`).  The
                    // bytes of a word are the word (little-endian), so the comparison at the
                    // call is the same.
                    if let Some((dbase, lo, hi)) = written
                        && e.base == dbase
                    {
                        let mut split = Vec::with_capacity(e.pre.len());
                        for &(off, n, v) in &e.pre {
                            let partly = off < lo && off + n as u32 > lo || off < hi && off + n as u32 > hi;
                            match v {
                                Some(v) if n > 1 && partly => {
                                    for j in 0..n {
                                        let b = ctx.tm.extract(v, 8 * j, 8);
                                        split.push((off + j as u32, 1, Some(b)));
                                    }
                                }
                                _ => split.push((off, n, v)),
                            }
                        }
                        e.pre = split;
                    }
                    for j in 0..e.pre.len() {
                        let (off, n, v) = e.pre[j];
                        let outside =
                            written.is_none_or(|(dbase, lo, hi)| e.base != dbase || off + n as u32 <= lo || off >= hi);
                        match v {
                            // (Contents indeterminate on some way are not kept: both sides
                            // go on with the same unknown, see `Ctx::indet_join`.)
                            Some(v) if outside && ctx.indet_in(v).is_empty() => e.post.push((off, n, v)),
                            None if outside => {}
                            _ => {
                                let v = ctx.event_sym(&esc_name(k, &e.name, off, n), n * 8);
                                let a = ctx.tm.add_const(e.base, off as u64);
                                ctx.mem_write(&mut self.mem, a, n, v);
                                e.post.push((off, n, v));
                            }
                        }
                    }
                    continue;
                }
                let mut off = 0;
                while off < e.size {
                    let n: u8 = if e.size - off >= 4 { 4 } else { 1 };
                    let v = ctx.event_sym(&esc_name(k, &e.name, off, n), n * 8);
                    let a = ctx.tm.add_const(e.base, off as u64);
                    ctx.mem_write(&mut self.mem, a, n, v);
                    e.post.push((off, n, v));
                    off += n as u32;
                }
            }
        }
        out
    }

    /// A pointer `x` is compared with `y` (or tested for null, `y` then 0): if `x` was
    /// formed on this path by a step forward from a pointer `from` (see `forward`) and `y`
    /// is null or `from` itself, assume, as a condition for defined behaviour, that `x`
    /// lies above `from`.
    ///
    /// Sound because the step was taken on this path: `from + k` (k > 0, less than
    /// PTRDIFF_MAX bytes) is defined only when `from` points into an object and the sum
    /// into the same object or one past its end (C11 6.5.6p8), and no object wraps around
    /// the end of the address space (see `no_wrap`), so `from <= from + k` on every
    /// execution without undefined behaviour.  That also makes `from + k` not null: it
    /// would be 0 only by wrapping.  (A null `from` points to no object: the step on it is
    /// undefined too.)  GCC relies on it and deletes `if ((T *)(buf + 36) == NULL)`.  A step
    /// of 0 (`p + 0`) is not remembered, so a pointer that may be null keeps its test.
    /// Assumed only where a comparison needs it, as the copies of `forward` are, not at every
    /// step, where the solver would carry it on every path.
    ///
    /// And a pointer formed by pointer arithmetic (`from + n`, `from - k`, see `steps`)
    /// compared with null is null exactly when `from` is, assumed as a condition for defined
    /// behaviour too.  If `from` is null, it points to no object and the arithmetic is defined
    /// only for a step of 0 (C11 6.5.6p8 leaves even that undefined; C2y and both compilers
    /// define it, giving null), so the result is null.  If not, `from` points into an object
    /// or one past its end and so does the result (6.5.6p8): one into an object compares
    /// unequal to a null pointer (6.3.2.3p3), and one past its end is null only if the
    /// object ends at the top of the address space, which no object does (`no_wrap`).  GCC
    /// deletes `if ((T *)(buf - 8) == NULL)`, and clang tests `p + n == NULL` as `p == NULL`.
    /// A step of 0 (`p + 0`) gives `from` itself, of which nothing is assumed: a pointer that
    /// may be null keeps its test.
    fn forward_compared(&mut self, ctx: &mut Ctx, x: T, y: T) {
        if self.forward.is_empty() && self.steps.is_empty() {
            return;
        }
        let null = ctx.tm.as_const(y) == Some(0);
        // Follow a null test through *all* the steps taken on this path.
        // For &p->data + n, equality with null implies &p->data was null,
        // which the nonzero member offset rules out (#223). Increments
        // followed by decrements may lead back to the same term.
        let mut pending = vec![x];
        let mut i = 0;
        while i < pending.len() {
            let ptr = pending[i];
            i += 1;
            for &(from, to) in &self.forward {
                if to != ptr || (!null && from != y) {
                    continue;
                }
                let ok = ctx.tm.ule(from, ptr);
                if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                    ctx.ub.push(ok);
                }
            }
            if !null {
                break;
            }
            for &(from, to) in &self.steps {
                if to != ptr {
                    continue;
                }
                let a = ctx.tm.eq(from, y);
                let b = ctx.tm.eq(ptr, y);
                let ok = ctx.tm.eq(a, b);
                if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                    ctx.ub.push(ok);
                }
                if !pending.contains(&from) {
                    pending.push(from);
                }
            }
        }
    }

    /// Remember that `to` was formed from `from` by a step forward (see `forward`).
    fn note_forward(&mut self, from: T, to: T) {
        if self.forward.contains(&(from, to)) {
            return;
        }
        if self.forward.len() >= MAX_FORWARD {
            self.forward.remove(0);
        }
        self.forward.push((from, to));
    }

    /// A scalar load at a fixed offset within a named global. Follow
    /// only direct members, never an address read through a pointer.
    fn global_member_load(&self, e: &Expr) -> Option<(u32, u8)> {
        let EK::Load(lv) = &e.kind else { return None };
        let p = self.prog();
        if !p.is_scalar(lv.ty) || p.is_volatile(lv.ty) || p.is_atomic(lv.ty) {
            return None;
        }
        let size @ (1 | 2 | 4 | 8) = p.size_of(lv.ty)? else {
            return None;
        };
        let EK::Member(base, start) = &lv.kind else { return None };
        let mut off = *start;
        let mut root = base.as_ref();
        while let EK::Member(inner, at) = &root.kind {
            off = off.checked_add(*at)?;
            root = inner;
        }
        let EK::Global(g) = root.kind else { return None };
        let addr = self.env.global_addr.get(g as usize).copied().flatten()?;
        if NO_BINARY_ADDRESS.contains(&addr)
            || self.env.split.contains_key(&g)
            || p.globals[g as usize].is_volatile
            || off.checked_add(size)? > p.size_of(root.ty)?
        {
            return None;
        }
        let field = addr.checked_add(off)?;
        field.checked_add(size)?;
        Some((field, size as u8))
    }

    /// The pieces of world memory this path stored to or loaded since the last call that
    /// may have changed all of it, before a call of `memcpy`, `memmove`, `memset` or
    /// `strncpy` into memory of the world (see `pending_world`), or of a string copy,
    /// concatenation or formatting call into it (see `pending_string`), with their values
    /// now: (address, size, value, stored as a floating-point type).  After the call, each
    /// byte of them holds that value unless it is in the range the call writes in (see
    /// `outside_value`).
    ///
    /// Sound because these functions write exactly the bytes [dst, dst + n) (C11 7.24.2.1,
    /// 7.24.2.2, 7.24.6.1, 7.24.2.4), or only bytes of the range `string_into_world` gives,
    /// and call no function of the program (they are set for the library's functions of a
    /// hosted program only): every other byte of memory holds after the call what it held
    /// before it.  Which pieces are kept takes nothing away either: a piece loaded and not
    /// stored to holds memory as it was before the call, whose value the source reads now
    /// as the binary does its own.  The test of overlap is exact for every value
    /// of `dst` and `n` (none is assumed): a byte that may be in the range for some of
    /// them reads, for those, memory after the call, an unknown both sides share, as every
    /// byte did before this rule.  The binary keeps its own contents of the same pieces
    /// under the same test (`verify`), which is as true of its call as of the source's.
    /// Keep at most `MAX_OUTSIDE` pieces, preferring actual stores and loads over fields
    /// the compiler might preload. Skip pointers that may point into an exposed local:
    /// `escapes` handles the local's bytes.
    fn world_outside(&self, ctx: &mut Ctx) -> Vec<(T, u8, T, bool)> {
        let mut pieces: Vec<(T, u8, bool)> = Vec::new();
        for w in self.mem.world.iter().rev() {
            if pieces.len() >= MAX_OUTSIDE {
                break;
            }
            if w.havoc.is_some()
                || w.guard.is_some()
                || ctx.region(w.addr).is_some()
                || pieces.iter().any(|p| p.0 == w.addr && p.1 == w.size)
                || self.mem.exposed.iter().any(|e| ctx.may_point_into(w.addr, e))
            {
                continue;
            }
            pieces.push((w.addr, w.size, w.float));
        }
        // Then what it loaded since that call (see `loaded`), under the same conditions.
        let epoch = self.mem.epoch;
        for &(e, a, size) in self.loaded.iter().rev() {
            if pieces.len() >= MAX_OUTSIDE {
                break;
            }
            if e != epoch
                || ctx.region(a).is_some()
                || pieces.iter().any(|p| p.0 == a && p.1 == size)
                || self.mem.exposed.iter().any(|x| ctx.may_point_into(a, x))
            {
                continue;
            }
            pieces.push((a, size, false));
        }
        // A compiler may hoist a field load across the copy even if
        // this path first names the field after the call (#294). Keep
        // those bytes under the same overlap test, after actual accesses.
        if self.pending_world.is_some() && !self.rust_body() && pieces.len() < MAX_OUTSIDE {
            let p = self.prog();
            let mut roots = self
                .frames
                .iter()
                .rev()
                .flat_map(|f| p.funcs[f.func as usize].body.iter().flat_map(Body::exprs));
            let mut todo = Vec::new();
            while let Some(e) = todo.pop().or_else(|| roots.next()) {
                if let Some((at, size)) = self.global_member_load(e) {
                    let a = ctx.tm.konst(32, u64::from(at));
                    if !pieces.iter().any(|p| p.0 == a && p.1 == size)
                        && !self.mem.exposed.iter().any(|x| ctx.may_point_into(a, x))
                    {
                        pieces.push((a, size, false));
                        if pieces.len() == MAX_OUTSIDE {
                            break;
                        }
                    }
                } else {
                    todo.extend(e.children());
                }
            }
        }
        pieces.reverse();
        pieces
            .into_iter()
            .map(|(a, size, float)| {
                let before = self.peek_raw(ctx, a, size);
                (a, size, ctx.indet_read(before), float)
            })
            .collect()
    }

    /// Values of the statics a call leaves unchanged, in pieces of at most four bytes.
    fn keep_statics(&mut self, ctx: &mut Ctx, statics: Vec<(u32, u32)>) -> Vec<(T, u8, T)> {
        let mut out = Vec::new();
        for (addr, size) in statics {
            let mut off = 0;
            while off < size {
                let k: u8 = if size - off >= 4 && (addr + off) % 4 == 0 { 4 } else { 1 };
                let a = ctx.tm.konst(32, (addr + off) as u64);
                let v = self.read(ctx, a, k);
                out.push((a, k, v));
                off += k as u32;
            }
        }
        out
    }

    /// The range [dst, dst + n) that `memcpy`, `memmove` or `memset` writes in memory of the
    /// world: the conditions for defined behaviour it brings, and the statics the functions
    /// being run name that it misses: (address, size).
    ///
    /// These functions write exactly the bytes [dst, dst + n) (C11 7.24.2.1, 7.24.2.2,
    /// 7.24.6.1), which must lie inside the object `dst` points into (C11 7.24.1p1), and
    /// call no function of the program.  A `static` whose address the program never takes
    /// (`CEnv::sealed`, no local pointer holding it either) is not an object any pointer
    /// points into: the range misses it (GCC's points-to analysis relies on it and keeps
    /// such a static in a register across the call).  Nor does the range wrap around the
    /// end of the address space: no object does (see `no_wrap`).
    fn sealed_apart(&mut self, ctx: &mut Ctx, dst: T, n: T) -> Vec<(u32, u32)> {
        let top = ctx.tm.konst(32, 0xffff_ffff);
        let room = ctx.tm.sub(top, dst);
        let fits = ctx.tm.ule(n, room);
        if ctx.tm.as_const(fits).is_none() && !ctx.ub.contains(&fits) {
            ctx.ub.push(fits);
        }
        if ctx.region(dst).is_some() {
            return Vec::new();
        }
        let zero = ctx.tm.konst(32, 0);
        let empty = ctx.tm.eq(n, zero);
        let out = self.sealed_statics(false);
        for &(addr, size) in &out {
            let base = ctx.tm.konst(32, addr as u64);
            let d1 = ctx.tm.sub(dst, base);
            let s1 = ctx.tm.konst(32, size as u64);
            let in1 = ctx.tm.ult(d1, s1);
            let d2 = ctx.tm.sub(base, dst);
            let in2 = ctx.tm.ult(d2, n);
            let any = ctx.tm.or(in1, in2);
            let apart = ctx.tm.not(any);
            let ok = ctx.tm.or(empty, apart);
            if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                ctx.ub.push(ok);
            }
        }
        out
    }

    /// Small nonvolatile statics named by the current functions whose
    /// addresses escape neither through the program nor a local pointer.
    fn sealed_statics(&self, placed_only: bool) -> Vec<(u32, u32)> {
        let p = self.prog();
        let named = self.named_globals();
        let mut out = Vec::new();
        for g in named {
            let Some(&(addr, size)) = self.env.sealed.get(&g) else {
                continue;
            };
            let gl = &p.globals[g as usize];
            // (A static some local pointer holds is reachable through it.)
            if gl.is_volatile
                || p.is_volatile(gl.ty)
                || size > 256
                || out.len() >= 32
                || (placed_only && (NO_BINARY_ADDRESS.contains(&addr) || self.env.split.contains_key(&g)))
                || self.env.holders.values().any(|gs| gs.contains(&g))
            {
                continue;
            }
            out.push((addr, size));
        }
        out
    }

    /// Is a call of `name` with arguments `vals` one of the C library's string copies,
    /// concatenations or formatting calls (`strcpy`, `strcat`, `strncat`, `sprintf`,
    /// `snprintf`) whose destination is in a local, of a hosted program?  `Some(true)` for a
    /// formatting call, whose result then names `PRINTF_INTO_LOCAL`.
    ///
    /// Such a call writes in the object its destination points into, from the destination
    /// on, and nowhere else, so world memory is as it was after it, and the other locals it
    /// can reach (it only reads them) keep every byte; the destination's bytes from `dst` on
    /// are unknown after it (see `copy_range` with no length).  Sound by C11: `strcpy` copies
    /// the string "into the array pointed to by s1" (7.24.2.3p2), `strcat` and `strncat`
    /// append it "to the end of the string pointed to by s1", overwriting its terminator
    /// (7.24.3.1p2, 7.24.3.2p2: at or after `s1`), `sprintf` and `snprintf` write their output
    /// "into an array (specified by argument s)" (7.21.6.6p2, 7.21.6.5p2); a write past the
    /// end of that array has undefined behaviour (7.24.1p1, and 7.1.4p1 for an argument that
    /// does not point to an array large enough), so on a path the source defines every byte
    /// written lies in [dst, end of the object).  Copying between objects that overlap is
    /// undefined too (7.24.2.3p2, 7.24.3.1p2, 7.24.3.2p2, 7.21.6.6p2, 7.21.6.5p2), but that
    /// takes nothing away: the call writes only its destination either way.  A function the
    /// program defines under one of these names is not the library's (the caller checks that
    /// the call is not to code of the program).
    ///
    /// For `sprintf` and `snprintf` only with a string literal for a format whose conversions
    /// write nothing but the output (`printf_writes_output_only`: no `%n`, which stores
    /// through its argument, C11 7.21.6.1p8); and C leaves a library function free to set
    /// `errno` (7.5p3), which a C library's `snprintf` does on failure (POSIX: `EOVERFLOW`):
    /// that it does not, for these formats, is the assumption the result names.  The string
    /// functions have no failure and their compilers take them to write only their
    /// destination (GCC keeps a global it loaded before `strncat` into a local: KeepKey's
    /// `dsConfirm`), as `memcpy`'s.
    fn string_into_local(&self, ctx: &mut Ctx, f: &crate::c::ast::Func, vals: &[(T, bool)]) -> Option<bool> {
        let fmt = match (&*f.name, vals.len()) {
            ("strcpy" | "strcat", 2) | ("strncat", 3) => None,
            ("sprintf", 2..) => Some(1),
            ("snprintf", 3..) => Some(2),
            _ => return None,
        };
        let fixed = fmt.map_or(vals.len(), |i| i + 1);
        if !vals[..fixed].iter().all(|v| ctx.tm.width(v.0) == 32) {
            return None;
        }
        ctx.region(vals[0].0)?;
        if let Some(i) = fmt {
            let s = self.literal(ctx, vals[i].0)?;
            if !printf_writes_output_only(s) {
                return None;
            }
        }
        self.library_call(ctx, f).then_some(fmt.is_some())
    }

    /// Is a call of `name` with arguments `args` (evaluated to `vals`) one of the C library's
    /// string copies, concatenations or formatting calls (`strcpy`, `strcat`, `strncat`,
    /// `sprintf`, `snprintf`, as in `string_into_local`) whose destination is in memory of
    /// the world, of a hosted program, where the range it writes in is known?  The range
    /// (start, length), and whether it is a formatting call, whose result then names
    /// `PRINTF_INTO_LOCAL`.  The call keeps what the path stored or loaded outside the range
    /// (see `world_outside`); every other byte of world memory is unknown after it, as after
    /// any call.
    ///
    /// `snprintf(s, n, ...)` writes at most `n` bytes from `s`: "output characters beyond the
    /// n-1st are discarded rather than being written to the array, and a null character is
    /// written at the end", nothing if `n` is zero (C11 7.21.6.5p2): the range is [s, s + n),
    /// whatever `s` points into.
    ///
    /// The others write from their destination on inside the array it points into (see
    /// `string_into_local`: a write past its end is undefined), with no bound of their own:
    /// the range is from the destination to the end of that object, where the object is
    /// known from how the destination is formed (`dest_global`): from the address of a
    /// global of known size by members, subscripts, steps of pointer arithmetic and
    /// conversions between pointer types only, each of which stays within the object, or
    /// one past its end (C11 6.5.6p8, 6.5.2.1p2, 6.5.2.3p3, 6.3.2.3p7).  That the destination
    /// lies there, `0 <= dst - base <= size`, is assumed as a condition for defined behaviour.
    /// A destination formed otherwise (a pointer loaded from memory, an integer converted to
    /// a pointer) is a call that may change any memory, as before.
    ///
    /// For the formatting calls only with a string literal for a format that writes nothing
    /// but the output (`printf_writes_output_only`), and with the assumption that they do
    /// not set `errno` either, as into a local.
    fn string_into_world(
        &mut self,
        ctx: &mut Ctx,
        f: &crate::c::ast::Func,
        args: &[Expr],
        vals: &[(T, bool)],
    ) -> Option<((T, T), bool)> {
        let name = &*f.name;
        let fmt = match (name, vals.len()) {
            ("strcpy" | "strcat", 2) | ("strncat", 3) => None,
            ("sprintf", 2..) => Some(1),
            ("snprintf", 3..) => Some(2),
            _ => return None,
        };
        let fixed = fmt.map_or(vals.len(), |i| i + 1);
        if !vals[..fixed].iter().all(|v| ctx.tm.width(v.0) == 32) || args.is_empty() || !self.library_call(ctx, f) {
            return None;
        }
        let dst = vals[0].0;
        if ctx.region(dst).is_some() || ctx.mentions_private(dst) {
            return None;
        }
        if let Some(i) = fmt {
            let s = self.literal(ctx, vals[i].0)?;
            if !printf_writes_output_only(s) {
                return None;
            }
        }
        if name == "snprintf" {
            return Some(((dst, vals[1].0), true));
        }
        let (base, size) = self.dest_global(&args[0])?;
        let base = ctx.tm.konst(32, base as u64);
        let off = ctx.tm.sub(dst, base);
        let size = ctx.tm.konst(32, size as u64);
        let inside = ctx.tm.ule(off, size);
        if ctx.tm.as_const(inside) == Some(0) {
            return None;
        }
        if ctx.tm.as_const(inside).is_none() && !ctx.ub.contains(&inside) {
            ctx.ub.push(inside);
        }
        let len = ctx.tm.sub(size, off);
        Some(((dst, len), fmt.is_some()))
    }

    /// The global whose address the pointer `e` is formed from by members, subscripts, steps
    /// of pointer arithmetic and conversions between pointer types only (see
    /// `string_into_world`): (its address, its size), where both are known constants and the
    /// global is not volatile.
    fn dest_global(&self, e: &Expr) -> Option<(u32, u32)> {
        let p = self.prog();
        let mut e = e;
        loop {
            e = match &e.kind {
                EK::Cast(x) if matches!(p.ty(x.ty), Type::Ptr(_)) => x,
                EK::PtrAdd(x, _, _) => x,
                EK::Addr(x) => {
                    let mut lv: &Expr = x;
                    loop {
                        lv = match &lv.kind {
                            EK::Member(x, _) => x,
                            EK::Deref(x) => break x,
                            EK::Global(g) => {
                                let gl = &p.globals[*g as usize];
                                if gl.is_volatile || p.is_volatile(gl.ty) {
                                    return None;
                                }
                                let addr = self.env.global_addr.get(*g as usize).copied().flatten()?;
                                let size = p.size_of(gl.ty).filter(|&s| s > 0)?;
                                return Some((addr, size));
                            }
                            _ => return None,
                        };
                    }
                }
                _ => return None,
            };
        }
    }

    /// The bytes a call of `memcpy`, `memmove`, `memset` or `strncpy` with destination `dst`
    /// and length `n` may write, when `dst` points into a local of known size: (the local's
    /// base, lo, hi), the call writing nothing outside bytes [lo, hi) of it nor in any other
    /// object.
    ///
    /// Sound because these functions write exactly the bytes [dst, dst + n) (C11 7.24.2.1,
    /// 7.24.2.2, 7.24.6.1, 7.24.2.4: "copies n characters ... into the object pointed to by
    /// s1", "if the array pointed to by s2 is a string that is shorter than n characters,
    /// null characters are appended ... until n characters in all have been written", "copies
    /// the value of c ... into each of the first n characters of the object pointed to by s"),
    /// and a call whose range does not lie inside the object `dst` points into has undefined
    /// behaviour (C11 7.24.1p1: "if an array is accessed beyond the end of an object, the
    /// behavior is undefined"; the object taken here is the whole local, the most lenient
    /// reading): `0 <= offset <= size && n <= size - offset` joins the conditions under which
    /// the program has defined behaviour on this path, so on every path the comparison covers,
    /// [dst, dst + n) is inside the local, does not wrap around, and misses the bytes below
    /// the least offset and from the greatest end the path condition allows.  Those bounds are
    /// facts proved on the path (`implied`), never guesses: a length the path does not bound
    /// below the size leaves `hi` at the end of the object, so the bytes after `dst` are then
    /// unknown after the call, as before.  (Only for an object whose size is a constant; the
    /// caller makes sure the function is the C library's and the program hosted.)
    ///
    /// With no length (`n` None): a call that writes only bytes at or after `dst` inside the
    /// object it points into (see `string_into_local`).  The bytes below `dst` keep their
    /// value, and every other object all of its bytes; those from `dst` to the end of the
    /// object are unknown after the call.  `dst` itself lies inside the object or just past
    /// it (`0 <= offset <= size`), as a pointer into it must (C11 6.5.6p8).
    fn copy_range(&mut self, ctx: &mut Ctx, dst: T, n: Option<T>) -> Option<(T, u32, u32)> {
        let (base, off) = ctx.private_split(dst)?;
        if ctx.tm.width(off) != 32 || n.is_some_and(|n| ctx.tm.width(n) != 32) {
            return None;
        }
        // (No length: the condition below is `0 <= offset <= size`, that of `n` 0, and the
        // range ends at the end of the object.)
        let to_end = n.is_none();
        let n = n.unwrap_or_else(|| ctx.tm.konst(32, 0));
        if let Some(&total) = self.dyn_objs.get(&base) {
            // Inside the object, as for any other (below).  Which of its own bytes it keeps is
            // not tracked (the caller makes the whole object unknown, as at any call that can
            // reach it), but every other object keeps all of its bytes, for the same reason as
            // below: on every path the comparison covers the range lies inside this object.
            // (`tests/corpus/dotted_join.c`: a length a callee stored in a local, then a
            // `memcpy` of that length into an `alloca` block; gcc keeps the length it loaded
            // before the call, which is right only if the call left the local alone.)  The
            // range [0, u32::MAX) stands for the whole object.
            let within = ctx.tm.ule(off, total);
            let room = ctx.tm.sub(total, off);
            let fits = ctx.tm.ule(n, room);
            let ok = ctx.tm.and(within, fits);
            if ctx.tm.as_const(ok) == Some(0) {
                return None;
            }
            if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                ctx.ub.push(ok);
            }
            return Some((base, 0, u32::MAX));
        }
        let size = self.objs.get(&base)?.0;
        let size_k = ctx.tm.konst(32, size as u64);
        // The call's range is inside the object: what the program's defined behaviour requires.
        let within = ctx.tm.ule(off, size_k);
        let room = ctx.tm.sub(size_k, off);
        let fits = ctx.tm.ule(n, room);
        let ok = ctx.tm.and(within, fits);
        if ctx.tm.as_const(ok) == Some(0) {
            return None;
        }
        if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
            ctx.ub.push(ok);
        }
        // The least offset the path allows: the greatest `lo` with `lo <= off` proved.
        let lo = match ctx.tm.as_const(off) {
            Some(o) => (o as u32).min(size),
            None => {
                let (mut a, mut b) = (0u32, size);
                while a < b {
                    let mid = a + (b - a).div_ceil(2);
                    let k = ctx.tm.konst(32, mid as u64);
                    let g = ctx.tm.ule(k, off);
                    if ctx.tm.as_const(g) != Some(0) && ctx.implied(g) {
                        a = mid;
                    } else {
                        b = mid - 1;
                    }
                }
                a
            }
        };
        if to_end {
            return Some((base, lo, size));
        }
        // The greatest end the path allows: the least `hi` with `off <= hi && n <= hi - off`
        // proved (true of `size` by the condition above).
        let end = |ctx: &mut Ctx, h: u32| {
            let k = ctx.tm.konst(32, h as u64);
            let a = ctx.tm.ule(off, k);
            let d = ctx.tm.sub(k, off);
            let b = ctx.tm.ule(n, d);
            ctx.tm.and(a, b)
        };
        if let (Some(o), Some(n)) = (ctx.tm.as_const(off), ctx.tm.as_const(n)) {
            return Some((base, lo, o.saturating_add(n).min(size as u64) as u32));
        }
        let (mut a, mut b) = (lo, size);
        while a < b {
            let mid = a + (b - a) / 2;
            let g = end(ctx, mid);
            if ctx.tm.as_const(g) != Some(0) && ctx.implied(g) {
                b = mid;
            } else {
                a = mid + 1;
            }
        }
        Some((base, lo, a))
    }

    /// Execute function `fid` with the given argument values.  Returns its value (None for void
    /// functions and for a missing `return` value).  `site` is the call, where the segment has
    /// cut points inside followed functions.
    /// Is `fid` defined in the translation unit that defined the function the source is in
    /// (the innermost activation)?
    /// Is a call of the program's function `fid`, compared as a call (`opaque`), one whose
    /// source computes a value from its arguments and the memory it reads and changes nothing
    /// (`results::writes_nothing`: no store but to its own locals, no volatile access, no
    /// call but of such functions), defined in the caller's translation unit and not one the
    /// linker may replace?  A second call of it with the same arguments over the same memory
    /// then returns what the first did, and the caller's compiler, which sees its body, may
    /// make one call (GCC calls `arg_looks_integer` twice where `mp_obj_str_format_helper`'s
    /// source calls it three times, the third through `arg_looks_numeric`).  As for the C
    /// library's pure functions (`PURE_LIBRARY`), the source's second call is read as the
    /// first's value on the same terms (`pure_again`).  Sound because the C semantics of
    /// such a body make its result a function of its arguments and of the memory it reads
    /// (nothing it does can change either; an indeterminate value it reads may be any value,
    /// the same one included); the binary's code of the callee stands for its source as for
    /// every call compared as a call, which the result rests on (`modulo`).  Not a function
    /// that does not return, or returns twice, nor the library's own.
    pub(crate) fn own_pure(&self, fid: u32, opaque: bool, library: bool, special: bool) -> bool {
        let f = &self.env.prog.funcs[fid as usize];
        opaque
            && !library
            && !special
            && f.body.is_some()
            && !self.env.replaceable.get(fid as usize).copied().unwrap_or(false)
            && self.same_unit(fid)
            && self.env.writes_no_memory(fid as usize)
    }

    /// The locals of the caller that a call of the program's function `fid` with the
    /// arguments `vals` may store in, where the call is compared as a call and stores
    /// nowhere else but in the callee's own objects; `None` where it may store anywhere the
    /// callee can reach.  (`plain`: compared as a call, as the function its source defines
    /// and not as the library's of its name, and not one that may return twice.)
    ///
    /// The callee's source stores only through some of its pointer parameters
    /// (`writes::written_params`): into the objects the arguments passed for those point
    /// into.  Each of them points into a local here (a value formed from the local's
    /// address, `Ctx::private_split`, which is where the source's own store through it
    /// would go: a store outside the local is undefined, C11 6.5.6p8, and the local is its
    /// own object, apart from memory of the world and from every other local, as for the
    /// stores this function makes itself).  So the call leaves world memory as it was,
    /// like the other locals it can reach, whatever it reads there; the locals it is
    /// given so are unknown after it, whole (`escapes`): which of their bytes it stores is
    /// not looked at.
    ///
    /// GCC keeps a value it loaded before such a call (its modref summaries: secp256k1's
    /// `secp256k1_eckey_pubkey_parse` reads `pub[0]` once around
    /// `secp256k1_fe_set_b32_limit(&x, pub + 1)`).  As for a callee that writes nothing
    /// (`own_pure`), what makes the fact true is the callee's source, whose code stands for
    /// it as for every call compared as a call (`modulo`): code that is its source stores
    /// where the source does, which is part of what the callee's own result says.  And as
    /// there, only for a callee defined in the caller's translation unit, which is where a
    /// compiler sees it, and not one the linker may replace.
    fn written_locals(
        &self,
        ctx: &mut Ctx,
        fid: u32,
        plain: bool,
        args: &[Expr],
        vals: &[(T, bool)],
    ) -> Option<Vec<T>> {
        let f = &self.env.prog.funcs[fid as usize];
        if !plain
            || f.body.is_none()
            || self.env.replaceable.get(fid as usize).copied().unwrap_or(false)
            || !self.same_unit(fid)
            // (One value for each argument, and an argument for each parameter: the
            // parameter a value is passed for is the one of its index.)
            || args.len() != vals.len()
            || vals.len() != f.nparams
        {
            return None;
        }
        let stored = self.env.written_params.get(fid as usize).copied().flatten()?;
        let mut locals = Vec::new();
        for (i, &(v, _)) in vals.iter().enumerate().take(32) {
            if stored >> i & 1 == 0 {
                continue;
            }
            if ctx.tm.width(v) != 32 {
                return None;
            }
            let (base, _) = ctx.private_split(v)?;
            if !self.objs.contains_key(&base) {
                return None;
            }
            if !locals.contains(&base) {
                locals.push(base);
            }
        }
        Some(locals)
    }

    fn same_unit(&self, fid: u32) -> bool {
        let p = self.env.prog;
        let Some(caller) = self.frames.last().map(|f| f.func) else {
            return false;
        };
        let unit = |f: u32| p.func_def_unit.get(f as usize).copied().flatten();
        unit(fid).is_some() && unit(fid) == unit(caller)
    }

    pub fn run_function(&mut self, ctx: &mut Ctx, fid: u32, args: &[T], site: Option<Site>) -> R<Option<T>> {
        let entered = (self.note_returns && !self.frames.is_empty())
            .then(|| (self.events.len(), self.mem.world.clone(), self.mem.epoch));
        self.enter(ctx, fid, Some(args), site, &[])?;
        let depth = self.frames.len();
        if entered.is_some() {
            self.inner_tails.truncate(depth - 1);
            self.inner_tails.resize(depth, None);
        }
        let body = self.prog().funcs[fid as usize].body.as_ref().expect("entered");
        let r = self.run_body(ctx, body, self.prog().funcs[fid as usize].ty.ret, 0, true, None);
        // The last call it made itself, where nothing observable was done after it returned
        // (its locals still live, as when `TailCall::after` was taken).
        let tail = (entered.is_some() && matches!(r, Ok(BodyEnd::Ret(_))))
            .then(|| {
                let now = self.observed();
                (self.inner_tails.get_mut(depth - 1))
                    .and_then(|t| t.take())
                    .filter(|t| !t.reach && t.after == Some(now))
            })
            .flatten();
        match self.leave(ctx, r)? {
            BodyEnd::Ret(v) => {
                if let Some((n, world, epoch)) = entered {
                    self.returns.push(Returned {
                        fid,
                        entered: n,
                        event: self.events.len(),
                        entry: (world, epoch),
                        writes: self.mem.world.clone(),
                        epoch: self.mem.epoch,
                        exposed: self.mem.exposed.clone(),
                        volatile: self.volatile.len(),
                        tail,
                    });
                }
                Ok(v)
            }
            BodyEnd::Cut(_) => {
                // Stopped at a cut point inside this function: unwound to the outermost one
                // with every activation left live (see `stopped_inside`).
                self.stopped_inside = true;
                Err(Stop::Truncated(AT_CUT.into()))
            }
            BodyEnd::Join => unreachable!("a segment from the entry of a callee ends at its return"),
        }
    }

    /// The index in `cut_chains` of the call stack of an activation made by the call `site`
    /// from the current one.
    fn chain_of(&self, site: Option<Site>) -> Option<usize> {
        if self.cut_chains.len() <= 1 {
            return if self.frames.is_empty() { Some(0) } else { None };
        }
        match (self.frames.last(), site) {
            (None, _) => Some(0),
            (Some(parent), Some(site)) => {
                let k = parent.chain?;
                let want = &self.cut_chains[k];
                self.cut_chains
                    .iter()
                    .position(|c| c.len() == want.len() + 1 && c[..want.len()] == want[..] && c[want.len()] == site)
            }
            _ => None,
        }
    }

    /// Run a function as one proof segment: from its entry (with `args`) or, for the outermost
    /// function, from point `start` (see `point`) with the memory already in `self.mem`, until it returns or
    /// reaches a cut block for the `cut_stop`-th time.  `assume` lists branch conditions known
    /// to hold at `start` (expression, truth value); they join the path condition.  A `start`
    /// inside a followed function (`block | chain << CHAIN_SHIFT`) starts with the activations
    /// of its call stack (see `resume_at`).
    pub fn run_segment(
        &mut self,
        ctx: &mut Ctx,
        fid: u32,
        args: Option<&[T]>,
        start: usize,
        assume: &[(usize, &Expr, bool)],
    ) -> R<BodyEnd> {
        let r = if cut_chain(start) != 0 && args.is_none() {
            self.resume_at(ctx, fid, start, Some(assume))
        } else {
            if assume.iter().any(|a| a.0 != 0) {
                return Err(Stop::Unsupported(
                    "loop proof: a condition on an activation that is not live".into(),
                ));
            }
            let assume: Vec<(&Expr, bool)> = assume.iter().map(|a| (a.1, a.2)).collect();
            self.enter(ctx, fid, args, None, &assume)?;
            let f = &self.prog().funcs[fid as usize];
            let body = f.body.as_ref().expect("entered");
            let (start, op) = point_parts(start);
            self.start_op = if args.is_none() { op } else { 0 };
            let r = self.run_body(ctx, body, f.ty.ret, start, args.is_none(), None);
            self.leave(ctx, r)
        };
        self.segment_end(r)
    }

    /// A stop inside a call unwinds the evaluator, leaving all the
    /// activations live for the proof to examine or resume.
    fn segment_end(&self, r: R<BodyEnd>) -> R<BodyEnd> {
        match r {
            Err(Stop::Truncated(w)) if self.stopped_inside && w == AT_CUT => {
                let b = self.cut_snaps.last().expect("stopped at a cut point").block;
                Ok(BodyEnd::Cut(b))
            }
            r => r,
        }
    }

    /// Start inside a followed function: with an activation of the outermost function `fid`
    /// and one of each function its call stack `chain` goes through, at block `block` of the
    /// innermost, in the memory already in `self.mem`.  When an activation returns, its caller
    /// goes on with the operation of the call, which is made again with the call's value in
    /// place of the call: what the cut points allow there (`resumable`) is a call whose value
    /// is only converted, compared with a constant, passed to another call with constant
    /// arguments besides, or stored in a local variable, so that nothing of that operation
    /// but the call has been done before it, and doing the rest afterwards is what the source
    /// does.
    ///
    /// With `Some(assume)` this starts an induction step, rebuilding the
    /// activations. With `None` it continues a segment that has reached
    /// this cut, keeping every actual local and effect of the prefix.
    fn resume_at(
        &mut self,
        ctx: &mut Ctx,
        fid: u32,
        start: usize,
        assume: Option<&[(usize, &Expr, bool)]>,
    ) -> R<BodyEnd> {
        let p = self.prog();
        let k = cut_chain(start);
        let block = start & ((1 << CHAIN_SHIFT) - 1);
        let Some(chain) = self.cut_chains.get(k).cloned() else {
            return Err(Stop::Unsupported(
                "loop proof: unknown call stack of a cut point".into(),
            ));
        };
        let mut fids = vec![fid];
        let mut calls: Vec<&'a Expr> = Vec::new();
        for site in &chain {
            let caller = *fids.last().unwrap();
            let Some((call, callee)) = resumable(p, caller, site) else {
                return Err(Stop::Unsupported(
                    "loop proof: a call on the way to a cut point cannot be resumed".into(),
                ));
            };
            let callee = (self.env.alias_of.get(callee as usize).copied().flatten()).unwrap_or(callee);
            calls.push(call);
            fids.push(callee);
        }
        if let Some(assume) = assume {
            if assume.iter().any(|a| a.0 > chain.len()) {
                return Err(Stop::Unsupported(
                    "loop proof: a condition on an activation that is not live".into(),
                ));
            }
            let at =
                |i: usize| -> Vec<(&Expr, bool)> { assume.iter().filter(|a| a.0 == i).map(|a| (a.1, a.2)).collect() };
            self.enter(ctx, fid, None, None, &at(0))?;
            for (i, site) in chain.iter().enumerate() {
                self.at.last_mut().expect("an activation").0 = site.block;
                self.at.last_mut().expect("an activation").1 = site.op;
                self.enter(ctx, fids[i + 1], None, Some(*site), &at(i + 1))?;
            }
        } else {
            // Resume only the exact stack for this cut. A return must
            // be substituted at the same operation in the same caller.
            if self.frames.len() != fids.len()
                || self.frames.last().and_then(|f| f.chain) != Some(k)
                || !self.frames.iter().map(|f| f.func).eq(fids.iter().copied())
                || chain
                    .iter()
                    .enumerate()
                    .any(|(i, site)| self.at[i] != (site.block, site.op))
                || !self.pre.is_empty()
            {
                return Err(Stop::Unsupported(
                    "loop proof: cannot resume this live call stack".into(),
                ));
            }
            self.stopped_inside = false;
        }
        let inner = &p.funcs[*fids.last().unwrap() as usize];
        let mut r = self.run_body(
            ctx,
            inner.body.as_ref().expect("entered"),
            inner.ty.ret,
            block,
            true,
            None,
        );
        for level in (0..chain.len()).rev() {
            let v = match self.leave(ctx, r)? {
                BodyEnd::Ret(v) => v,
                end => return Ok(end),
            };
            let (callee, caller) = (&p.funcs[fids[level + 1] as usize], &p.funcs[fids[level] as usize]);
            let call = calls[level];
            let v = match v {
                Some(v) => self.through_abi(ctx, v, callee.ty.ret, call.ty, callee, "result")?,
                None => ctx.tm.konst(32, 0),
            };
            self.pre.push((call as *const Expr, v));
            self.start_op = chain[level].op;
            self.resume_call = Some(call as *const Expr);
            r = self.run_body(
                ctx,
                caller.body.as_ref().expect("entered"),
                caller.ty.ret,
                chain[level].block,
                true,
                None,
            );
        }
        self.leave(ctx, r)
    }

    /// Continue a segment that stopped at cut block `block` (see
    /// `run_segment`), until it returns or arrives at a cut block for
    /// the `cut_stop`-th time. Do not count the same arrival twice.
    pub fn resume(&mut self, ctx: &mut Ctx, block: usize) -> R<BodyEnd> {
        let Some(fid) = self.frames.first().map(|f| f.func) else {
            return Err(Stop::Unsupported("loop proof: no live frame to resume".into()));
        };
        let r = if cut_chain(block) != 0 {
            self.resume_at(ctx, fid, block, None)
        } else if self.frames.len() == 1 {
            let f = &self.prog().funcs[fid as usize];
            let body = f.body.as_ref().expect("a function with a body");
            let (block, op) = point_parts(block);
            self.start_op = op;
            let r = self.run_body(ctx, body, f.ty.ret, block, true, None);
            self.leave(ctx, r)
        } else {
            return Err(Stop::Unsupported("loop proof: cut outside the live function".into()));
        };
        self.segment_end(r)
    }

    /// Evaluate `e` among the locals of the `depth`-th live activation (0: the outermost).
    /// For the conditions of loop proofs, which read local variables and nothing else.
    pub fn eval_in(&mut self, ctx: &mut Ctx, depth: usize, e: &Expr) -> R<T> {
        if depth + 1 >= self.frames.len() {
            return self.eval(ctx, e);
        }
        let inner = self.frames.split_off(depth + 1);
        let r = self.eval(ctx, e);
        self.frames.extend(inner);
        r
    }

    /// Is the call whose value the operation a resumed activation starts with takes (see
    /// `resume_at`), not taken yet, inside `e`?
    fn resumed_operand(&self, e: &Expr) -> bool {
        fn contains(e: &Expr, call: *const Expr) -> bool {
            std::ptr::eq(e, call) || subexprs(e).into_iter().any(|x| contains(x, call))
        }
        match self.resume_call {
            Some(call) if self.pre.iter().any(|x| std::ptr::eq(x.0, call)) => contains(e, call),
            _ => false,
        }
    }

    /// After the operation a resumed activation starts with: it must have taken the call's
    /// value (an operation that did not would leave the value to a later evaluation).
    fn resumed(&mut self) -> R<()> {
        if let Some(call) = self.resume_call.take()
            && self.pre.iter().any(|x| std::ptr::eq(x.0, call))
        {
            return Err(Stop::Unsupported(
                "loop proof: a call on the way to a cut point was not resumed".into(),
            ));
        }
        Ok(())
    }

    /// Begin an activation of `fid`: its locals, its arguments (`None` at a cut point, where
    /// `self.mem` already holds them), the conditions `assume` known to hold.
    fn enter(
        &mut self,
        ctx: &mut Ctx,
        fid: u32,
        args: Option<&[T]>,
        site: Option<Site>,
        assume: &[(&Expr, bool)],
    ) -> R<()> {
        let p = self.prog();
        let f = &p.funcs[fid as usize];
        let Some(_) = &f.body else {
            return Err(Stop::Unsupported(format!("function {} has no body", f.name)));
        };
        if let Some(why) = &f.unsupported {
            return Err(Stop::Unsupported(if self.frames.is_empty() {
                why.clone()
            } else {
                format!("calls {}: {why}", f.name)
            }));
        }
        if self.frames.len() >= ctx.limits.max_call_depth {
            return Err(Stop::Truncated("call depth limit".into()));
        }
        self.untyped_ran |= p.func_untyped(fid);
        self.guessed_ran |= (p.func_def_unit.get(fid as usize).copied().flatten())
            .or_else(|| p.func_unit.get(fid as usize).copied())
            .is_some_and(|u| p.unit_aliasing_guessed.get(u as usize).copied().unwrap_or(false));
        if let Some(a) = p.rust.get(&fid) {
            ctx.rust_seen = true;
            if !p.rust_layouts.is_empty() {
                for ty in f.locals.iter().map(|v| v.ty).chain([f.ty.ret]) {
                    let ty = p.pointee(ty).unwrap_or(ty);
                    if p.rust_layouts.contains_key(&ty) {
                        ctx.rust_layouts.insert(ty);
                    }
                }
            }
            ctx.rust.unchecked |= a.unchecked;
            ctx.rust.native_abi |= a.native_abi;
            ctx.rust.track_caller |= a.track_caller;
            ctx.rust.slice_abi |= a.slice_abi;
            ctx.rust.slice_return_abi |= a.slice_return_abi;
            ctx.rust.slice_variant_abi |= a.slice_variant_abi;
            ctx.rust.thin_variant_abi |= a.thin_variant_abi;
            ctx.rust.array_abi |= a.array_abi;
            ctx.rust.native_array_abi |= a.native_array_abi;
            ctx.rust.native_record_abi |= a.native_record_abi;
            ctx.rust.native_enum_abi |= a.native_enum_abi;
            ctx.rust.native_tagged_abi |= a.native_tagged_abi;
            ctx.rust.c_enum_abi |= a.c_enum_abi;
            ctx.rust.enum_values |= a.enum_values;
            ctx.rust.char_values |= a.char_values;
            ctx.rust.core_paths |= a.core_paths;
            ctx.rust.standard_alloc |= a.standard_alloc;
            ctx.rust.elided_allocation |= a.elided_allocation;
            ctx.rust.pin_drop |= a.pin_drop;
            ctx.rust.pin_poll |= a.pin_poll;
            ctx.rust.nonzero_values |= a.nonzero_values;
            ctx.rust.nonzero_option |= a.nonzero_option;
            if a.return_variant.is_some() {
                ctx.rust.pair_abi |= f.ty.params.iter().any(|&t| crate::rust::tagged::pair(p, t));
                ctx.rust.poll_abi |= f.ty.params.iter().any(|t| p.rust_polls.contains_key(t));
            } else {
                ctx.rust.pair_abi |= a.pair_abi;
                ctx.rust.poll_abi |= a.poll_abi;
            }
            ctx.rust.unit_tag_abi |= a.unit_tag_abi;
            ctx.rust.bool_niche_abi |= a.bool_niche_abi;
            ctx.rust.integer_pair_abi |= a.integer_pair_abi;
            ctx.rust.float_pair_abi |= a.float_pair_abi;
            ctx.rust.bool_pair_abi |= a.bool_pair_abi;
            ctx.rust.transparent_abi |= a.transparent_abi;
            ctx.rust.object_abi |= a.object_abi;
            ctx.rust.atomic_access |= a.atomic_access;
            ctx.rust.wide_abi |= a.wide_abi;
            ctx.rust.int128_abi |= a.int128_abi;
            ctx.rust.float_abi |= a.float_abi;
            ctx.rust.narrow_abi |= a.narrow_abi;
            ctx.rust.boolean_enum_abi |= a.boolean_enum_abi;
        }
        self.activations += 1;
        // An activation whose call stack is that of a cut point (or leads to one) names its
        // locals after that call stack, so that every arrival at the cut point, whatever path
        // led there, sees the same objects, and the step can start from them.  Two
        // activations alive at the same time have different call stacks, so these objects are
        // as distinct as the others; only activations that have ended may have had the same
        // names, and what the source does with an object whose lifetime has ended (or with
        // the value of a pointer to it) is undefined (C11 6.2.4p2).
        let chain = self.chain_of(site);
        let act = match chain {
            Some(k) if k > 0 => format!("c{k}"),
            _ => self.activations.to_string(),
        };
        let mut locals = Vec::with_capacity(f.locals.len());
        for (i, l) in f.locals.iter().enumerate() {
            let name = format!("&{}.{}#{i}@{act}", f.name, l.name);
            let base = ctx.private_base(&name);
            if let Some(size) = p.size_of(l.ty) {
                self.local_shapes
                    .insert(base, (size, p.align_of(l.ty).clamp(1, 8), name.clone()));
            }
            // A variable is aligned as its type requires (C11 6.2.8); where the binary keeps
            // it is checked against that when the two are identified.
            // (Said for the objects whose address is what the code works with; a fact per
            // scalar would be carried by every question the prover is asked.)
            let align = p.align_of(l.ty).clamp(1, 8);
            if align > 1 && align.is_power_of_two() && matches!(p.ty(l.ty), Type::Array(..) | Type::Record(_)) {
                let bits = align.trailing_zeros() as u8;
                let low = ctx.tm.extract(base, 0, bits);
                let zero = ctx.tm.konst(bits, 0);
                let ok = ctx.tm.eq(low, zero);
                ctx.assume(ok)?;
            }
            self.objs.insert(base, (p.size_of(l.ty).unwrap_or(0), name));
            self.obj_types.insert(base, l.ty);
            self.obj_aligns.insert(base, p.align_of(l.ty).clamp(1, 8));
            locals.push(base);
        }
        for (i, &v) in args.unwrap_or(&[]).iter().enumerate().take(f.nparams) {
            let ty = f.locals[i].ty;
            if let Type::Record(_) = p.ty(ty) {
                // Passed by value: `v` is the address of the caller's object.
                self.copy(ctx, locals[i], v, p.size_of(ty).unwrap_or(0));
                // Only restrict external Rust inputs. Slice construction and
                // subslicing inside the source retain their own obligations.
                if self.frames.is_empty() && p.rust.get(&fid).is_some_and(|a| a.slice_abi) {
                    let variant = crate::rust::tagged::slice_variant(p, ty);
                    if let Some(stride) = crate::rust::slice_stride(p, variant.map_or(ty, |(view, _)| view)) {
                        self.assume_slice_input(ctx, locals[i], stride, variant.is_some())?;
                    }
                }
                continue;
            }
            if !p.is_scalar(ty) {
                return Err(Stop::Unsupported(format!(
                    "parameter {} of {} is not an integer or pointer",
                    i + 1,
                    f.name
                )));
            }
            let v = ctx.tm.resize(v, p.bits(ty), p.is_signed(ty));
            if matches!(p.ty(ty), Type::Ptr(_)) && self.library_arguments(ctx, fid) {
                let nonnull = ctx.tm.nonzero(v);
                ctx.assume(nonnull)?;
            }
            if self.env.trial_allocations && self.frames.is_empty() && matches!(p.ty(ty), Type::Ptr(_)) {
                self.pointer_inputs.push(v);
            }
            let thin_return = crate::rust::tagged::thin_variant(p, f.ty.ret).is_some();
            if self.frames.is_empty()
                && p.rust.contains_key(&fid)
                && let Some(size) = if thin_return {
                    crate::rust::borrow_size(p, ty)
                } else {
                    crate::rust::fixed_borrow_size(p, ty)
                }
            {
                // An incoming array reference spans one allocation. A
                // copy can compare its one-past pointer to the start even
                // if no reference is returned. Raw pointers are unrestricted.
                let nonnull = ctx.tm.nonzero(v);
                ctx.assume(nonnull)?;
                let end = ctx.tm.add_const(v, size.into());
                let nowrap = ctx.tm.ule(v, end);
                ctx.assume(nowrap)?;
                ctx.rust.fixed_borrow_extent |= !thin_return;
            }
            ctx.mem_write(&mut self.mem, locals[i], p.size_of(ty).unwrap_or(4) as u8, v);
        }
        if self.frames.is_empty()
            && args.is_some()
            && let Some(borrows) = p.rust_input_borrows.get(&fid)
        {
            self.assume_input_borrows(ctx, &locals, &f.ty.params, borrows)?;
        }
        let mut va = None;
        if f.variadic_def && args.is_none() {
            return Err(Stop::Unsupported(
                "loop proof: the function takes variable arguments".into(),
            ));
        }
        if let (true, Some(args)) = (f.variadic_def, args) {
            // Variable arguments follow the named ones in the AAPCS argument sequence: the
            // rest of r0-r3, then the stack.  The source sees them as one array of words
            // (what the binary builds by pushing the remaining registers below the stack
            // arguments).  `start` is the position of its first word in that sequence.
            let shapes: Vec<(u32, bool)> = f.locals[..f.nparams]
                .iter()
                .map(|l| (p.size_of(l.ty).unwrap_or(4), p.natural_align_of(l.ty) == 8))
                .collect();
            let first = p.base_result_buffer(f.ty.ret).is_some() as u8;
            let start = va_start_word(&shapes, first);
            // Padding words (before an 8-byte aligned argument) and the bytes after a
            // structure that does not fill its last word hold whatever the caller left there:
            // they are not written, so nothing is claimed about them.
            let mut words: Vec<Option<T>> = Vec::new();
            for &v in args.iter().skip(f.nparams) {
                let w = ctx.tm.width(v);
                if self.frames.is_empty() || w == 32 {
                    words.push(Some(ctx.tm.resize(v, 32, false)));
                } else if w < 32 {
                    // The last piece of a structure argument.
                    words.push(Some(v));
                } else {
                    if !(start as usize + words.len()).is_multiple_of(2) {
                        words.push(None);
                    }
                    words.push(Some(ctx.tm.extract(v, 0, 32)));
                    words.push(Some(ctx.tm.extract(v, 32, 32)));
                }
            }
            let name = format!("&{}.<va>@{act}", f.name);
            let base = ctx.private_base(&name);
            self.objs.insert(base, (4 * words.len() as u32, name));
            for (i, w) in words.iter().enumerate() {
                if let Some(w) = *w {
                    let a = ctx.tm.add_const(base, 4 * i as u64);
                    let n = ctx.tm.width(w) / 8;
                    ctx.mem_write(&mut self.mem, a, n, w);
                }
            }
            self.va_areas.insert(base, (start, words.len() as u32));
            va = Some(base);
        }
        // A segment that starts inside a loop starts from pointers of unknown derivation, which
        // cannot be told from those based on a `restrict` parameter: only a segment from the
        // entry relies on `restrict`.
        let live_restricts = self.restricts.len();
        for (i, &v) in args.unwrap_or(&[]).iter().enumerate().take(f.nparams) {
            // Only a pointer whose value is an input symbol can be recognised in addresses derived from it.
            if p.restrict_params.contains(&(fid, i as u32)) && matches!(ctx.tm.node(v), crate::term::Node::Sym(..)) {
                self.restricts.push((v, self.access_seq + 1));
            }
        }
        // The fills GCC makes of the function's locals under `-ftrivial-auto-var-init=` and
        // the source does not (`Func::auto_filled`): a binary call of `memset` of one's size,
        // where the source's next event is itself a `memset` (of a variable-length array,
        // #91), may be one of them (`verify::run_seg`).  As with `ZERO_INIT`, which call it is
        // taken for decides only which comparison is made: the routine's effect is applied
        // to the binary either way (a fill of the local, whose value in the source is
        // indeterminate, so that any bytes are among its values; or of anything else, whose
        // contents are compared where they are observed), and a binary call taken for a
        // fill leaves the source's event to be matched by another call, or the function
        // found different.
        for &v in &f.auto_filled {
            let size = p.size_of(f.locals[v as usize].ty).unwrap_or(0);
            if size > 0 {
                self.inline_mem.push((self.events.len(), AUTO_FILL, size as u64));
            }
        }
        // (What is known of a static this function names may rest on whether the program is
        // hosted, where nothing says: see `CEnv::hosted_funcs`.)
        ctx.hosted_guessed |= self.env.hosted_funcs.get(fid as usize).copied().unwrap_or(false);
        // (What the source means here may rest on which compiler built its unit.)
        if ctx.compiler_assumed.is_none() {
            let unit = (p.func_def_unit.get(fid as usize).copied().flatten())
                .or_else(|| p.func_unit.get(fid as usize).copied());
            ctx.compiler_assumed = unit.and_then(|u| p.assumed_compiler(u as usize));
        }
        let borrowed_bytes = p
            .rust_input_borrows
            .get(&fid)
            .filter(|borrows| {
                borrows.iter().any(|&(i, mutable)| {
                    mutable && f.ty.params.get(i).is_some_and(|&t| crate::rust::deque_borrow(p, t))
                })
            })
            .into_iter()
            .flatten()
            .filter_map(|&(i, mutable)| {
                if mutable {
                    return None;
                }
                let address = *args?.get(i)?;
                let ty = *f.ty.params.get(i)?;
                if crate::rust::byte_slice(p, ty) {
                    let ptr = self.read(ctx, locals[i], 4);
                    let at = ctx.tm.add_const(locals[i], 4);
                    let len = self.read(ctx, at, 4);
                    Some(BorrowedBytes::Slice(ptr, len))
                } else {
                    let n = crate::rust::byte_array_borrow(p, ty)?;
                    Some(BorrowedBytes::Array(address, n))
                }
            })
            .collect();
        self.frames.push(Frame {
            func: fid,
            borrowed_bytes,
            locals,
            va,
            allocas: Vec::new(),
            vlas: Vec::new(),
            chain,
            restricts: live_restricts,
        });
        self.at.push((0, 0));
        if self.frames.len() == 1 && args.is_none() {
            // A step from a cut point at which objects of dynamic size are live: they exist
            // from the start (the relation of the cut point says where and how large).
            for d in std::mem::take(&mut self.start_dyns) {
                self.objs.insert(d.base, (0, d.name.clone()));
                self.dyn_objs.insert(d.base, d.size);
                self.obj_aligns.insert(d.base, d.align);
                self.dyn_count += 1;
                let frame = self.frames.last_mut().expect("an activation");
                frame.allocas.push(d.base);
                if let Some(decl) = d.vla {
                    frame.vlas.push((decl, d.base));
                }
            }
        }
        let seq = self.access_seq;
        for &(e, want) in assume {
            let v = self.eval(ctx, e)?;
            let nz = ctx.tm.nonzero(v);
            let c = if want { nz } else { ctx.tm.not(nz) };
            if ctx.tm.is_false(c) {
                return Err(Stop::Undefined);
            }
            if !ctx.tm.is_true(c) && !ctx.pc.contains(&c) {
                ctx.pc.push(c);
            }
        }
        // Induction assumptions are not executed lvalue accesses.
        if self.access_seq != seq {
            self.accesses.retain(|a| a.seq <= seq);
        }
        Ok(())
    }

    /// End the activation `enter` began, unless it stopped at a cut point.
    fn leave(&mut self, ctx: &mut Ctx, r: R<BodyEnd>) -> R<BodyEnd> {
        let _ = ctx;
        if let Ok(BodyEnd::Cut(_)) = r {
            // Stopped at a cut point: the frame stays live for the state to be examined.
            return r;
        }
        if self.stopped_inside {
            // (unwinding from a cut point inside a function called from here)
            return r;
        }
        let fid = self.frames.last().expect("an activation").func;
        let f = &self.prog().funcs[fid as usize];
        if f.naked && r.is_ok() {
            // A naked function has no return sequence: what happens past its end is not
            // defined.  Everything it did before is, and is compared.
            self.fell_off = true;
            return Err(Stop::Halt);
        }
        if self.frames.len() == 1 && matches!(r, Ok(BodyEnd::Ret(_))) {
            self.end_observed = Some(self.observed());
        }
        let live_restricts = self.frames.last().expect("an activation").restricts;
        let va = self.frames.last().expect("an activation").va;
        self.restricts.truncate(live_restricts);
        if let Some(base) = va {
            self.mem.private.remove(&base);
            self.objs.remove(&base);
            self.va_areas.remove(&base);
            self.escaped.retain(|&e| e != base);
            self.mem.exposed.retain(|e| e.base != base);
        }
        let depth = self.frames.len();
        while let Some(&(ev, _)) = self.rt_open.last().filter(|o| o.1 >= depth) {
            self.rt_open.pop();
            self.rt_ended.push((ev, self.events.len()));
        }
        let frame = self.frames.pop().unwrap();
        self.at.pop();
        // Locals die with the activation.
        self.retire(&frame.locals);
        for l in frame.locals.into_iter().chain(frame.allocas) {
            self.ended_locals.remove(&l);
            self.dyn_objs.remove(&l);
            self.mem.private.remove(&l);
            self.objs.remove(&l);
            self.escaped.retain(|&e| e != l);
            self.mem.exposed.retain(|e| e.base != l);
        }
        let _ = frame.func;
        r
    }

    /// Local objects external code can reach: those handed over and those it may still point into.
    pub fn escaped_objects(&self) -> Vec<(T, Option<T>)> {
        let mut out: Vec<(T, Option<T>)> = self.mem.exposed.iter().map(|e| (e.base, e.dyn_size)).collect();
        for &b in &self.escaped {
            if !out.iter().any(|o| o.0 == b) {
                out.push((b, self.dyn_objs.get(&b).copied()));
            }
        }
        out
    }

    /// The objects of dynamic size live now, in the order they were created; None if one of
    /// them is not of the outermost activation.
    pub fn live_dyns(&self) -> Option<Vec<DynObj>> {
        let mut out = Vec::new();
        for (i, fr) in self.frames.iter().enumerate() {
            for &b in &fr.allocas {
                let Some(&size) = self.dyn_objs.get(&b) else { continue };
                if i > 0 {
                    return None;
                }
                let (_, name) = self.objs.get(&b)?.clone();
                out.push(DynObj {
                    base: b,
                    size,
                    align: self.obj_aligns.get(&b).copied().unwrap_or(8),
                    name,
                    vla: fr.vlas.iter().find(|v| v.1 == b).map(|v| v.0),
                });
            }
        }
        Some(out)
    }

    /// Start the outermost activation with these objects of dynamic size live (see `DynObj`).
    pub fn set_start_dyns(&mut self, dyns: Vec<DynObj>) {
        self.start_dyns = dyns;
    }

    /// Start with these local objects already handed over to external code.
    pub fn set_escaped(&mut self, bases: Vec<T>) {
        self.escaped = bases;
    }

    /// Size, alignment and name of a live local object.
    pub fn object(&self, base: T) -> Option<(u32, u32, String)> {
        let (size, name) = self.objs.get(&base)?.clone();
        Some((size, self.obj_aligns.get(&base).copied().unwrap_or(4), name))
    }

    /// Are there local objects whose address an external function has seen?
    pub fn has_escaped(&self) -> bool {
        !self.escaped.is_empty() || !self.mem.exposed.is_empty()
    }

    /// Execute both sides of the undetermined condition `cond` (`arm` runs one, from the
    /// current state) and continue with one state in which every value the sides left
    /// differently is a choice on `cond`.  None, with the state untouched, when the condition
    /// is settled, an arm does what cannot be merged (a call, a branch that needs a new path,
    /// an effect other than a few plain stores), or the prover cannot say that both sides
    /// are possible: the caller then branches as usual.
    ///
    /// What the source must not do inside an arm is assumed only where that arm is taken.
    /// An arm that is undefined outright leaves the other one, with the condition assumed.
    fn merge_arms(
        &mut self,
        ctx: &mut Ctx,
        cond: T,
        arm: &mut dyn FnMut(&mut Self, &mut Ctx, bool) -> R<ArmEnd>,
    ) -> R<Option<ArmEnd>> {
        if ctx.probe(cond) != Open::Both {
            return Ok(None);
        }
        self.merge_open_arms(ctx, cond, arm)
    }

    /// `merge_arms` where the path is known to allow both sides of `cond`.
    fn merge_open_arms(
        &mut self,
        ctx: &mut Ctx,
        cond: T,
        arm: &mut dyn FnMut(&mut Self, &mut Ctx, bool) -> R<ArmEnd>,
    ) -> R<Option<ArmEnd>> {
        // (An arm is run from inside the conditional it is an arm of, and the cases of a
        // `switch` are merged one inside the other: `merge_switch`.)
        crate::stack::check("following the source through conditionals that join again, one inside the other");
        ctx.check_deadline()?;
        let base = self.clone();
        let outer = ctx.guard();
        let mark = ctx.arm_begin(cond);
        let ra = arm(self, ctx, true);
        let ua = ctx.arm_end(&mark);
        let a = std::mem::replace(self, base.clone());
        let n = ctx.tm.not(cond);
        let mark_b = ctx.arm_begin(n);
        let rb = arm(self, ctx, false);
        let ub = ctx.arm_end(&mark_b);
        let ncov = base.cov.len();
        ctx.merge_note(|| {
            let show = |r: &R<ArmEnd>| match r {
                Ok(ArmEnd::Val(_)) => "value".to_string(),
                Ok(ArmEnd::Join) => "join".to_string(),
                Ok(ArmEnd::Ret(_)) => "return".to_string(),
                Err(e) => format!("{e:?}"),
            };
            format!("source arms: {} / {}", show(&ra), show(&rb))
        });
        // (An arm that made an event or a volatile access is not kept by itself: the
        // conditions it recorded after that point are recorded again at the end of `ub`
        // below, behind the position the event or access was given, which would take them
        // for conditions from before it (see `Ctx::ub_held`).  Arms that are merged make
        // neither, see `join`.)
        let quiet = |s: &Self| s.events.len() == base.events.len() && s.volatile.len() == base.volatile.len();
        let done = match (ra, rb) {
            (Err(Stop::Undefined), Ok(_)) | (Ok(_), Err(Stop::Undefined)) if !quiet(&a) || !quiet(self) => None,
            (Ok(x), Ok(y)) => match self.join(ctx, cond, &base, a, x, y) {
                Some((end, cov_a)) => {
                    let cov_b = self.cov.split_off(ncov);
                    for (g, cov) in [(cond, cov_a), (n, cov_b)] {
                        let guard = ctx.tm.and(outer, g);
                        ctx.arms.push(crate::sym::Arm {
                            guard,
                            cov,
                            insns: Vec::new(),
                            data: Vec::new(),
                            table_entry: false,
                        });
                    }
                    ctx.arm_commit(cond, ua);
                    ctx.arm_commit(n, ub);
                    Some(end)
                }
                None => None,
            },
            (Err(Stop::Undefined), Ok(y)) => {
                ctx.assume(n)?;
                ctx.arm_commit(n, ub);
                Some(y)
            }
            (Ok(x), Err(Stop::Undefined)) => {
                *self = a;
                ctx.assume(cond)?;
                ctx.arm_commit(cond, ua);
                Some(x)
            }
            _ => None,
        };
        match done {
            Some(_) => ctx.merge_done(),
            None => {
                ctx.merge_note(|| "source: not merged".into());
                *self = base;
                ctx.arm_discard(&mark);
            }
        }
        Ok(done)
    }

    /// Make this state, left by the arm taken where `cond` is false, the state after the
    /// region whose other arm left `a`.  Returns how the region ended and the coverage
    /// points of the other arm; None if the arms differ in more than values.
    fn join(
        &mut self,
        ctx: &mut Ctx,
        cond: T,
        base: &Self,
        a: Self,
        x: ArmEnd,
        y: ArmEnd,
    ) -> Option<(ArmEnd, Vec<u32>)> {
        let b = &*self;
        let same = a.events.len() == b.events.len()
            && a.events.len() == base.events.len()
            && a.volatile.len() == b.volatile.len()
            && a.volatile.len() == base.volatile.len()
            && a.volatile
                .iter()
                .zip(&b.volatile)
                .all(|(x, y)| x.ordinary == y.ordinary)
            && a.indirect.len() == b.indirect.len()
            && a.frames == b.frames
            && a.prev == b.prev
            && a.activations == b.activations
            && a.consts_ready == b.consts_ready
            && a.str_bases == b.str_bases
            && a.va_areas == b.va_areas
            && a.objs == b.objs
            && a.obj_types == b.obj_types
            && a.obj_aligns == b.obj_aligns
            && a.dyn_objs == b.dyn_objs
            && a.dyn_count == b.dyn_count
            && a.escaped == b.escaped
            && a.temps == b.temps
            && a.deref_roots == b.deref_roots
            && a.access_root == b.access_root
            && a.pending_masks == b.pending_masks
            && a.pending_borrow == b.pending_borrow
            && a.borrowing == b.borrowing
            && a.restricts == b.restricts
            && a.pending_fp == b.pending_fp
            && a.cut_snaps.len() == b.cut_snaps.len();
        if !same {
            return None;
        }
        let end = match (x, y) {
            (ArmEnd::Val(x), ArmEnd::Val(y)) if ctx.tm.width(x) == ctx.tm.width(y) => {
                ArmEnd::Val(ctx.join_value(cond, x, y)?)
            }
            (ArmEnd::Join, ArmEnd::Join) => ArmEnd::Join,
            (ArmEnd::Ret(None), ArmEnd::Ret(None)) => ArmEnd::Ret(None),
            (ArmEnd::Ret(Some(x)), ArmEnd::Ret(Some(y))) if ctx.tm.width(x) == ctx.tm.width(y) => {
                ArmEnd::Ret(Some(ctx.join_value(cond, x, y)?))
            }
            _ => return None,
        };
        let env = self.env;
        let epoch = base.mem.epoch;
        let mut read = |ctx: &mut Ctx, m: &Mem, addr: T, size: u8| {
            let mut init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, epoch);
            ctx.mem_read(m, addr, size, &mut init)
        };
        self.mem = ctx.join_mem(cond, &base.mem, &a.mem, &self.mem, true, &mut read)?;
        // What each arm accessed was accessed where that arm was taken.
        let n = ctx.tm.not(cond);
        let old = base.access_seq;
        let shift = a.access_seq - old;
        let mut accesses: Vec<Access> = self.accesses.iter().filter(|y| y.seq <= old).cloned().collect();
        for (list, g, shift) in [(&a.accesses, cond, 0), (&self.accesses, n, shift)] {
            for y in list.iter().filter(|y| y.seq > old) {
                let mut y = y.clone();
                y.seq += shift;
                y.guard = Some(match y.guard {
                    Some(inner) => ctx.tm.and(g, inner),
                    None => g,
                });
                accesses.push(y);
            }
        }
        if accesses.len() > MAX_ACCESSES {
            let excess = accesses.len() - MAX_ACCESSES;
            // (Dropping a store could hide that it gave the memory another type.)
            if accesses[..excess].iter().any(|y| y.store) {
                return None;
            }
            accesses.drain(..excess);
        }
        self.accesses = accesses;
        self.access_seq += shift;
        self.seq_points = self.seq_points.max(a.seq_points) + 1;
        // Either arm can lower / or % to a helper call (#289). These bits
        // only select contracts to try. The target code and the divisor on
        // the actual call path still have to satisfy the contract.
        self.divides |= a.divides;
        // Facts that hold on one side only are dropped; they are found again when needed.
        self.claims.retain(|c| a.claims.contains(c));
        self.read_structs.retain(|c| a.read_structs.contains(c));
        self.dead_exposed
            .retain(|d| a.dead_exposed.iter().any(|x| x.base == d.base));
        self.ended_locals.retain(|b| a.ended_locals.contains(b));
        self.claims_outside_gcc |= a.claims_outside_gcc;
        self.claims_typeless |= a.claims_typeless;
        self.untyped_ran |= a.untyped_ran;
        self.guessed_ran |= a.guessed_ran;
        self.touched.retain(|g| a.touched.contains(g));
        // Likewise the objects accessed by name and the accesses through pointers of unknown
        // origin: each is only there to assume, when the other kind is met later on the path,
        // that the two do not overlap (`apart_from_named`), which the access made on one side
        // only does not justify after the join.  Forgetting one only assumes less (an object
        // named again is recorded again, with what it implies then).
        self.named.retain(|x| a.named.contains(x));
        self.unknown_derefs.retain(|x| a.unknown_derefs.contains(x));
        self.spans.retain(|x| a.spans.contains(x));
        // And a step forward taken on one side only: what it implies (`forward_compared`)
        // is a condition of that side's behaviour, not of the other's.
        self.forward.retain(|x| a.forward.contains(x));
        self.steps.retain(|x| a.steps.contains(x));
        // (The root of the last pointer evaluated is set by each evaluation before it is read.)
        if self.ptr_root != a.ptr_root {
            self.ptr_root = None;
        }
        for x in &a.plain {
            if !self.plain.contains(x) {
                self.plain.push(*x);
            }
        }
        // (An ordinary access made on one side only says nothing of the object on the other.)
        self.plain_terms.retain(|x| a.plain_terms.contains(x));
        // (A volatile store is caught up only on a path that did nothing since: see
        // `catch_up_volatile`.)
        if self.vol_pending != a.vol_pending || self.world_loads != a.world_loads {
            self.vol_pending = None;
        }
        self.world_loads = self.world_loads.max(a.world_loads);
        // (A call the outermost function made in an arm was made on that side only: after
        // the region no call is the last one it made, until it makes another.)
        if a.tail_seq != base.tail_seq || self.tail_seq != base.tail_seq {
            self.tail_call = None;
            self.tail_seq = self.tail_seq.max(a.tail_seq);
        }
        // (Likewise for the functions the source follows; and a function that returned in
        // the region did so on one side only: its last call is not kept.)
        if a.inner_seq != base.inner_seq || self.inner_seq != base.inner_seq {
            self.inner_tails.clear();
            self.inner_seq = self.inner_seq.max(a.inner_seq);
        }
        for r in self.returns.iter_mut().skip(base.returns.len()) {
            r.tail = None;
        }
        self.last_br = None;
        let mut cov = a.cov;
        Some((end, cov.split_off(base.cov.len())))
    }

    /// Arrival at cut point `at` (a block, or a statement inside one: see `point`): record
    /// the state, and stop if this is the arrival the segment ends at.
    fn at_cut(&mut self, ctx: &mut Ctx, at: usize) -> R<Option<BodyEnd>> {
        if !self.cut_blocks.contains(&at) {
            return Ok(None);
        }
        if ctx.no_fork > 0 {
            // A loop head inside an arm: the region is not merged.
            return Err(Stop::Truncated(crate::sym::NO_FORK.into()));
        }
        let Some(dyns) = self.live_dyns() else {
            return Err(Stop::Unsupported(
                "loop proof: an object of dynamic size (variable-length array, alloca) of a followed function is live"
                    .into(),
            ));
        };
        // (the branch that led here, if it was one of this activation's)
        let depth = self.frames.len();
        let last_br = self.last_br.filter(|_| self.last_br_depth == depth);
        let pure = if self.pure_calls.is_empty() && self.pure_carried.is_empty() {
            Vec::new()
        } else {
            self.pure_values(ctx)
        };
        self.cut_snaps.push(CutSnap {
            block: at,
            from: self.came_from,
            mem: ctx.cut_memory(&self.mem)?,
            last_br,
            nev: self.events.len() as u32,
            dyns,
            known: (ctx.pc.len(), ctx.ub.len()),
            pure,
        });
        if let Some(st) = &mut self.steer {
            let nev = self.events.len() as u32;
            if st.spin > 0 {
                // (as often as the goals want some block: the other blocks of its loop are
                // arrived at as often, or once more)
                let wanted = (st.goals.iter())
                    .map(|g| st.goals.iter().filter(|h| h.0 == g.0).count())
                    .max()
                    .unwrap_or(0);
                let came = self.cut_snaps.iter().filter(|s| s.block == at).count();
                if came > wanted + st.spin {
                    return Err(Stop::Truncated(SPIN.into()));
                }
            }
            // (a goal inside a followed function is arrived at in an activation of its call
            // stack, where the cut point is named after it)
            if st.goals.get(st.next).is_some_and(|g| !g.2 && g.0 == at) {
                st.next += 1;
                if st.next == st.goals.len() {
                    st.done = Some(nev);
                    ctx.goals_at = Some(ctx.pos);
                }
            } else if depth == 1 && !st.whole && st.done.is_some_and(|d| nev > d) {
                st.stopped = true;
                self.last_br = last_br;
                return Ok(Some(BodyEnd::Cut(at)));
            }
        }
        let arrivals = match self.cut_only {
            Some(only) => self.cut_snaps.iter().filter(|s| s.block == only).count(),
            None if !self.cut_leads.is_empty() => {
                // (as many arrivals at this block as its cut points' lead, see `cut_leads`)
                let lead = self.cut_leads.iter().find(|l| l.0 == at).map_or(1, |l| l.1);
                let here = self.cut_snaps.iter().filter(|s| s.block == at).count();
                if here >= lead { self.cut_stop } else { 0 }
            }
            None => self.cut_snaps.len(),
        };
        if arrivals >= self.cut_stop && self.cut_only.is_none_or(|only| only == at) {
            self.last_br = last_br;
            return Ok(Some(BodyEnd::Cut(at)));
        }
        // (a new iteration: see `last_cond`)
        self.last_cond = None;
        self.iter_conds.clear();
        self.iter_lits.clear();
        Ok(None)
    }

    /// The source branched on `c`, `taken` or not, a condition the path had not decided
    /// before if `decided`: noted in `iter_lits` where segments end at cut points.
    fn note_lit(&mut self, ctx: &mut Ctx, c: T, taken: bool, decided: bool) {
        if decided && !self.cut_blocks.is_empty() && self.iter_lits.len() < ITER_LITS {
            self.iter_lits.push(if taken { c } else { ctx.tm.not(c) });
        }
    }

    /// Run the source from block `from` as an arm of a region that ends at block `until`
    /// (or by returning, when None).
    fn run_arm(&mut self, ctx: &mut Ctx, body: &Body, ret_ty: TypeId, from: usize, until: Option<usize>) -> R<ArmEnd> {
        match self.run_body(ctx, body, ret_ty, from, false, until)? {
            BodyEnd::Join => Ok(ArmEnd::Join),
            BodyEnd::Ret(v) => Ok(ArmEnd::Ret(v)),
            BodyEnd::Cut(_) => Err(Stop::Truncated(crate::sym::NO_FORK.into())),
        }
    }

    /// Merge the cases of a `switch` whose region ends at `until` (see `region_join`): the
    /// value selects the case of the first of `conds` (condition, block) that holds, or
    /// `default`.  The cases are merged one at a time, as the conditional "the first case,
    /// or else the switch of the rest": a chain of choices (`merge_arms`), so that the
    /// values the cases leave become choices on the switch's value and the source goes on
    /// as one path, however many cases there are.
    ///
    /// Sound because it is the same `switch`: the value selects the block of the first
    /// condition that holds (the cases of a C `switch` have distinct values, and GNU ranges
    /// do not overlap; the exploration path by path also takes the first), and the default
    /// exactly where none does; each conditional of the chain is merged by `merge_arms`,
    /// which joins its two sides exactly (every value they leave differently becomes a
    /// choice on the condition, what each side must not do is assumed where it is taken)
    /// or refuses.
    ///
    /// Ok(end) if merged; `Err(Some(block))` when the path decides, without forking, that
    /// the value selects that block (the state then is untouched); `Err(None)` when the
    /// cases cannot be merged (the state is untouched, and the caller decides the `switch`
    /// path by path).
    fn merge_switch(
        &mut self,
        ctx: &mut Ctx,
        body: &Body,
        ret_ty: TypeId,
        conds: &[(T, usize)],
        default: usize,
        until: Option<usize>,
    ) -> R<Result<ArmEnd, Option<usize>>> {
        for (i, &(c, blk)) in conds.iter().enumerate() {
            match ctx.probe(c) {
                Open::Known(true) => return Ok(Err(Some(blk))),
                Open::Known(false) => continue,
                Open::Unsure => return Ok(Err(None)),
                Open::Both => {}
            }
            let rest = &conds[i + 1..];
            let mut arm = |s: &mut Self, ctx: &mut Ctx, taken: bool| -> R<ArmEnd> {
                let to = if taken {
                    blk
                } else {
                    match s.merge_switch(ctx, body, ret_ty, rest, default, until)? {
                        Ok(end) => return Ok(end),
                        Err(Some(to)) => to,
                        Err(None) => return Err(Stop::Truncated(crate::sym::NO_FORK.into())),
                    }
                };
                s.run_arm(ctx, body, ret_ty, to, until)
            };
            return Ok(self.merge_open_arms(ctx, c, &mut arm)?.ok_or(None));
        }
        Ok(Err(Some(default)))
    }

    fn run_body(
        &mut self,
        ctx: &mut Ctx,
        body: &Body,
        ret_ty: TypeId,
        start: usize,
        mut skip_cut: bool,
        until: Option<usize>,
    ) -> R<BodyEnd> {
        let p = self.prog();
        let mut b = start;
        let mut last: Option<usize> = None;
        loop {
            ctx.step()?;
            if until == Some(b) {
                return Ok(BodyEnd::Join);
            }
            if self.frames.len() == 1 && last.is_some() {
                self.came_from = last;
            }
            if self.frames.len() == 1
                && let Some(st) = &mut self.steer
            {
                st.enter(b);
            }
            last = Some(b);
            if endless(body, b) {
                // `for (;;) {}`: the function stays here for ever and does nothing more.
                // That is an end of the path, which the binary must reach in the same way
                // (a branch to itself).
                self.event(ctx, "<hang>", Vec::new(), None, true);
                return Err(Stop::Halt);
            }
            // (A segment that starts inside a block starts at that statement: see `point`.)
            let first = if skip_cut {
                std::mem::take(&mut self.start_op)
            } else {
                0
            };
            // The cut point this block is, if any.
            let here = match self.frames.last().map(|f| f.chain) {
                _ if self.cut_blocks.is_empty() => None,
                _ if self.frames.len() == 1 => Some(b),
                Some(Some(k)) => Some(b | k << CHAIN_SHIFT),
                _ => None,
            };
            if let Some(id) = here {
                // A third arrival at the loop recorded in `revisited`, with a branch decided
                // since the second: the path goes round a loop whose exit test forks, which
                // unrolling ends only at the depth limit, and each further round costs more
                // than the one before (its terms and the conditions of its accesses grow).
                // The path stops here as it would at that limit, and `loops::attempt` does
                // with it what it does there (a cut point for the loop, from the second
                // arrival).  Only the search is cut short: a path stopped is never one
                // explored to its end (every consumer handles it as one out of depth, see
                // `loops::out_of_depth`), so the stop saves work and nothing else: what it
                // lets be proved within the budget, a larger budget proves without it.
                if !skip_cut
                    && let Some((r, at)) = self.revisited
                    && r == id
                    && ctx.pos > at
                {
                    return Err(Stop::Truncated(UNROLLED.into()));
                }
                // A loop the round has given a cut point to, gone round once: the rest of the
                // path is left to the next round, which has the cut point (see
                // `loops::attempt`, where such a path proves nothing and is not explored
                // further).  Going round it again would only unroll it once more, until the
                // third arrival above, at a cost that grows with each round.  (Not at the
                // first arrival: a path that fails before it is back there fails this round,
                // as it would have without the stop.)
                if !skip_cut && self.pending_stop.contains(&id) {
                    if self.pending_seen.contains(&id) {
                        return Err(Stop::Truncated(PENDING.into()));
                    }
                    self.pending_seen.push(id);
                }
                if !skip_cut && self.revisited.is_none() && self.revisit_watch.contains(&id) {
                    if self.revisit_seen.contains(&id) {
                        self.revisited = Some((id, ctx.pos));
                    } else {
                        self.revisit_seen.push(id);
                    }
                }
                if !skip_cut && let Some(end) = self.at_cut(ctx, id)? {
                    return Ok(end);
                }
                if first == 0 {
                    self.last_br = None;
                }
            }
            skip_cut = false;
            let blk = &body.blocks[b];
            for (i, op) in blk.ops.iter().enumerate().skip(first) {
                if i > 0
                    && i != first
                    && self.frames.len() == 1
                    && self.cut_points
                    && let Some(end) = self.at_cut(ctx, point(b, i))?
                {
                    return Ok(end);
                }
                *self.at.last_mut().expect("an activation") = (b, i);
                if op.cov != super::lower::NO_COV {
                    self.cov.push(op.cov);
                    crate::explain::report::at_src(ctx.pc.len(), op.cov);
                }
                self.full_expression();
                match &op.kind {
                    OpKind::Eval(e) => {
                        self.eval(ctx, e)?;
                    }
                    OpKind::Init { var, zero, items } => {
                        let base = self.local_base(*var);
                        let lty = p.funcs[self.frames.last().unwrap().func as usize].locals[*var as usize].ty;
                        self.init_object(ctx, base, lty, *zero, items)?;
                    }
                }
                self.resumed()?;
            }
            let n = blk.ops.len();
            if n > 0
                && n != first
                && self.frames.len() == 1
                && self.cut_points
                && let Some(end) = self.at_cut(ctx, point(b, n))?
            {
                return Ok(end);
            }
            *self.at.last_mut().expect("an activation") = (b, blk.ops.len());
            if blk.term_cov != super::lower::NO_COV {
                self.cov.push(blk.term_cov);
                crate::explain::report::at_src(ctx.pc.len(), blk.term_cov);
            }
            self.full_expression();
            match &blk.term {
                Term::Jump(t) => b = *t,
                Term::Br(c, t, f) => {
                    if let Some(st) = &self.steer {
                        self.want = st.prefer(self.frames.last().and_then(|f| f.chain), *t, *f);
                    }
                    let v = self.eval(ctx, c)?;
                    self.resumed()?;
                    let nz = self.truth(ctx, v, c.ty);
                    if ctx.merge {
                        let key = (body as *const Body as usize, b);
                        let join = match ctx.src_joins.get(&key) {
                            Some(j) => *j,
                            None => {
                                let j = region_join(body, b);
                                ctx.src_joins.insert(key, j);
                                j
                            }
                        };
                        if let Some(j) = join {
                            let until = (j != usize::MAX).then_some(j);
                            let (t, f) = (*t, *f);
                            let mut arm = |s: &mut Self, ctx: &mut Ctx, taken: bool| -> R<ArmEnd> {
                                match s.run_body(ctx, body, ret_ty, if taken { t } else { f }, false, until)? {
                                    BodyEnd::Join => Ok(ArmEnd::Join),
                                    BodyEnd::Ret(v) => Ok(ArmEnd::Ret(v)),
                                    BodyEnd::Cut(_) => Err(Stop::Truncated(crate::sym::NO_FORK.into())),
                                }
                            };
                            match self.merge_arms(ctx, nz, &mut arm)? {
                                Some(ArmEnd::Join) => {
                                    b = j;
                                    continue;
                                }
                                Some(ArmEnd::Ret(v)) => return Ok(BodyEnd::Ret(v)),
                                _ => {}
                            }
                        }
                    }
                    ctx.fork_kind = if self.frames.len() > 1 { 6 } else { 3 };
                    if !ctx.merge {
                        // (For `verify::verify_function`: is this a region merging could join?)
                        let key = (body as *const Body as usize, b);
                        let join = match ctx.src_joins.get(&key) {
                            Some(j) => *j,
                            None => {
                                let j = region_join(body, b);
                                ctx.src_joins.insert(key, j);
                                j
                            }
                        };
                        if join.is_some() {
                            ctx.fork_why = Some(MERGEABLE);
                        } else if ctx.profile {
                            ctx.fork_why = Some(region_obstacle(body, b));
                        }
                    } else if ctx.profile {
                        ctx.fork_why = Some("tried");
                    }
                    let mut open = false;
                    if let Some(st) = &self.steer {
                        let chain = self.frames.last().and_then(|f| f.chain);
                        ctx.steer = st.prefer(chain, *t, *f);
                        open = st.both_lead(chain, *t, *f);
                    }
                    let p0 = ctx.pos;
                    // (whether the path had decided the condition before: see `last_cond`)
                    let fresh = !self.cut_blocks.is_empty() && {
                        let n = ctx.tm.not(nz);
                        !ctx.tm.is_true(nz) && !ctx.tm.is_true(n) && !ctx.pc.contains(&nz) && !ctx.pc.contains(&n)
                    };
                    let known = ctx.pc.len();
                    let taken = ctx.branch(nz)?;
                    // (decided by the path only where the prover could not tell, see
                    // `iter_lits`)
                    let decided = ctx.pc.len() > known;
                    if let Some(st) = &mut self.steer {
                        st.note_open(open, p0, ctx.pos, b);
                    }
                    if !self.cut_blocks.is_empty() {
                        self.last_br = Some((b, taken));
                        self.last_br_depth = self.frames.len();
                        self.note_lit(ctx, nz, taken, decided);
                        if fresh
                            && let Some(c) = self.last_cond.replace(nz)
                            && self.iter_conds.len() < ITER_CONDS
                        {
                            self.iter_conds.push(c);
                        }
                    }
                    b = if taken { *t } else { *f };
                }
                Term::Switch(e, cases, default) => {
                    let v = self.eval(ctx, e)?;
                    self.resumed()?;
                    let w = ctx.tm.width(v);
                    // (The condition under which the value selects each case, in the order of
                    // the cases.)
                    let case_conds = |ctx: &mut Ctx| -> Vec<(T, usize)> {
                        (cases.iter())
                            .map(|&(lo, hi, blk)| {
                                let k = ctx.tm.konst(w, lo);
                                let c = if lo == hi {
                                    ctx.tm.eq(v, k)
                                } else {
                                    let d = ctx.tm.sub(v, k);
                                    let span = ctx.tm.konst(w, hi.wrapping_sub(lo));
                                    ctx.tm.ule(d, span)
                                };
                                (c, blk)
                            })
                            .collect()
                    };
                    let key = (body as *const Body as usize, b);
                    let join = match ctx.src_joins.get(&key) {
                        Some(j) => *j,
                        None => {
                            let j = region_join(body, b);
                            ctx.src_joins.insert(key, j);
                            j
                        }
                    };
                    if ctx.merge
                        && let Some(j) = join
                        && !cases.is_empty()
                    {
                        let until = (j != usize::MAX).then_some(j);
                        let conds = case_conds(ctx);
                        match self.merge_switch(ctx, body, ret_ty, &conds, *default, until)? {
                            Ok(ArmEnd::Join) => {
                                b = j;
                                continue;
                            }
                            Ok(ArmEnd::Ret(v)) => return Ok(BodyEnd::Ret(v)),
                            Ok(ArmEnd::Val(_)) => unreachable!("a switch arm ends at a block"),
                            Err(Some(to)) => {
                                b = to;
                                continue;
                            }
                            Err(None) => {}
                        }
                    }
                    // (For `verify::verify_function`: is this a region merging could join?)
                    let why = if ctx.merge {
                        ctx.profile.then_some("tried")
                    } else if join.is_some() {
                        Some(MERGEABLE)
                    } else {
                        ctx.profile.then(|| region_obstacle(body, b))
                    };
                    let mut target = *default;
                    // The cases by value, when none of them wraps round as an unsigned range:
                    // a large `switch` is then decided by halving (a dozen decisions for a
                    // hundred cases) and not case by case, which would make every path through
                    // an interpreter's dispatch as deep as the number of its opcodes.
                    let mask = if w >= 64 { u64::MAX } else { (1u64 << w) - 1 };
                    let mut sorted: Vec<(u64, u64, usize)> =
                        cases.iter().map(|&(lo, hi, blk)| (lo & mask, hi & mask, blk)).collect();
                    sorted.sort_unstable();
                    let ordered = sorted.len() > 4
                        && sorted.iter().all(|c| c.0 <= c.1)
                        && sorted.windows(2).all(|p| p[0].1 < p[1].0);
                    let mut rest: &[(u64, u64, usize)] = if ordered { &sorted } else { cases };
                    // (A directed sample goes for the case nearest its goal, or the default.)
                    let chain = self.frames.last().and_then(|f| f.chain);
                    let want: Option<usize> = match self.steer.as_ref().and_then(|st| st.map(chain)) {
                        Some(m) => {
                            let d = |b: usize| m.get(b).copied().unwrap_or(u32::MAX);
                            let best = cases.iter().map(|c| c.2).chain([*default]).min_by_key(|&b| d(b));
                            best.filter(|&b| d(b) != u32::MAX)
                        }
                        _ => None,
                    };
                    let in_case = |r: &[(u64, u64, usize)]| want.map(|w| r.iter().any(|c| c.2 == w));
                    let known = ctx.pc.len();
                    while ordered && rest.len() > 2 {
                        let mid = rest.len() / 2;
                        let k = ctx.tm.konst(w, rest[mid].0);
                        let below = ctx.tm.ult(v, k);
                        ctx.fork_kind = if self.frames.len() > 1 { 6 } else { 4 };
                        ctx.fork_why = why;
                        ctx.steer = match (in_case(&rest[..mid]), in_case(&rest[mid..])) {
                            (Some(true), Some(false)) => Some(true),
                            (Some(false), Some(true)) => Some(false),
                            _ => None,
                        };
                        rest = if ctx.branch(below)? { &rest[..mid] } else { &rest[mid..] };
                    }
                    for (lo, hi, blk) in rest {
                        let k = ctx.tm.konst(w, *lo);
                        let c = if lo == hi {
                            ctx.tm.eq(v, k)
                        } else {
                            // lo <= v <= hi in the type of the controlling expression.
                            let d = ctx.tm.sub(v, k);
                            let span = ctx.tm.konst(w, hi.wrapping_sub(*lo));
                            ctx.tm.ule(d, span)
                        };
                        ctx.fork_kind = if self.frames.len() > 1 { 6 } else { 4 };
                        ctx.fork_why = why;
                        ctx.steer = want.map(|w| w == *blk);
                        if ctx.branch(c)? {
                            target = *blk;
                            break;
                        }
                    }
                    // (What the path decided: the case taken, or for the default that the value
                    // is none of the cases'; not where the cases were halved, which the binary
                    // need not do at the same places, see `iter_lits`.)
                    if ctx.pc.len() > known {
                        for &(lo, hi, blk) in &sorted {
                            if lo == hi && (blk == target || target == *default) {
                                let k = ctx.tm.konst(w, lo);
                                let c = ctx.tm.eq(v, k);
                                self.note_lit(ctx, c, blk == target, true);
                            }
                        }
                    }
                    b = target;
                }
                Term::Ret(None) => return Ok(BodyEnd::Ret(None)),
                Term::Ret(Some(e)) if matches!(p.ty(ret_ty), Type::Record(_)) => {
                    // The result outlives the locals: copy it to a temporary.
                    let v = self.eval(ctx, e)?;
                    self.resumed()?;
                    let view = crate::rust::tagged::slice_variant(p, ret_ty).map_or(ret_ty, |(t, _)| t);
                    if let Some((_, set)) = crate::rust::tagged::thin_variant(p, ret_ty) {
                        let (ptr, live) = self.borrow_result_word(ctx, v, 4, set);
                        self.check_borrow_return(ctx, e, ptr, Some(live))?;
                    } else if let Some(max) = crate::rust::slice_max_len(p, view) {
                        self.check_slice_return(ctx, e, v, ret_ty, max)?;
                    }
                    let t = self.temp(ctx, "ret");
                    self.copy(ctx, t, v, p.size_of(ret_ty).unwrap_or(0));
                    return Ok(BodyEnd::Ret(Some(t)));
                }
                Term::Ret(Some(e)) => {
                    if !p.is_scalar(ret_ty) {
                        return self.unsupported("returning a non-integer value", e);
                    }
                    let v = self.eval(ctx, e)?;
                    self.resumed()?;
                    return Ok(BodyEnd::Ret(Some(v)));
                }
                Term::Unreachable => return Err(Stop::Undefined),
            }
        }
    }
}

/// The scalar and array members of structure type `ty`, nested structures flattened:
/// (offset, size).  None if it has a union, a bit-field or an incomplete member.
fn leaves(prog: &Program, ty: TypeId, base: u32, out: &mut Vec<(u32, u32)>) -> Option<()> {
    match prog.ty(ty) {
        Type::Record(r) => {
            let r = &prog.records[*r as usize];
            if r.is_union || !r.complete {
                return None;
            }
            for f in &r.fields {
                if f.bits.is_some() {
                    return None;
                }
                leaves(prog, f.ty, base + f.offset, out)?;
            }
        }
        _ => out.push((base, prog.size_of(ty)?)),
    }
    Some(())
}

/// The test a function makes before anything else, where one of its outcomes returns at
/// once: (the condition, whether a non-zero value of it is the outcome that returns).  Only
/// a condition `plain` on the function's parameters (see `call`).
fn leading_return(p: &Program, fid: u32) -> Option<(&Expr, bool)> {
    let f = &p.funcs[fid as usize];
    let body = f.body.as_ref()?;
    let first = body.blocks.first()?;
    let Term::Br(c, a, b) = &first.term else { return None };
    if !first.ops.is_empty() || f.variadic_def || !plain(p, c, Some(f.nparams)) {
        return None;
    }
    let returns = |k: usize| {
        body.blocks
            .get(k)
            .is_some_and(|b| b.ops.is_empty() && matches!(b.term, Term::Ret(_)))
    };
    match (returns(*a), returns(*b)) {
        (true, false) => Some((c, true)),
        (false, true) => Some((c, false)),
        _ => None,
    }
}

/// An immediate unsigned division of word parameters by a known nonzero
/// divisor. Use the already evaluated arguments, even across translation
/// units. Repeated quotients then simplify just as in an inlined expression.
fn quotient_result(ctx: &mut Ctx, p: &Program, f: &Func, args: &[Expr], vals: &[T]) -> Option<T> {
    let entry = f.body.as_ref()?.blocks.first()?;
    let Term::Ret(Some(e)) = &entry.term else { return None };
    let EK::Bin(BinOp::Div, x, d) = &e.kind else {
        return None;
    };
    let word = |t| p.is_integer(t) && !p.is_signed(t) && p.bits(t) == 32 && !p.is_volatile(t);
    if !entry.ops.is_empty() || !word(f.ty.ret) || !word(e.ty) || args.len() != f.nparams || vals.len() != f.nparams {
        return None;
    }
    let operand = |e: &Expr| {
        let EK::Load(l) = &e.kind else { return None };
        let EK::Local(i) = l.kind else { return None };
        let i = i as usize;
        let v = *vals.get(i)?;
        (word(f.locals[i].ty) && word(args[i].ty) && word(e.ty) && ctx.tm.width(v) == 32).then_some(v)
    };
    let x = operand(x)?;
    let d = operand(d)?;
    (ctx.tm.as_const(d)? != 0).then(|| ctx.tm.udiv(x, d))
}

/// An argument made only of what `plain` allows, reading any non-volatile local.
fn plain_arg(p: &Program, e: &Expr) -> bool {
    plain(p, e, None)
}

/// An expression with no effect that cannot be undefined: constants, conversions between
/// integer and pointer types, `!`, `&&`, `||`, equality comparisons, relational comparisons
/// of integers, and reads of non-volatile scalar locals (of the parameters only, with
/// `params`).
fn plain(p: &Program, e: &Expr, params: Option<usize>) -> bool {
    let scalar = |t: TypeId| p.is_scalar(t) && !p.is_float(t) && !p.is_volatile(t);
    match &e.kind {
        EK::Const(_) => scalar(e.ty),
        EK::Load(l) => {
            matches!(l.kind, EK::Local(i) if params.is_none_or(|n| (i as usize) < n)) && scalar(l.ty) && scalar(e.ty)
        }
        EK::Cast(a) => scalar(e.ty) && scalar(a.ty) && plain(p, a, params),
        EK::LogNot(a) => plain(p, a, params),
        EK::LogAnd(a, b) | EK::LogOr(a, b) => plain(p, a, params) && plain(p, b, params),
        EK::Bin(BinOp::Eq | BinOp::Ne, a, b) => plain(p, a, params) && plain(p, b, params),
        EK::Bin(BinOp::Lt | BinOp::Le, a, b) => {
            p.is_integer(a.ty) && p.is_integer(b.ty) && plain(p, a, params) && plain(p, b, params)
        }
        _ => false,
    }
}

/// `cond` (a `plain` condition on the parameters of `fid`) with each read of a parameter
/// replaced by the conversion of the call's argument to the parameter's type: the value the
/// parameter has when the function starts.
fn with_args(p: &Program, fid: u32, cond: &Expr, args: &[Expr]) -> Expr {
    let f = &p.funcs[fid as usize];
    let mut e = cond.clone();
    fn walk(e: &mut Expr, f: &Func, args: &[Expr]) {
        if let EK::Load(l) = &e.kind
            && let EK::Local(i) = l.kind
            && let Some(a) = args.get(i as usize)
        {
            let ty = f.locals[i as usize].ty;
            let conv = Expr {
                kind: EK::Cast(Box::new(a.clone())),
                ty,
                loc: e.loc,
            };
            *e = if e.ty == ty {
                conv
            } else {
                Expr {
                    kind: EK::Cast(Box::new(conv)),
                    ty: e.ty,
                    loc: e.loc,
                }
            };
            return;
        }
        match &mut e.kind {
            EK::Cast(a) | EK::LogNot(a) => walk(a, f, args),
            EK::LogAnd(a, b) | EK::LogOr(a, b) | EK::Bin(_, a, b) => {
                walk(a, f, args);
                walk(b, f, args);
            }
            _ => {}
        }
    }
    walk(&mut e, f, args);
    e
}

/// An access to an element of a global array at a constant place, `a[k]` or `*a` (the operand
/// of the `Deref` that designates the element): the array and the byte offset of the element.
fn const_element(e: &Expr) -> Option<(u32, u32)> {
    fn index(e: &Expr) -> Option<i64> {
        match &e.kind {
            EK::Cast(x) => index(x),
            EK::Const(c) => Some(*c as u32 as i32 as i64),
            _ => None,
        }
    }
    let (base, off) = match &e.kind {
        EK::PtrAdd(b, i, size) => (&**b, index(i)?.checked_mul(*size as i64)?),
        _ => (e, 0),
    };
    let mut base = base;
    while let EK::Cast(x) = &base.kind {
        base = x;
    }
    match &base.kind {
        EK::Addr(x) => match x.kind {
            EK::Global(g) => Some((g, u32::try_from(off).ok()?)),
            _ => None,
        },
        _ => None,
    }
}

/// For each global array the program uses, the places of its elements the program accesses,
/// (byte offset, size), when every use of the array is the load or store of an element at a
/// constant index within the array: `a[2] = x`, `y = a[0]`, `a[1]++` (None for an array used
/// in any other way: indexed by a variable, its address kept, passed or compared, named in an
/// initialiser, or accessed at two places that overlap without being the same).
///
/// LLVM's global SRA replaces such an array, whose address is never used as a whole, by one
/// object per place the program accesses (`a.0`, `a.1`, ... in the order of the offsets), and
/// drops the elements nothing accesses.  Only these uses are in the source, so the program's
/// behaviour depends only on those elements: binding each part to its place (`split_globals`)
/// leaves every other element without an address, and an access to one of them (or any other
/// use, should one appear that this did not see) is unsupported in `CExec::lvalue`.
fn element_slots(prog: &Program) -> HashMap<u32, Option<std::collections::BTreeSet<(u32, u32)>>> {
    type Slots = HashMap<u32, Option<std::collections::BTreeSet<(u32, u32)>>>;
    fn walk(p: &Program, e: &Expr, out: &mut Slots) {
        if let EK::Deref(ptr) = &e.kind
            && let Some((g, off)) = const_element(ptr)
            && matches!(p.ty(p.globals[g as usize].ty), Type::Array(..))
        {
            let fits = p.size_of(e.ty).filter(|&n| n > 0).and_then(|n| {
                let total = p.size_of(p.globals[g as usize].ty)?;
                (off.checked_add(n)? <= total).then_some(n)
            });
            let entry = out.entry(g).or_insert_with(|| Some(Default::default()));
            match (fits, entry.as_mut()) {
                (Some(n), Some(set)) if !p.is_volatile(e.ty) => {
                    set.insert((off, n));
                }
                _ => *entry = None,
            }
            // (The index is a constant: nothing else to walk.)
            return;
        }
        if let EK::Global(g) = e.kind {
            out.insert(g, None);
        }
        for x in e.children() {
            walk(p, x, out);
        }
    }
    let mut out = Slots::new();
    for f in &prog.funcs {
        if let Some(body) = &f.body {
            body.exprs().for_each(|e| walk(prog, e, &mut out));
        }
    }
    for g in &prog.globals {
        for (_, sym, _) in g.init.iter().flat_map(|i| &i.relocs) {
            if let SymRef::Global(i) = sym {
                out.insert(*i, None);
            }
        }
    }
    // Two places that overlap without being one: not parts LLVM would make.
    for v in out.values_mut() {
        if v.as_ref().is_some_and(|s| {
            let s: Vec<_> = s.iter().collect();
            s.windows(2).any(|w| w[0].0 + w[0].1 > w[1].0)
        }) {
            *v = None;
        }
    }
    out
}

/// For each function of `unit` whose code is bound (at an address no other function has) and
/// that accesses broken-up global `g`: (the members, indices into `fields`, its source
/// accesses itself; those it or the functions of the unit it calls, transitively, access;
/// the parts, indices into `syms`, its code loads or stores at or passes the address of).
fn unit_evidence(
    prog: &Program,
    image: &Image,
    code_for: impl Fn(usize) -> Option<(u32, u32)>,
    unit: usize,
    g: u32,
    fields: &[(u32, u32, Vec<u8>)],
    syms: &[(u32, &crate::image::Symbol)],
) -> Vec<(HashSet<usize>, HashSet<usize>, HashSet<usize>)> {
    // The place within `g` that expression `e` designates (a member, or an element at a
    // constant index): (byte offset, size).
    fn place(p: &Program, e: &Expr, g: u32) -> Option<(u32, u32)> {
        let size = p.size_of(e.ty)?;
        match &e.kind {
            EK::Member(b, off) => {
                let (mut root, mut total) = (&**b, *off);
                while let EK::Member(inner, o) = &root.kind {
                    (root, total) = (&**inner, total.checked_add(*o)?);
                }
                matches!(root.kind, EK::Global(x) if x == g).then_some((total, size))
            }
            EK::Deref(ptr) => const_element(ptr).filter(|x| x.0 == g).map(|x| (x.1, size)),
            _ => None,
        }
    }
    fn walk(
        p: &Program,
        e: &Expr,
        g: u32,
        fields: &[(u32, u32, Vec<u8>)],
        out: &mut HashSet<usize>,
        calls: &mut Vec<u32>,
    ) {
        if let Some((off, n)) = place(p, e, g) {
            out.extend((0..fields.len()).filter(|&f| fields[f].0 < off + n && off < fields[f].0 + fields[f].1));
            return;
        }
        if let EK::Func(f) = e.kind {
            calls.push(f);
        }
        for x in e.children() {
            walk(p, x, g, fields, out, calls);
        }
    }
    let in_unit = |k: usize| prog.func_unit.get(k).copied().unwrap_or(0) as usize == unit;
    let mut direct: Vec<HashSet<usize>> = vec![HashSet::new(); prog.funcs.len()];
    let mut callees: Vec<Vec<u32>> = vec![Vec::new(); prog.funcs.len()];
    for k in (0..prog.funcs.len()).filter(|&k| in_unit(k)) {
        if let Some(body) = &prog.funcs[k].body {
            for e in body.exprs() {
                walk(prog, e, g, fields, &mut direct[k], &mut callees[k]);
            }
        }
    }
    let mut out = Vec::new();
    for k in (0..prog.funcs.len()).filter(|&k| in_unit(k)) {
        let Some((fa, len)) = code_for(k) else { continue };
        let mut reach: HashSet<usize> = HashSet::new();
        let mut seen: HashSet<u32> = HashSet::new();
        let mut todo = vec![k as u32];
        while let Some(f) = todo.pop() {
            if !seen.insert(f) || !in_unit(f as usize) {
                continue;
            }
            reach.extend(direct[f as usize].iter().copied());
            todo.extend(callees[f as usize].iter().copied());
        }
        let (loads, passed, _) = constant_accesses(image, fa & !1, len);
        let parts: HashSet<usize> = (0..syms.len())
            .filter(|&m| {
                let s = syms[m].1;
                loads
                    .iter()
                    .chain(&passed)
                    .any(|&a| a >= s.addr && a - s.addr < s.size.max(1))
            })
            .collect();
        if direct[k].is_empty() && parts.is_empty() {
            continue;
        }
        out.push((direct[k].clone(), reach, parts));
    }
    out
}

/// The parts of broken-up structures: (offset in the structure, size, address) of each.
type Split = HashMap<u32, Vec<(u32, u32, u32)>>;

/// Structures with static storage that have no symbol of their own but whose members do:
/// LLVM replaces a structure whose address is never used as a whole by one object per member
/// that the program uses, named `name.N`.  A part is bound to a member only if the sizes and
/// the initial contents leave a single way to do it (see below), and only parts of the
/// object's own file are considered.
fn split_globals(
    prog: &Program,
    image: &Image,
    global_addr: &[Option<u32>],
    code_for: impl Fn(usize) -> Option<(u32, u32)>,
) -> (Split, Vec<u32>) {
    let mut out = HashMap::new();
    let mut unsure = Vec::new();
    let mut parts: HashMap<&str, Vec<(u32, &crate::image::Symbol)>> = HashMap::new();
    for s in image.symbols.iter().filter(|s| s.kind != crate::image::SymKind::Func) {
        if let Some((base, n)) = s.name.rsplit_once('.')
            && let Ok(n) = n.parse::<u32>()
        {
            parts.entry(base).or_default().push((n, s));
        }
    }
    if parts.is_empty() {
        return (out, unsure);
    }
    let unit_stems: Vec<&str> = prog.units.iter().map(|u| file_stem(u)).collect();
    let named_alike = files_named_alike(image, &unit_stems);
    let mut slots = None;
    for (i, g) in prog.globals.iter().enumerate() {
        let Some(syms) = parts.get(&*g.name) else { continue };
        if global_addr[i].is_some() || !g.defined || g.is_volatile || image.object(&g.name).is_some() {
            continue;
        }
        // (Two objects of the name, in two files: which parts are whose is not known.)
        if prog.globals.iter().filter(|o| o.defined && o.name == g.name).count() != 1 {
            continue;
        }
        let unit = prog.global_unit.get(i).copied().unwrap_or(0) as usize;
        let mut syms: Vec<(u32, &crate::image::Symbol)> = (syms.iter().copied())
            .filter(|s| symbol_units(&unit_stems, named_alike, recorded_file(s.1)).is_none_or(|v| v.contains(&unit)))
            .collect();
        syms.sort_by_key(|s| s.0);
        if syms.windows(2).any(|w| w[0].0 == w[1].0) {
            continue;
        }
        let mut fields = Vec::new();
        match prog.ty(g.ty) {
            Type::Record(_) => {
                if leaves(prog, g.ty, 0, &mut fields).is_none() {
                    continue;
                }
            }
            // An array: the parts are the elements the source accesses (see `element_slots`).
            Type::Array(..) => {
                let slots = slots.get_or_insert_with(|| element_slots(prog));
                let Some(Some(s)) = slots.get(&(i as u32)) else {
                    continue;
                };
                // Exactly one part per place the source accesses, each of its size: the
                // assignment below is then the only one (the ways count it), and no part is
                // left for an access the source does not make.
                if s.len() != syms.len() {
                    continue;
                }
                fields = s.iter().copied().collect();
            }
            _ => continue,
        }
        // Initial contents.  (An address in the initialiser is not compared here: refuse.)
        let init = g.init.as_ref();
        if init.is_some_and(|x| !x.relocs.is_empty()) || syms.len() > fields.len() {
            continue;
        }
        // Which part is which member: the numbers in the parts' names are the order the
        // compiler emits them in, which nothing in the image's bytes shows, so they decide
        // nothing.  The sizes and the initial contents do: a part is a member's only if it
        // has the member's size and the member's initial contents, and the assignment is
        // made only if it is the only one these leave (each part alone with one member of
        // its size and contents).  Any assignment that keeps the parts distinct, with the
        // members' contents, is sound (a function that uses another part than the one
        // chosen for a member is a difference, never an equivalence); being the only one
        // keeps a wrong choice from being reported as a difference that is none.
        let want = |off: u32, size: u32| -> Vec<u8> {
            (off..off + size)
                .map(|o| init.and_then(|x| x.bytes.get(o as usize).copied()).unwrap_or(0))
                .collect()
        };
        let have = |sym: &crate::image::Symbol| -> Vec<u8> {
            match image.read(sym.addr, sym.size) {
                Some(b) => b.to_vec(),
                None => vec![0; sym.size as usize],
            }
        };
        let fields: Vec<(u32, u32, Vec<u8>)> = fields.iter().map(|&(o, n)| (o, n, want(o, n))).collect();
        // The members each part may be by its size and contents.
        let mut cands: Vec<Vec<usize>> = (syms.iter())
            .map(|(_, sym)| {
                let bytes = have(sym);
                (0..fields.len())
                    .filter(|&f| fields[f].1 == sym.size && fields[f].2 == bytes)
                    .collect()
            })
            .collect();
        let unique = |cands: &[Vec<usize>]| {
            cands.iter().all(|c| c.len() == 1) && {
                let mut m: Vec<usize> = cands.iter().map(|c| c[0]).collect();
                m.sort_unstable();
                m.windows(2).all(|w| w[0] != w[1])
            }
        };
        // Several parts alike (`static struct { char *buf; int pos; int len; } rl;` all zero
        // at first): what the unit's functions access tells them apart.  For a function
        // whose code is bound (at an address no other source function has), the parts its
        // code loads, stores or passes the address of must be among the members it or the
        // functions of the unit it calls access, and a member it accesses itself must be
        // among the parts its code touches.  A part is bound to a member only if that leaves
        // one member for it, and each member to one part.
        // (When the code contradicts every member for some part, a function's code is not
        // what its source says, and the code decides nothing: the sizes and contents stay.)
        if !unique(&cands) && cands.iter().all(|c| !c.is_empty()) {
            let users = unit_evidence(prog, image, &code_for, unit, i as u32, &fields, &syms);
            let mut told = cands.clone();
            for (k, c) in told.iter_mut().enumerate() {
                c.retain(|&m| {
                    users.iter().all(|(direct, reach, parts)| {
                        (!parts.contains(&k) || reach.contains(&m)) && (!direct.contains(&m) || parts.contains(&k))
                    })
                });
            }
            if told.iter().all(|c| !c.is_empty()) {
                cands = told;
            }
        }
        let sure = unique(&cands);
        if !sure {
            // Still several ways: the one that keeps the order of the parts' numbers, if it is
            // the only such way.  That order is only a suggestion (LLVM numbers the parts in
            // the order of the members, but nothing in the image shows it), so the placement
            // is kept only as a choice: any placement that keeps the parts distinct and
            // gives each member its own contents is sound for a proof, and a difference found
            // by a function that uses the structure is not reported as one, since it may come
            // from the choice (see `CEnv::split_unsure`).  ways[k][j]: the number of ways to
            // place parts k.. on members j.. (capped at 2).
            let (np, nf) = (syms.len(), fields.len());
            let mut ways = vec![vec![0u8; nf + 2]; np + 1];
            ways[np] = vec![1; nf + 2];
            for k in (0..np).rev() {
                for j in (0..nf).rev() {
                    let here = if cands[k].contains(&j) { ways[k + 1][j + 1] } else { 0 };
                    ways[k][j] = (here + ways[k][j + 1]).min(2);
                }
            }
            if ways[0][0] != 1 {
                continue;
            }
            let mut j = 0;
            for (k, c) in cands.iter_mut().enumerate() {
                while !(c.contains(&j) && ways[k + 1][j + 1] == 1) {
                    j += 1;
                }
                *c = vec![j];
                j += 1;
            }
            unsure.push(i as u32);
        }
        let bound: Vec<(u32, u32, u32)> = (syms.iter().zip(&cands))
            .map(|((_, sym), c)| (fields[c[0]].0, fields[c[0]].1, sym.addr))
            .collect();
        if bound.len() == syms.len() {
            out.insert(i as u32, bound);
        }
    }
    (out, unsure)
}

#[cfg(test)]
mod tests {
    use super::exclude_read_only;
    use crate::sym::{Ctx, Limits};

    #[test]
    fn named_object_ranges_match_symbol_membership() {
        use crate::image::{Image, SymKind, Symbol};
        let sym = |name: &str, addr, size, kind| Symbol {
            name: name.into(),
            addr,
            size,
            kind,
            global: false,
            file: None,
        };
        let image = Image {
            symbols: vec![
                sym("inside", 12, 1, SymKind::Object),
                sym("prefix", 8, 4, SymKind::Object),
                sym("whole", 8, 10, SymKind::Object),
                sym("overlap", 16, 7, SymKind::Object),
                sym("next", 23, 2, SymKind::Object),
                sym("empty", 25, 0, SymKind::Object),
                sym("isolated", 26, 1, SymKind::Object),
                sym(".L.str.1", 0, 32, SymKind::Object),
                sym("function", 0, 32, SymKind::Func),
                sym("other", 0, 32, SymKind::Other),
                sym("top", u32::MAX - 3, 8, SymKind::Object),
            ],
            ..Default::default()
        };
        let ranges = super::NamedObjectRanges::new(&image);
        for a in (0..=32).chain(u32::MAX - 8..=u32::MAX) {
            let inside = image
                .symbols
                .iter()
                .any(|s| s.kind == SymKind::Object && a >= s.addr && a - s.addr < s.size && !s.name.starts_with(".L"));
            assert_eq!(ranges.contains(a), inside, "{a:#x}");
        }
    }

    #[test]
    fn literal_placement_checks_only_the_start_against_named_objects() {
        let prog = crate::c::parse_text(
            "app.c",
            r#"const char *msg(void) { return "abc"; }"#,
            &Default::default(),
        )
        .unwrap();
        let image = crate::image::Image::from_raw(
            b"abc\0abc\0abc\0",
            0x1000,
            "00001000 8 R outer
             00001000 2 R alias
             00001002 1 r nested
             00001008 4 r .L.str.1
             00001009 3 R later",
        )
        .unwrap();
        assert_eq!(super::CEnv::new(&prog, &image).str_addr, [Some(0x1008)]);
    }

    #[test]
    fn unique_code_distinguishes_folded_sources_from_symbol_aliases() {
        let image = crate::image::Image::from_raw(
            &[0; 32],
            0x1000,
            "00001000 4 T folded
             00001004 2 T A
             00001004 8 T __aeabi_uidivmod
             00001010 4 T Adivmod
             00001010 6 T __aeabi_idivmod
             00001018 4 D data",
        )
        .unwrap();
        let addrs = [
            Some(0x1000),
            None,
            Some(0x1004),
            Some(0x1010),
            Some(0x1018),
            Some(0x1000),
        ];
        let code = super::unique_code(&image, &addrs);
        assert_eq!(
            code,
            [
                None,
                None,
                Some((0x1004, 8)),
                Some((0x1010, 4)),
                Some((0x1018, 0)),
                None
            ]
        );
        for (i, &a) in addrs.iter().enumerate() {
            let expected = a
                .filter(|a| addrs.iter().filter(|&&x| x == Some(*a)).count() == 1)
                .map(|a| (a, image.func_at(a).map_or(0, |s| s.size)));
            assert_eq!(code[i], expected);
        }
    }

    #[test]
    fn literal_search_preserves_all_candidates_in_segment_order() {
        let mut image = crate::image::Image::from_raw(b"ab\0xyab\0ab\0ab\0", 0x3000, "00003000 T entry").unwrap();
        let mut seg = image.segments[0].clone();
        seg.addr = 0x2000;
        seg.writable = true;
        image.segments.push(seg.clone());
        seg.addr = 0x1000;
        seg.writable = false;
        seg.data.extend(b"zz\0".repeat(super::LiteralSearch::LIMIT + 1));
        seg.data.extend(b"lastzz\0");
        image.segments.push(seg);

        let mut search = super::LiteralSearch::new(&image);
        // A run of distinct misses builds the index.
        for i in 1..=10 {
            assert_eq!(search.find(&[i, i, 0], |_| true), None);
        }
        assert!(!search.ends.is_empty());
        let matches = |search: &mut super::LiteralSearch<'_>, lit: &[u8]| {
            let mut hits = Vec::new();
            assert_eq!(
                search.find(lit, |a| {
                    hits.push(a);
                    false
                }),
                None
            );
            hits
        };
        // An end too early for the full match, identical suffixes, embedded
        // zeroes and overlapping matches, a full bucket, and short literals.
        for lit in [
            b"xyab\0" as &[u8],
            b"ab\0",
            b"ab\0ab\0",
            b"lastzz\0",
            b"b\0",
            b"ab",
            b"\0",
            b"",
        ] {
            let expected = matches(&mut super::LiteralSearch::new(&image), lit);
            assert_eq!(matches(&mut search, lit), expected, "{lit:?}");
        }
        assert_eq!(matches(&mut search, b"ab\0ab\0"), [0x3005, 0x3008, 0x1005, 0x1008]);
        assert_eq!(search.find(b"ab\0", |a| a != 0x3000), Some(0x3005));
        assert!(search.find(b"lastzz\0", |_| true).is_some());
    }

    #[test]
    fn assembly_names_reach_statics_and_functions_once() {
        let prog = crate::c::parse_text(
            "panel.c",
            r#"static int screen, width, unused, discarded;
               static int measure(void) { return width; }
               static int dead(void) { return unused; }
               void draw(void) {
                   __asm__ volatile ("@ screen.1 measure.part.0");
                   __asm__ volatile ("@ screen.1 measure.part.0");
               }"#,
            &Default::default(),
        )
        .unwrap();
        let present = vec![false; prog.funcs.len()];
        let read = super::readable_globals(&prog, &present);
        let only_written = super::write_only_statics(&prog);
        for (i, g) in prog.globals.iter().enumerate() {
            let i = i as u32;
            assert_eq!(read.contains(&i), matches!(&*g.name, "screen" | "width"), "{}", g.name);
            // Even an unreachable function can read a static. Only the
            // one with no reference anywhere qualifies here.
            assert_eq!(only_written.contains(&i), &*g.name == "discarded", "{}", g.name);
        }
    }

    #[test]
    fn local_static_symbol_index_preserves_suffixes_and_owners() {
        let prog = crate::c::parse_text(
            "screen.c",
            "int first(void) { static int page; return page; }
             int second(void) { static int page; return page; }
             int third(void) { static int count; return count; }
             int fourth(void) { static int missing; return missing; }",
            &Default::default(),
        )
        .unwrap();
        let image = crate::image::Image::from_raw(
            &[0; 32],
            0x1000,
            "00001000 4 d second.page.2.llvm.41
             00001004 4 d first.page
             00001008 4 d first.page.menu
             0000100c 4 d count.8.lto_priv.7
             00001010 4 d count
             00001014 4 d missing.llvm.7
             00001018 4 d another.missing.1
             0000101c 4 d missing.2.3",
        )
        .unwrap();
        let bound = super::bind_symbols(&prog, &image);
        let locals: Vec<_> = prog
            .globals
            .iter()
            .zip(bound.globals)
            .filter_map(|(g, addr)| g.is_local_static.then_some(addr))
            .collect();
        assert_eq!(locals, [Some(0x1004), Some(0x1000), Some(0x100c), None]);
    }

    #[test]
    fn declarations_use_the_first_exact_function_or_a_unique_external() {
        use crate::image::{Image, SymKind, Symbol};
        let mut prog = crate::c::parse_text(
            "screen.c",
            "void draw(void); void clear(void); void same(void); void missing(void);
             void refresh(void); void busy(void); void local(void) {}",
            &Default::default(),
        )
        .unwrap();
        // Keep two separate declarations, as for a builtin and a declaration with the
        // same spelling. The later declaration wins the reverse address lookup.
        let draw = prog.funcs.iter().position(|f| &*f.name == "draw").unwrap();
        prog.funcs.push(prog.funcs[draw].clone());
        prog.func_unit.push(0);
        let sym = |name: &str, addr, kind, global| Symbol {
            name: name.into(),
            addr,
            size: 2,
            kind,
            global,
            file: None,
        };
        let image = Image {
            symbols: vec![
                sym("draw", 4, SymKind::Object, true),
                sym("draw.1", 6, SymKind::Func, true),
                sym("draw", 24, SymKind::Func, false),
                sym("draw", 12, SymKind::Func, true),
                sym("same", 24, SymKind::Func, true),
                sym("missing", 8, SymKind::Object, true),
                sym("missing.llvm.42", 10, SymKind::Func, true),
            ],
            externals: [
                (41, "draw".into()),
                (43, "clear".into()),
                (45, "refresh".into()),
                (47, "refresh".into()),
                (48, "busy".into()),
                (49, "busy".into()),
                (51, "local".into()),
            ]
            .into(),
            ..Default::default()
        };
        let env = super::CEnv::new(&prog, &image);
        let fid = |name: &str| prog.funcs.iter().position(|f| &*f.name == name).unwrap();
        let addr = |name: &str| env.func_addr[fid(name)];
        assert_eq!(addr("draw"), Some(24));
        assert_eq!(addr("same"), Some(24));
        assert_eq!(addr("clear"), Some(42));
        assert_eq!(addr("missing"), None);
        assert_eq!(addr("refresh"), None);
        assert_eq!(addr("busy"), None);
        assert_eq!(addr("local"), None);
        let last = prog.funcs.len() - 1;
        assert_eq!(env.func_addr[last], Some(24));
        assert_eq!(env.ext_funcs, [(25, last as u32), (43, fid("clear") as u32)].into());
    }

    #[test]
    fn symbol_index_keeps_exact_names_and_lto_candidates_in_order() {
        use crate::image::{Image, SymKind, Symbol};
        let prog = crate::c::parse_text(
            "screen.c",
            "int width = 1; static int height = 2; int pixel = 3;
             int draw(void) { return width; } static int clear(void) { return height; }",
            &Default::default(),
        )
        .unwrap();
        let sym = |name: &str, addr, kind, global| Symbol {
            name: name.to_string(),
            addr,
            size: 4,
            kind,
            global,
            file: None,
        };
        let image = Image {
            symbols: vec![
                sym("draw.7", 12, SymKind::Func, true),
                sym("draw", 16, SymKind::Func, true),
                sym("clear.llvm.28.3", 20, SymKind::Func, false),
                sym("width.lto_priv.1", 24, SymKind::Object, false),
                sym("width", 32, SymKind::Object, true),
                sym("width", 28, SymKind::Object, true),
                sym("height.llvm.8", 36, SymKind::Object, false),
                sym("pixel.3", 40, SymKind::Object, true),
                sym("pixel", 44, SymKind::Func, true),
            ],
            ..Default::default()
        };
        let bound = super::bind_symbols(&prog, &image);
        let func = |name: &str| bound.funcs[prog.funcs.iter().position(|f| &*f.name == name).unwrap()];
        let object = |name: &str| bound.globals[prog.globals.iter().position(|g| &*g.name == name).unwrap()];
        assert_eq!(func("draw"), Some(16));
        assert_eq!(func("clear"), Some(20));
        assert_eq!(object("width"), Some(32));
        assert_eq!(object("height"), Some(36));
        assert_eq!(object("pixel"), None);
    }

    /// The symbols of a link-time optimised link (issue #260): a `FILE` symbol without a
    /// name records no file, so the symbols after it may be any unit's (not those of a file
    /// that is none of the units, in an image that names other files as the units are); a
    /// static the partitions share is a global symbol under a name made unique, and is the
    /// static before another unit's global of the plain name; and the unit the debug
    /// information records for a symbol without a file is the unit of a static, though not
    /// of a definition with external linkage (whose unit is the one that first declares
    /// it).
    #[test]
    fn symbols_of_lto_partitions_are_candidates_by_their_recorded_unit() {
        use crate::image::{Image, SymKind, Symbol};
        let prog = crate::c::parse_text(
            "src/screen.c",
            "static int height = 2; static int width = 3; static int depth = 4; int shown = 5;
             static int clear(void) { return height + width + depth + shown; }
             int draw(void) { return clear(); }",
            &Default::default(),
        )
        .unwrap();
        let sym = |name: &str, addr, kind, global, file: Option<&str>| Symbol {
            name: name.to_string(),
            addr,
            size: 4,
            kind,
            global,
            file: file.map(str::to_string),
        };
        let image = Image {
            symbols: vec![
                // (A file named as the unit is: the image's files are named as the units are.)
                sym("draw", 16, SymKind::Func, false, Some("screen.c")),
                sym("clear", 20, SymKind::Func, false, Some("")),
                sym("height", 32, SymKind::Object, false, Some("")),
                sym("width", 36, SymKind::Object, true, None),
                sym("width.lto_priv.0", 40, SymKind::Object, true, None),
                sym("depth.lto_priv.0", 44, SymKind::Object, false, Some("")),
                sym("depth.lto_priv.1", 48, SymKind::Object, true, None),
                sym("shown", 52, SymKind::Object, false, Some("")),
            ],
            declared: [(44, "lib/other.c"), (48, "src/screen.c"), (52, "lib/other.c")]
                .into_iter()
                .map(|(addr, unit)| ((addr, false), unit.to_string()))
                .collect(),
            ..Default::default()
        };
        let bound = super::bind_symbols(&prog, &image);
        let func = |name: &str| bound.funcs[prog.funcs.iter().position(|f| &*f.name == name).unwrap()];
        let object = |name: &str| bound.globals[prog.globals.iter().position(|g| &*g.name == name).unwrap()];
        assert_eq!(func("clear"), Some(20));
        assert_eq!(object("height"), Some(32));
        assert_eq!(object("width"), Some(40));
        assert_eq!(object("depth"), Some(48));
        assert_eq!(object("shown"), Some(52));
    }

    #[test]
    fn repeated_read_only_ranges_preserve_gaps() {
        for base in [0, 0xf7f0_0003, 0xffff_ff70] {
            let ranges: Vec<_> = (0..5).map(|i| (base + 32 * i, base + 32 * i + 2)).collect();
            for size in [1, 4, 30, 31, 32, 64] {
                let mut ctx = Ctx::new(Limits::default());
                let addr = ctx.tm.sym("p", 32);
                exclude_read_only(&mut ctx, addr, size, &ranges);
                assert_eq!(ctx.ub.len(), 1);
                let grouped = ctx.ub.pop().unwrap();
                // Compare with a separate check per object for every 32-bit
                // address, including stores straddling either boundary.
                for range in &ranges {
                    exclude_read_only(&mut ctx, addr, size, std::slice::from_ref(range));
                }
                let mut separate = ctx.tm.tru();
                for fact in ctx.ub.drain(..) {
                    separate = ctx.tm.and(separate, fact);
                }
                let same = ctx.tm.eq(grouped, separate);
                assert!(ctx.check(same).is_ok(), "base {base:#x}, size {size}");
            }
        }
    }

    #[test]
    fn repeated_read_only_ranges_stop_at_a_different_object() {
        let mut ctx = Ctx::new(Limits::default());
        let addr = ctx.tm.sym("p", 32);
        let ranges = [(32, 34), (64, 66), (96, 98), (128, 138), (150, 152)];
        exclude_read_only(&mut ctx, addr, 4, &ranges);
        assert_eq!(ctx.ub.len(), 3);
        for p in [29, 64, 95, 137, 149] {
            let at = ctx.tm.konst(32, p);
            let outside = ctx.tm.ne(addr, at);
            assert!(ctx.check(outside).is_ok(), "address {p}");
        }
        for p in [28, 34, 60, 66, 124, 138, 152] {
            let at = ctx.tm.konst(32, p);
            let outside = ctx.tm.ne(addr, at);
            assert!(matches!(ctx.check(outside), Err(Some(_))), "address {p}");
        }
    }

    #[test]
    fn repeated_read_only_ranges_in_initializer() {
        let ranges: Vec<_> = (0..288).map(|i| (0xf7f0_0000 + i * 32, 0xf7f0_0002 + i * 32)).collect();
        let mut ctx = Ctx::new(Limits::default());
        let base = ctx.tm.sym("p", 32);
        for i in 0..64 {
            let addr = ctx.tm.add_const(base, i);
            exclude_read_only(&mut ctx, addr, 1, &ranges);
        }
        assert!(ctx.work() < 2000);
    }
}
