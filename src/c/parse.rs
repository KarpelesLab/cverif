//! C parser and type checker: turns preprocessed tokens into the typed program
//! representation of [`super::ast`].  The front end is deliberately permissive:
//! the source is assumed to be accepted by a real compiler, so diagnostics are
//! limited to what is needed to assign meaning.

use super::ast::*;
use super::exact::{self, Exact, Leaf, Tri, Xq};
use super::lex::{CError, Loc, Res, Tok, Token, err, parse_int};
use std::collections::{HashMap, HashSet};
use std::sync::Arc as Rc; // shared read-only between verification threads

#[derive(Clone, Debug)]
enum Sym {
    /// A typedef name: its type, and what the model does not keep of it (an index into
    /// `Parser::xs`).
    Typedef(TypeId, u32),
    Local(u32),
    Global(u32),
    /// File-scope register variable, scoped to this translation unit.
    Register(Option<u8>, TypeId),
    Func(u32),
    /// An enumeration constant and its type: `int`, or the fixed underlying type of its
    /// enumeration (`enum : T { ... }`, C23 and a GNU extension).
    EnumConst(i64, TypeId),
    /// A variable-length array: the hidden local holding its address, and its type.
    Vla(u32, TypeId),
    /// A GNU C nested function: its index in `Parser::nested` (see [`NestedFn`]).
    Nested(u32),
}

/// One attribute `cleanup(func)` read in the declaration of a variable of a block (see
/// `Parser::gnu_attr`).
#[derive(Clone)]
struct CleanupAttr {
    /// The token of the attribute's name.
    at: usize,
    /// Written `[[gnu::cleanup(func)]]`, not `__attribute__((cleanup(func)))`.
    std: bool,
    func: Rc<str>,
    loc: Loc,
}

/// What the parser holds of the attribute `cleanup` (see `Parser::local_decl`).
#[derive(Default)]
struct Cleanups {
    /// The attribute may be read: the specifiers or a declarator of a declaration in a
    /// block are being parsed, and nothing nested in them (a parameter, a member, a type
    /// name, the specifier of a structure or an enumeration, a statement expression),
    /// where the attribute would not be the declared variable's.
    ok: bool,
    /// Those read so, not yet given to a variable.
    seen: Vec<CleanupAttr>,
    /// The token after the name of the declarator read last.
    name_end: usize,
    /// The variables with a cleanup function declared so far in the block being read:
    /// where in the block's statements the scope of each starts, and the call of its
    /// function (see `scope_cleanups`).
    scope: Vec<(usize, Expr)>,
}

/// A GNU C nested function (a function defined inside a block of another one), read as the
/// statements of its body in the enclosing function: its parameters and locals are locals of
/// the enclosing function, and the names it uses are those in scope where it is defined.
/// Each call is replaced by a statement expression made of those statements (see
/// `Parser::nested_call`).  `None` while its body is being read.
#[derive(Clone)]
struct NestedFn {
    name: Rc<str>,
    ft: Rc<FuncType>,
    params: Vec<u32>,
    body: Stmt,
    /// The statement expressions with control flow inside the body, by the local of their
    /// value (they stand in the body as that local): each call gets copies of its own.
    inner: Vec<(u32, StmtExpr)>,
}

/// The type of an expression that has the value of a bit-field, where its type is asked
/// (see `Parser::field_type`).
enum Asked {
    /// The type the expression has in the model.
    Plain,
    /// The type the bit-field is declared with (clang).
    Declared(TypeId),
    /// The standard type that has the bit-field's width and signedness (GCC, for a width
    /// of 8, 16 or 32 bits).
    Standard(TypeId),
    /// A type of the bit-field's own, which is none that can be named (GCC, for any other
    /// width): its size in bytes.
    Own(u32),
}

#[derive(Default, Clone, Copy)]
struct Spec {
    typedef: bool,
    is_static: bool,
    is_register: bool,
    is_extern: bool,
    is_inline: bool,
    is_const: bool,
    is_volatile: bool,
    is_atomic: bool,
    /// What the model does not keep of the type the specifiers name, qualifiers included
    /// (an index into `Parser::xs`).
    x: u32,
}

/// The declared parameter type still contains array bounds that its adjusted
/// (pointer) type loses. Only a definition evaluates them, on function entry.
struct Param {
    name: Option<Rc<str>>,
    declared: TypeId,
    /// What the model does not keep of the declared type.
    x: Xq,
}

struct Declarator {
    ty: TypeId,
    name: Option<Rc<str>>,
    loc: Loc,
    /// Parameters when the declarator declares a function.
    params: Vec<Param>,
    /// Which parameters are `restrict`-qualified pointers.
    restrict: Vec<bool>,
    /// Which parameters carry `__attribute__((cverif_secret))` (`MARK_SECRET`) or
    /// `__attribute__((cverif_public))` (`MARK_PUBLIC`).
    secret: Vec<u8>,
    is_const: bool,
    /// What the model does not keep of the declared type (see `exact`).
    x: Xq,
}

pub struct Parser<'a> {
    pub prog: &'a mut Program,
    toks: Vec<Token>,
    pos: usize,
    scopes: Vec<HashMap<Rc<str>, Sym>>,
    tags: Vec<HashMap<Rc<str>, TypeId>>,
    /// External-linkage names shared between translation units.
    externs: &'a mut HashMap<Rc<str>, Sym>,
    /// The compiler's built-in functions this unit calls as `__builtin_NAME`, by plain name
    /// (see `builtin_function`).
    builtin_funcs: HashMap<Rc<str>, u32>,
    // Current function state.
    locals: Vec<Local>,
    cur_ret: TypeId,
    cur_fn_name: Rc<str>,
    last_params: Vec<Param>,
    /// Earlier parameters can hide file-scope constants in array bounds.
    param_scope: Vec<Param>,
    /// First token of each variable array bound in a parameter declaration,
    /// keyed by a distinct array type so two rows can have different strides.
    param_bounds: HashMap<TypeId, usize>,
    /// Row type -> hidden local holding its size in bytes in this function.
    row_sizes: HashMap<TypeId, u32>,
    last_param_restrict: Vec<bool>,
    last_param_secret: Vec<u8>,
    /// `cverif_secret` / `cverif_public` (`MARK_SECRET` / `MARK_PUBLIC`) and
    /// `cverif_constant_time` attributes seen in the current declaration (the former per
    /// parameter while a parameter list is parsed, per member in a structure).
    secret_seen: u8,
    ct_seen: bool,
    /// Nesting depth of parameter lists being parsed.
    in_params: u32,
    /// The declarator being parsed may have a variable array bound (a local variable).
    vla_ok: bool,
    /// The variable bound of the declarator just parsed.
    vla_dim: Option<Expr>,
    /// Variable-length arrays: hidden address local -> hidden local holding the size in bytes.
    vla_sizes: HashMap<u32, u32>,
    /// Those in scope.
    vla_live: Vec<u32>,
    /// Number declared so far in the current function.
    vla_total: u32,
    /// The statement about to be parsed is the body of a loop (see `stmt`).
    loop_body: bool,
    /// The statement about to be parsed is a substatement of a selection statement.
    sub_block: bool,
    /// The locals of the current function that are compound literals.
    literal_locals: Vec<u32>,
    /// What the model's types do not keep (`exact`): of the declaration specifiers read
    /// (`Spec::x` and `Sym::Typedef` index it; the first is "not known"),
    xs: Vec<Xq>,
    /// of the type name read last (`type_name`),
    type_x: Xq,
    /// of the expression read last whose type was followed: its first token, the token
    /// after its last, its type in the model (see `exact_of`),
    ex: Option<(usize, usize, TypeId, Xq)>,
    /// and of what the unit declares: the locals of the function being read, the objects
    /// and the functions by their index in the program (`Xq::default()` for one declared
    /// twice with two answers), the members by structure and name.
    local_x: HashMap<u32, Xq>,
    global_x: HashMap<u32, Xq>,
    func_x: HashMap<u32, Xq>,
    field_x: HashMap<(u32, Rc<str>), Xq>,
    /// The locals that hold the value of a statement expression that ends in the value of
    /// a bit-field (see `field_type`).
    field_values: HashSet<u32>,
    last_restrict: bool,
    last_const: bool,
    /// A noreturn attribute or `_Noreturn` was seen that is the declarator's being read in
    /// the current external declaration: among the declaration specifiers (every declarator
    /// of the declaration then has it), before the declarator or after it (that one only).
    /// Not one of a parameter, a member or a type name inside it (`noreturn_applies`): that
    /// is said of another function, a pointer's.
    noreturn_seen: bool,
    /// `cmse_nonsecure_call` seen since the start of the declaration specifiers, not yet
    /// given to a function type (see `type_suffix`).
    nonsecure_seen: bool,
    /// The locals of the function being read that GCC fills and the source does not (see
    /// `Func::auto_filled`).
    auto_filled: Vec<u32>,
    /// Depth of member declarators being read (see `decl_attr_applies`).
    in_fields: u32,
    /// `__attribute__((gnu_inline))` seen in the current declaration.
    gnu_inline_seen: bool,
    /// `__attribute__((weak))` seen in the current external declaration.
    weak_seen: bool,
    /// `weak` or `weakref` seen in the current external declaration: what is declared may be
    /// left undefined, its address null (see `Program::weak_syms`).
    weak_sym_seen: bool,
    /// Reads of `const` objects with a constant initializer fold to their value (see
    /// `fold_const_object`): set while the initializer of a static object is evaluated.
    init_fold: bool,
    /// The compound literals outside functions so far, by the position of their `{`: the
    /// same tokens read again (the parser backs up to try another reading) are the same
    /// object.
    file_literals: HashMap<usize, u32>,
    /// How many compound literals outside functions GCC has numbered so far in this unit:
    /// each one, in the order their initializers end (an inner one before the one holding
    /// it), also those only an operand of `sizeof` and those that initialize an object.
    literal_count: u32,
    /// The function whose body is being parsed.
    cur_fn: u32,
    /// The initializer of a static object of function `cur_fn` is being parsed: `&&label`
    /// is an address constant there (see `SymRef::Label`).
    label_init: bool,
    /// Inline definitions of this unit standing in for an external function: function ->
    /// whether it is the GNU kind (`extern inline`), which a later definition replaces.
    local_inlines: HashMap<u32, bool>,
    /// The type each function is declared with in this unit, which is the type its calls here
    /// are made through.  Another unit may declare it otherwise, and the definition may be of
    /// yet another type (see `CExec::call`).
    decl_ty: HashMap<u32, Rc<FuncType>>,
    /// Likewise the type each object is declared with in this unit: what an access
    /// here reads and writes, whatever the object is defined as elsewhere.
    gdecl_ty: HashMap<u32, TypeId>,
    /// Element type and explicit bound declared at file scope in this
    /// unit, by C identifier. The same linker symbol can have other
    /// declarations in another unit or inside a block.
    file_arrays: HashMap<Rc<str>, (TypeId, u32)>,
    /// Likewise the `naked` and `returns_twice` attributes.
    naked_seen: bool,
    /// Inside a `naked` function made of assembly statements only: the templates so far, or
    /// None once a statement has operands (then the text alone does not say what the code is).
    asm_text: Option<Option<String>>,
    /// Assembly statements of the function being parsed that are compared as blocks.
    asm_blocks: Vec<AsmBlock>,
    /// Functions declared `naked` (the definition need not repeat the attribute), and
    /// whether the function being parsed is one.
    naked_names: std::collections::HashSet<Rc<str>>,
    /// Functions a declaration of this unit says are weak: this unit's definition of them is.
    weak_decl: std::collections::HashSet<u32>,
    cur_naked: bool,
    returns_twice_seen: bool,
    /// `no_stack_protector` was seen in the current external declaration.
    no_ssp_seen: bool,
    /// An `optimize` attribute that names the stack protector was seen in the current
    /// external declaration: what it asks for (see `Program::optimize_ssp`).
    optimize_ssp_seen: Option<Option<bool>>,
    /// An `optimize` attribute that names `no-strict-aliasing` was seen in the current
    /// external declaration (see `Program::optimize_untyped`).
    optimize_untyped_seen: bool,
    /// The last asm label (`asm("name")` after a declarator).
    asm_label: Option<String>,
    /// Local register variables of the current function: local -> register.
    local_regs: HashMap<u32, u8>,
    /// A file-scope register name occurred in this function.
    uses_entry_reg: bool,
    /// The registers the unit's file-scope register variables declared so far name
    /// (`Func::file_regs`).
    file_regs: u8,
    /// The body being parsed is that of a `naked` function: its assembly is not executed but
    /// compared with the binary as text, so it need not have a meaning of its own.
    in_naked: bool,
    /// What the unit's `#pragma pack`s say (see `pack_pragmas`): from which token on the
    /// members of a structure are aligned to at most how many bytes (0: no limit).
    pack_marks: PackMarks,
    /// What `-fpack-struct` among the unit's options makes of its structures.
    pack_struct: PackStruct,
    /// The structures and unions laid out under such a limit (see `UnitDecls::packed`).
    packed_at: Vec<(usize, u32)>,
    /// What the unit's `#pragma GCC optimize`s ask of the stack protector (see
    /// `pack_pragmas`): from which token on GCC builds the functions declared there with
    /// which one.
    optimize_marks: OptimizeMarks,
    /// Largest alignment requested by an `aligned` attribute or `_Alignas` since last reset.
    aligned: u32,
    /// Types of typedefs whose alignment the model does not represent (see `typedef_type`),
    /// with why: a declaration that names the typedef is refused, not the one of the typedef.
    unmodelled_typedefs: HashMap<TypeId, String>,
    /// Parameter types declared between the declarator and the body of an old-style definition.
    knr_types: HashMap<Rc<str>, TypeId>,
    /// The unit was built with `-ftrivial-auto-var-init=zero` or `=pattern`: the byte the
    /// compiler fills automatic variables declared without an initialiser with, and whether
    /// that is the value of every such variable (clang) or only of a variable-length array
    /// (GCC; see `parse_unit_filling`).
    auto_fill: Option<(u8, bool)>,
    /// `__attribute__((uninitialized))` seen since last reset: the variable is not filled.
    uninit_seen: bool,
    /// The attributes `cleanup` of the declaration and of the block being read.
    cleanup: Cleanups,
    /// Attributes `may_alias` read and not yet given to a type: the definition of a
    /// structure or union takes those of its specifier, and a typedef, an object, a member,
    /// a parameter or a type name those of its declaration (see `Parser::take_may_alias`);
    /// what is left when the next declaration starts has no type to go to (see
    /// `Parser::may_alias_left`).
    may_alias_pending: u32,
    /// One of them was written `[[gnu::may_alias]]`: the standard syntax gives an attribute
    /// to another part of the declaration than GNU's does (see `Program::may_alias_of`).
    may_alias_std: bool,
    /// The specifiers parsed last name a character type by its keywords (`char`,
    /// `signed char`, `unsigned char`), not through a typedef: an array of it declared next
    /// is what GCC gives the alias set of a character type (see `Program::typeless`).
    char_spelled: bool,
    /// A declarator made such an array since the last specifiers were parsed.
    made_typeless: bool,
    /// The specifiers parsed last name a typedef of such an array (`typeless_typedefs`).
    spec_typeless: bool,
    /// The typedefs that declare such an array, by name.
    typeless_typedefs: std::collections::HashSet<Rc<str>>,
    /// How many times the type of an expression lost the `may_alias` variant it had: the
    /// compilers keep it on values (`typeof(+x)`, `typeof((T)x)`, `typeof(f())`), where
    /// the model's values have the plain type (see `Parser::typeof_expr`).
    may_alias_lost: u32,
    /// An attribute that lets the linker or other code see an object (`used`, `section`,
    /// `retain`, `alias`, ...) seen in the current declaration (see `Program::pinned`).
    pinned_seen: bool,
    /// `packed` seen since last reset: in a member's declaration, that member is packed.
    member_packed: bool,
    /// `alias` or `weakref` seen in the current external declaration.
    alias_seen: bool,
    /// An attribute saying the function may be entered from code the source does not show
    /// seen in the current external declaration (see `Parser::gnu_attr`).
    entered_seen: bool,
    /// The nested functions of the function being parsed (see [`NestedFn`]).
    nested: Vec<Option<NestedFn>>,
    /// Number of calls of nested functions replaced so far (they name their labels).
    nested_calls: u32,
    /// The external declaration being parsed (its index), and for each name declared at
    /// file scope so far (ordinary names and tags alike), the declaration that did: see
    /// [`UnitDecls`].
    cur_decl: u32,
    declared: Vec<(Rc<str>, u32)>,
    /// Where the body of the function the current external declaration defines starts.
    body_at: Option<usize>,
}

/// The names `toks` (the preprocessed tokens of a function body the front end could not read)
/// mention: every identifier, and every word of every string literal, adjacent literals
/// joined as translation phase 6 joins them (the text of an `asm` may name a symbol, split
/// over several literals), with the part of a word before its first `.` too (`name.0`, a
/// section `.data.name`...: as `write_only_statics` reads the text of an `asm`).  The tokens
/// are those after preprocessing, so a macro cannot hide a name.
fn unread_names(toks: &[Token]) -> Vec<Rc<str>> {
    let mut out: Vec<Rc<str>> = Vec::new();
    let mut text: Vec<u8> = Vec::new();
    let words = |text: &mut Vec<u8>, out: &mut Vec<Rc<str>>| {
        let s = String::from_utf8_lossy(text);
        for w in s.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$' || c == '.')) {
            for part in w.split('.') {
                out.push(part.into());
            }
            out.push(w.into());
        }
        text.clear();
    };
    for t in toks {
        match &t.tok {
            Tok::Str(b) | Tok::U8Str(b) => text.extend_from_slice(b),
            Tok::WStr(b, n) => {
                // (Each code unit's low byte: a name in it, if any, reads as in a narrow one.)
                text.extend(b.chunks(usize::from((*n).max(1))).map(|c| c[0]));
            }
            Tok::UStr(b) => text.extend(b.chunks(4).map(|c| c[0])),
            other => {
                words(&mut text, &mut out);
                if let Tok::Ident(name) = other {
                    out.push(name.clone());
                }
            }
        }
    }
    words(&mut text, &mut out);
    out
}

/// Attributes that make an object visible to the linker or to code the unit does not show
/// (see `Program::pinned`).
const PINNING: &[&str] = &[
    "used",
    "__used__",
    "retain",
    "__retain__",
    "section",
    "__section__",
    "externally_visible",
    "__externally_visible__",
    "alias",
    "__alias__",
    "weakref",
    "__weakref__",
    "noipa",
    "__noipa__",
];

const TYPE_KEYWORDS: &[&str] = &[
    "void",
    "char",
    "short",
    "int",
    "long",
    "float",
    "double",
    "signed",
    "unsigned",
    "_Bool",
    "struct",
    "union",
    "enum",
    "const",
    "volatile",
    "restrict",
    "static",
    "extern",
    "typedef",
    "inline",
    "register",
    "auto",
    "_Noreturn",
    "__attribute__",
    "_Alignas",
    "__builtin_va_list",
    "_Atomic",
    "_Thread_local",
    "typeof",
    "__typeof__",
    "__typeof",
    "typeof_unqual",
];

/// Tag of the structure behind `va_list`.
pub const VA_LIST: &str = "__va_list";

/// Why a question of type identity (`_Generic`, `__builtin_types_compatible_p`) is not
/// answered in a program that reads `long` as `int` (`Program::long_not_told`).
/// Why what depends on the type of a conditional expression of two pointers is not answered
/// where that type is not known (`Program::untold_pointer`).
const UNTOLD: &str = "the type of a conditional expression of two pointers is not known here (pointers to two types, or to `int` or `long` where the two are read as one type: --compiler): convert it to the type meant";

/// What an answer about two types depends on where `exact::compatible` cannot give it.
const EXACT_NOT_KEPT: &str = "whether two types here are compatible depends on what is not followed through this expression or type: a `const` or `restrict` on a pointed-to type, plain `char` (which is neither `signed char` nor `unsigned char`), `long double` (which is not `double`), or which enumerated type a type is";

const LONG_NOT_TOLD: &str = "`int` and `long` are read as one type where the compiler of a unit is not known, and the answer depends on which of the two a type here is: name the compiler (--compiler)";

/// What `secret_seen` and the parameter marks hold: `cverif_secret`, `cverif_public`, and
/// `cverif_public` after a `*` of the declarator (`T *PUBLIC p`: the memory the pointer points
/// to, for an object or a member; for a parameter, `MARK_PUBLIC` means that already).
const MARK_SECRET: u8 = 1;
const MARK_PUBLIC: u8 = 2;
const MARK_PTR_PUBLIC: u8 = 4;

const BUILTINS: &[(&str, TypeId, &[TypeId])] = &[
    // `DECLASSIFY` of `cverif.h` (see `crate::ct`): the value of its operand.
    ("__cverif_declassify", ULLONG, &[ULLONG]),
    ("__builtin_bswap16", USHORT, &[USHORT]),
    ("__builtin_bswap32", UINT, &[UINT]),
    ("__builtin_bswap64", ULLONG, &[ULLONG]),
    ("__builtin_clz", INT, &[UINT]),
    ("__builtin_ctz", INT, &[UINT]),
    ("__builtin_popcount", INT, &[UINT]),
    ("__builtin_clzl", INT, &[UINT]),
    ("__builtin_ctzl", INT, &[UINT]),
    ("__builtin_popcountl", INT, &[UINT]),
    ("__builtin_clzll", INT, &[ULLONG]),
    ("__builtin_ctzll", INT, &[ULLONG]),
    ("__builtin_popcountll", INT, &[ULLONG]),
    ("__builtin_ffs", INT, &[INT]),
    ("__builtin_ffsl", INT, &[INT]),
    ("__builtin_parity", INT, &[UINT]),
    ("__builtin_parityl", INT, &[UINT]),
    ("__builtin_parityll", INT, &[ULLONG]),
    ("__builtin_ffsll", INT, &[LLONG]),
    ("__builtin_clrsb", INT, &[INT]),
    ("__builtin_clrsbl", INT, &[INT]),
    ("__builtin_clrsbll", INT, &[LLONG]),
    ("__builtin_llabs", LLONG, &[LLONG]),
    ("__builtin_imaxabs", LLONG, &[LLONG]),
    ("__builtin_isdigit", INT, &[INT]),
    ("__builtin_isascii", INT, &[INT]),
    ("__builtin_toascii", INT, &[INT]),
    ("__builtin_rotateleft8", UCHAR, &[UCHAR, UCHAR]),
    ("__builtin_rotateleft16", USHORT, &[USHORT, USHORT]),
    ("__builtin_rotateleft32", UINT, &[UINT, UINT]),
    ("__builtin_rotateleft64", ULLONG, &[ULLONG, ULLONG]),
    ("__builtin_rotateright8", UCHAR, &[UCHAR, UCHAR]),
    ("__builtin_rotateright16", USHORT, &[USHORT, USHORT]),
    ("__builtin_rotateright32", UINT, &[UINT, UINT]),
    ("__builtin_rotateright64", ULLONG, &[ULLONG, ULLONG]),
    ("__builtin_labs", INT, &[INT]),
    ("__builtin_abs", INT, &[INT]),
    ("__builtin_fabsf", FLOAT, &[FLOAT]),
    ("__builtin_fabs", DOUBLE, &[DOUBLE]),
    ("__builtin_fabsl", DOUBLE, &[DOUBLE]),
    ("__builtin_sqrtf", FLOAT, &[FLOAT]),
    ("__builtin_sqrt", DOUBLE, &[DOUBLE]),
    ("__builtin_truncf", FLOAT, &[FLOAT]),
    ("__builtin_trunc", DOUBLE, &[DOUBLE]),
    ("__builtin_floorf", FLOAT, &[FLOAT]),
    ("__builtin_floor", DOUBLE, &[DOUBLE]),
    ("__builtin_ceilf", FLOAT, &[FLOAT]),
    ("__builtin_ceil", DOUBLE, &[DOUBLE]),
    ("__builtin_roundf", FLOAT, &[FLOAT]),
    ("__builtin_round", DOUBLE, &[DOUBLE]),
    ("__builtin_rintf", FLOAT, &[FLOAT]),
    ("__builtin_rint", DOUBLE, &[DOUBLE]),
    ("__builtin_nearbyintf", FLOAT, &[FLOAT]),
    ("__builtin_nearbyint", DOUBLE, &[DOUBLE]),
    ("__builtin_fminf", FLOAT, &[FLOAT, FLOAT]),
    ("__builtin_fmin", DOUBLE, &[DOUBLE, DOUBLE]),
    ("__builtin_fmaxf", FLOAT, &[FLOAT, FLOAT]),
    ("__builtin_fmax", DOUBLE, &[DOUBLE, DOUBLE]),
    ("__builtin_fminl", DOUBLE, &[DOUBLE, DOUBLE]),
    ("__builtin_fmaxl", DOUBLE, &[DOUBLE, DOUBLE]),
    ("__builtin_fmaf", FLOAT, &[FLOAT, FLOAT, FLOAT]),
    ("__builtin_fma", DOUBLE, &[DOUBLE, DOUBLE, DOUBLE]),
    ("__builtin_copysignf", FLOAT, &[FLOAT, FLOAT]),
    ("__builtin_copysign", DOUBLE, &[DOUBLE, DOUBLE]),
    // The floating-point classification built-ins (computed in `c::exec`): the `f` ones
    // take a float, the others a double (GCC's `__builtin_isinff`, `__builtin_isnanf` and
    // `__builtin_signbitf` exist; the other `f` names are this front end's own, for the
    // type-generic built-ins applied to a float).
    ("__builtin_signbitf", INT, &[FLOAT]),
    ("__builtin_signbit", INT, &[DOUBLE]),
    ("__builtin_isinf_signf", INT, &[FLOAT]),
    ("__builtin_isinf_sign", INT, &[DOUBLE]),
    ("__builtin_isinff", INT, &[FLOAT]),
    ("__builtin_isinf", INT, &[DOUBLE]),
    ("__builtin_isnanf", INT, &[FLOAT]),
    ("__builtin_isnan", INT, &[DOUBLE]),
    ("__builtin_isfinitef", INT, &[FLOAT]),
    ("__builtin_isfinite", INT, &[DOUBLE]),
    ("__builtin_unreachable", VOID, &[]),
    ("__sync_synchronize", VOID, &[]),
    ("__atomic_thread_fence", VOID, &[INT]),
    ("__atomic_signal_fence", VOID, &[INT]),
    ("__cverif_fence", VOID, &[INT, INT]),
    ("__builtin_trap", VOID, &[]),
];

/// Is `name` one of the compiler's operations of `BUILTINS`: no function of the program or
/// of a library, but something the compiler computes or emits itself, with the meaning its
/// documentation gives (a byte swap, a bit count, a floating-point operation, a barrier, a
/// trap)?
pub(crate) fn compiler_operation(name: &str) -> bool {
    BUILTINS.iter().any(|b| b.0 == name)
}

/// What an atomic built-in does, as C text: the number of arguments and the text, in which
/// `__cv_argN` stands for argument N (put in parentheses).
///
/// The view is the single-threaded one: a read-modify-write is the read and the write of the
/// object, which are accesses to it as a volatile object (the compilers neither merge, drop
/// nor move atomic accesses, and a load-exclusive / store-exclusive pair is one read and one
/// write), and the barriers the memory order asks for are `__cverif_fence(kind, order)` (see
/// `c::exec`): kind 0 before the access for the release side, 1 after it for the acquire
/// side, 2 after a sequentially consistent store, 3 before the write of a compare-and-exchange,
/// which a compiler may put before the read instead.  Those are the `dmb`s of the code for
/// ARMv6-M and ARMv7-M; on ARMv8-M, kind 4 right after the read is the acquire side of the
/// load (LDA, LDAEX), 5 right before the write the release side of the store (STL, STLEX),
/// and 6 the `dmb` GCC puts after a `__sync` read-modify-write.  A barrier GCC or clang puts where the order does not
/// require one (GCC's before a sequentially consistent load) is not asked for: the binary may
/// have more barriers than the source asks for, never fewer.
fn atomic_text(name: &str) -> Option<(usize, String)> {
    const P: &str = "typeof_unqual(*(__cv_arg0)) *__cv_p = (void *)(__cv_arg0);";
    const T: &str = "typeof_unqual(*__cv_p)";
    const OBJ: &str = "(*(volatile typeof_unqual(*__cv_p) *)__cv_p)";
    let op = |o: &str| -> Option<&'static str> {
        Some(match o {
            "add" => "+",
            "sub" => "-",
            "and" => "&",
            "or" => "|",
            "xor" => "^",
            "nand" => "nand",
            _ => return None,
        })
    };
    // `old OP v`, computed without overflow, in the type of the object (a pointer as an
    // address: GCC does not scale the operand).
    let apply = |o: &str| -> String {
        let (a, b) = ("(unsigned long long)__cv_o", "(unsigned long long)__cv_v");
        let e = if o == "nand" {
            format!("~({a} & {b})")
        } else {
            format!("{a} {o} {b}")
        };
        format!("({T})({e})")
    };
    // (`sync`: a `__sync` built-in, for which GCC's code for ARMv8-M has a plain
    // load-exclusive and a `dmb` after the store-release.)
    let rmw = |o: &str, mo: &str, new: bool, sync: bool| -> String {
        format!(
            "({{ {P} {T} __cv_v = (__cv_arg1); __cverif_fence(0, {mo}); {T} __cv_o = {OBJ}; {} {T} __cv_n = {}; __cverif_fence(5, {mo}); {OBJ} = __cv_n; __cverif_fence(1, {mo}); {} {}; }})",
            if sync {
                String::new()
            } else {
                format!("__cverif_fence(4, {mo});")
            },
            apply(o),
            if sync { "__cverif_fence(6, 5);" } else { "" },
            if new { "__cv_n" } else { "__cv_o" }
        )
    };
    let load = |ret: Option<&str>, mo: &str| -> String {
        match ret {
            None => {
                format!("({{ {P} {T} __cv_v = {OBJ}; __cverif_fence(1, {mo}); __cverif_fence(4, {mo}); __cv_v; }})")
            }
            Some(r) => format!(
                "({{ {P} {T} *__cv_r = ({r}); *__cv_r = {OBJ}; __cverif_fence(1, {mo}); __cverif_fence(4, {mo}); (void)0; }})"
            ),
        }
    };
    let store = |v: &str, mo: &str| -> String {
        format!(
            "({{ {P} {T} __cv_v = {v}; __cverif_fence(0, {mo}); __cverif_fence(5, {mo}); {OBJ} = __cv_v; __cverif_fence(2, {mo}); (void)0; }})"
        )
    };
    let exchange = |v: &str, ret: Option<&str>, mo: &str, sync: bool| -> String {
        let tail = match ret {
            None => "__cv_o".to_string(),
            Some(r) => format!("*({r}) = __cv_o, (void)0"),
        };
        format!(
            "({{ {P} {T} __cv_v = {v}; __cverif_fence(0, {mo}); {T} __cv_o = {OBJ}; {} __cverif_fence(5, {mo}); {OBJ} = __cv_v; __cverif_fence(1, {mo}); {} {tail}; }})",
            if sync {
                String::new()
            } else {
                format!("__cverif_fence(4, {mo});")
            },
            if sync { "__cverif_fence(6, 5);" } else { "" },
        )
    };
    // The expected value is read before the object (GCC and clang both do).  The release
    // barrier is asked for where the exchange is made (clang makes it there, GCC before
    // the read: see `FLEXIBLE_FENCE`), the acquire one after the comparison for the order of
    // its outcome, and the expected value is written back after that.
    // On ARMv8-M the load is an acquire one where the order on success asks for that, and
    // GCC's code has nothing else for the order on failure: where only that one asks for
    // it, the acquire is asked for all the same (the binary may then differ: never wrongly
    // the same).
    let cmpxchg = |e: &str, d: &str, extra: &str, s: &str, f: &str| -> String {
        format!(
            "({{ {P} {T} *__cv_e = ({e}); {T} __cv_d = {d}; {extra} {T} __cv_ev = *__cv_e; {T} __cv_o = {OBJ}; __cverif_fence(4, ({s}) == 0 || ({s}) == 3 ? ({f}) : ({s})); _Bool __cv_ok = __cv_o == __cv_ev; (void)(__cv_ok ? (void)(__cverif_fence(3, {s}), __cverif_fence(5, {s}), {OBJ} = __cv_d) : (void)0); (void)(__cv_ok ? __cverif_fence(1, {s}) : __cverif_fence(1, {f})); (void)(__cv_ok ? (void)0 : (void)(*__cv_e = __cv_o)); __cv_ok; }})"
        )
    };
    let sync_cas = |val: bool| -> String {
        format!(
            "({{ {P} {T} __cv_ev = (__cv_arg1); {T} __cv_d = (__cv_arg2); {T} __cv_o = {OBJ}; (void)(__cv_o == __cv_ev ? (void)(__cverif_fence(3, 5), __cverif_fence(5, 5), {OBJ} = __cv_d) : (void)0); __cverif_fence(1, 5); __cverif_fence(6, 5); {}; }})",
            if val { "__cv_o" } else { "(_Bool)(__cv_o == __cv_ev)" }
        )
    };
    if let Some(rest) = name.strip_prefix("__c11_atomic_") {
        return Some(match rest {
            // (Not an atomic access: a store through the unqualified type.)
            "init" => (
                2,
                "({ *(typeof_unqual(*(__cv_arg0)) *)(__cv_arg0) = (__cv_arg1); (void)0; })".to_string(),
            ),
            "load" => (2, load(None, "__cv_arg1")),
            "store" => (3, store("(__cv_arg1)", "__cv_arg2")),
            "exchange" => (3, exchange("(__cv_arg1)", None, "__cv_arg2", false)),
            "compare_exchange_strong" | "compare_exchange_weak" => {
                (5, cmpxchg("__cv_arg1", "(__cv_arg2)", "", "__cv_arg3", "__cv_arg4"))
            }
            _ => {
                let o = op(rest.strip_prefix("fetch_")?)?;
                (3, rmw(o, "__cv_arg2", false, false))
            }
        });
    }
    if let Some(rest) = name.strip_prefix("__atomic_") {
        return Some(match rest {
            "load_n" => (2, load(None, "__cv_arg1")),
            "load" => (3, load(Some("__cv_arg1"), "__cv_arg2")),
            "store_n" => (3, store("(__cv_arg1)", "__cv_arg2")),
            "store" => (3, store("*(__cv_arg1)", "__cv_arg2")),
            "exchange_n" => (3, exchange("(__cv_arg1)", None, "__cv_arg2", false)),
            "exchange" => (4, exchange("*(__cv_arg1)", Some("__cv_arg2"), "__cv_arg3", false)),
            "compare_exchange_n" => (6, cmpxchg("__cv_arg1", "(__cv_arg2)", "(void)(__cv_arg3);", "__cv_arg4", "__cv_arg5")),
            "compare_exchange" => (6, cmpxchg("__cv_arg1", "*(__cv_arg2)", "(void)(__cv_arg3);", "__cv_arg4", "__cv_arg5")),
            "test_and_set" => (
                2,
                "({ volatile _Bool *__cv_p = (volatile _Bool *)(__cv_arg0); __cverif_fence(0, __cv_arg1); _Bool __cv_o = *__cv_p; __cverif_fence(4, __cv_arg1); __cverif_fence(5, __cv_arg1); *__cv_p = 1; __cverif_fence(1, __cv_arg1); __cv_o; })".to_string(),
            ),
            "clear" => (
                2,
                "({ volatile _Bool *__cv_p = (volatile _Bool *)(__cv_arg0); __cverif_fence(0, __cv_arg1); __cverif_fence(5, __cv_arg1); *__cv_p = 0; __cverif_fence(2, __cv_arg1); (void)0; })".to_string(),
            ),
            _ => match rest.strip_prefix("fetch_") {
                Some(o) => (3, rmw(op(o)?, "__cv_arg2", false, false)),
                None => (3, rmw(op(rest.strip_suffix("_fetch")?)?, "__cv_arg2", true, false)),
            },
        });
    }
    let rest = name.strip_prefix("__sync_")?;
    Some(match rest {
        "val_compare_and_swap" => (3, sync_cas(true)),
        "bool_compare_and_swap" => (3, sync_cas(false)),
        // An acquire barrier, and a release one.
        "lock_test_and_set" => (2, exchange("(__cv_arg1)", None, "2", true)),
        "lock_release" => (1, store("0", "3")),
        _ => match rest.strip_prefix("fetch_and_") {
            Some(o) => (2, rmw(op(o)?, "5", false, true)),
            None => (2, rmw(op(rest.strip_suffix("_and_fetch")?)?, "5", true, true)),
        },
    })
}

/// The plain function behind `__builtin___NAME_chk` and the positions of the arguments the
/// fortified variant adds (a flag and the size of the destination object).
fn fortified(name: &str) -> Option<(&'static str, std::ops::Range<usize>)> {
    let plain = name.strip_prefix("__builtin___")?.strip_suffix("_chk")?;
    const LAST: [(&str, usize); 10] = [
        ("memcpy", 3),
        ("memmove", 3),
        ("mempcpy", 3),
        ("memset", 3),
        ("strcpy", 2),
        ("stpcpy", 2),
        ("strcat", 2),
        ("strncpy", 3),
        ("stpncpy", 3),
        ("strncat", 3),
    ];
    const PRINTF: [(&str, usize); 4] = [("sprintf", 1), ("vsprintf", 1), ("snprintf", 2), ("vsnprintf", 2)];
    if let Some(&(p, at)) = LAST.iter().find(|p| p.0 == plain) {
        return Some((p, at..at + 1));
    }
    PRINTF.iter().find(|p| p.0 == plain).map(|&(p, at)| (p, at..at + 2))
}

struct RustObject {
    unit: usize,
    id: u32,
    ty: TypeId,
    immutable: bool,
    storage: bool,
}

#[derive(Default)]
pub struct Externs {
    symbols: HashMap<Rc<str>, Sym>,
    rust_objects: Vec<RustObject>,
}

impl Externs {
    /// A C definition can precede or follow the Rust declaration. Keep the
    /// declared type until the definition that owns the storage is known.
    pub(crate) fn rust_import(&mut self, prog: &mut Program, g: Global, storage: bool) -> Result<u32, String> {
        let ty = g.ty;
        let immutable = g.is_const;
        let id = match self.symbols.get(&g.name) {
            Some(Sym::Global(id)) if storage => *id,
            _ => self.object(prog, g)?,
        };
        self.rust_objects.push(RustObject {
            unit: prog.units.len(),
            id,
            ty,
            immutable,
            storage,
        });
        Ok(id)
    }

    pub(super) fn check_rust_imports(&self, p: &mut Program) -> Result<(), (usize, String)> {
        for view in &self.rust_objects {
            let g = &p.globals[view.id as usize];
            if g.is_const == view.immutable && !g.is_volatile {
                if g.ty == view.ty {
                    continue;
                }
                // A bindgen storage wrapper describes only the extent and
                // alignment of an immutable C object, never its fields.
                if view.storage
                    && view.immutable
                    && g.defined
                    && !p.is_atomic(g.ty)
                    && !p.is_volatile(g.ty)
                    && let Type::Record(record) = *p.ty(g.ty)
                    && let r = &p.records[record as usize]
                    && r.complete
                    && !r.is_union
                    && !r.vector
                    && r.size != 0
                    && p.size_of(view.ty) == Some(r.size)
                    && p.align_of(view.ty) == p.align_of(g.ty)
                    && g.init.as_ref().is_none_or(|i| i.bytes.len() == r.size as usize)
                {
                    p.rust_opaque_storage.insert(view.ty);
                    continue;
                }
            }
            return Err((view.unit, format!("incompatible declarations of {}", g.name)));
        }
        Ok(())
    }

    /// Share an exported static with C declarations of the same symbol.
    pub(crate) fn object(&mut self, prog: &mut Program, g: Global) -> Result<u32, String> {
        match self.symbols.get(&g.name) {
            Some(Sym::Global(id)) => {
                let prev = &mut prog.globals[*id as usize];
                if prev.ty != g.ty || prev.is_const != g.is_const || prev.is_volatile != g.is_volatile {
                    return Err(format!("incompatible declarations of {}", g.name));
                }
                if g.defined {
                    if prev.defined {
                        return Err(format!("multiple definitions of {}", g.name));
                    }
                    *prev = g;
                }
                Ok(*id)
            }
            Some(_) => Err(format!("multiple definitions of {}", g.name)),
            None => {
                let id = prog.globals.len() as u32;
                self.symbols.insert(g.name.clone(), Sym::Global(id));
                prog.globals.push(g);
                Ok(id)
            }
        }
    }

    /// Link a function from another front end with the C declarations already read.
    pub(crate) fn function(&mut self, prog: &mut Program, f: Func) -> Result<u32, String> {
        match self.symbols.get(&f.name) {
            Some(Sym::Func(id)) if f.body.is_none() => {
                check_declared_return(prog, *id, f.ty.ret, f.loc);
                Ok(*id)
            }
            Some(Sym::Func(id)) if prog.funcs[*id as usize].body.is_none() => {
                prog.funcs[*id as usize] = f;
                Ok(*id)
            }
            Some(_) => Err(format!("multiple definitions of {}", f.name)),
            None => {
                let id = prog.funcs.len() as u32;
                self.symbols.insert(f.name.clone(), Sym::Func(id));
                prog.funcs.push(f);
                Ok(id)
            }
        }
    }
}

/// Without a definition, no declaration has precedence over the others.
/// Keep the conflict on the symbol so only callers that reach it are
/// unsupported, whichever unit we read first (#173). A later definition
/// supplies its own ABI, checked at each call by `CExec::through_abi`.
fn check_declared_return(p: &mut Program, id: u32, ret: TypeId, loc: Loc) {
    let f = &p.funcs[id as usize];
    let old = f.ty.ret;
    if f.is_static || f.body.is_some() || f.return_conflict.is_some() || old == ret {
        return;
    }
    // Struct tags in different units can denote the same type. Integer
    // results also have to agree on their extension and boolean range.
    if p.may_be_compatible_strict(old, ret, 0)
        && p.is_signed(old) == p.is_signed(ret)
        && (p.unqual(old) == BOOL) == (p.unqual(ret) == BOOL)
    {
        return;
    }
    let describe = |ty, at: Loc| {
        let file = p.files.get(at.file as usize).map_or("?", String::as_str);
        format!("{file}:{} returns {}", at.line, p.type_name(ty))
    };
    let mut declarations = [describe(old, f.loc), describe(ret, loc)];
    declarations.sort();
    p.funcs[id as usize].return_conflict = Some(format!(
        "conflicting return types for {} ({} and {})",
        f.name, declarations[0], declarations[1]
    ));
}

pub fn parse_unit(prog: &mut Program, externs: &mut Externs, mut toks: Vec<Token>) -> Result<(), CError> {
    // Preprocessing supplies the end marker, but lex::tokenize alone
    // does not. Lookahead repeats the last token, so a final semicolon
    // without that marker would be read as empty declarations forever.
    super::lex::end_unit(&mut toks);
    parse_unit_filling(prog, externs, toks, None)
}

/// [`parse_unit`] for a unit built with `-ftrivial-auto-var-init=zero` or `=pattern`, which
/// fills each automatic variable declared without an initialiser with the byte of
/// `auto_fill`, where it is declared.
///
/// With clang (`auto_fill.1`) that is the variable's value: clang stores the bytes as an
/// initialiser would, and optimises with them (see `Parser::auto_init`).  GCC does not: its
/// manual says it still optimises "as if the variable were uninitialized", and it does (a
/// variable stored on one branch only is given the stored value on both; one declared in a
/// loop body keeps the previous iteration's value, the fill hoisted out of the loop).  The
/// value of such a variable stays indeterminate then, and the binary's fill is one of the
/// values it may have; only a variable-length array has its fill in the source, because GCC
/// makes it a call to `memset`, which the source must have to compare the binary's with
/// (see `Parser::vla_fill`).
pub(crate) fn parse_unit_filling(
    prog: &mut Program,
    externs: &mut Externs,
    toks: Vec<Token>,
    auto_fill: Option<(u8, bool)>,
) -> Result<(), CError> {
    parse_unit_decls(prog, externs, toks, auto_fill).map(|_| ())
}

/// [`parse_unit_filling`], with the unit's external declarations.
pub(crate) fn parse_unit_decls(
    prog: &mut Program,
    externs: &mut Externs,
    toks: Vec<Token>,
    auto_fill: Option<(u8, bool)>,
) -> Result<UnitDecls, CError> {
    // A preprocessing token that is no C token and survived preprocessing: the compiler
    // rejects the unit, so no binary was built from it as read here.
    if let Some(t) = toks.iter().find(|t| matches!(t.tok, Tok::Other(_))) {
        return Err(CError {
            loc: t.loc,
            msg: format!("stray '{}' in program", t.text()),
        });
    }
    let toks = weak_pragmas(prog, toks);
    let pack_struct = prog.pack_struct;
    let (toks, pack_marks, optimize_marks) = pack_pragmas(toks, pack_struct)?;
    let mut p = Parser {
        prog,
        toks,
        pack_marks,
        pack_struct,
        optimize_marks,
        packed_at: Vec::new(),
        pos: 0,
        scopes: vec![HashMap::new()],
        tags: vec![HashMap::new()],
        externs: &mut externs.symbols,
        builtin_funcs: HashMap::new(),
        locals: Vec::new(),
        cur_ret: VOID,
        cur_fn_name: "".into(),
        last_params: Vec::new(),
        param_scope: Vec::new(),
        param_bounds: HashMap::new(),
        row_sizes: HashMap::new(),
        last_param_restrict: Vec::new(),
        last_param_secret: Vec::new(),
        secret_seen: 0,
        ct_seen: false,
        in_params: 0,
        vla_ok: false,
        vla_dim: None,
        vla_sizes: HashMap::new(),
        vla_live: Vec::new(),
        vla_total: 0,
        loop_body: false,
        sub_block: false,
        literal_locals: Vec::new(),
        xs: vec![Xq::default()],
        type_x: Xq::default(),
        ex: None,
        local_x: HashMap::new(),
        global_x: HashMap::new(),
        func_x: HashMap::new(),
        field_x: HashMap::new(),
        field_values: HashSet::new(),
        last_restrict: false,
        last_const: false,
        noreturn_seen: false,
        nonsecure_seen: false,
        auto_filled: Vec::new(),
        in_fields: 0,
        gnu_inline_seen: false,
        weak_seen: false,
        weak_sym_seen: false,
        init_fold: false,
        file_literals: HashMap::new(),
        literal_count: 0,
        cur_fn: 0,
        label_init: false,
        local_inlines: HashMap::new(),
        decl_ty: HashMap::new(),
        gdecl_ty: HashMap::new(),
        file_arrays: HashMap::new(),
        naked_seen: false,
        asm_text: None,
        asm_blocks: Vec::new(),
        naked_names: Default::default(),
        weak_decl: Default::default(),
        cur_naked: false,
        returns_twice_seen: false,
        no_ssp_seen: false,
        optimize_ssp_seen: None,
        optimize_untyped_seen: false,
        asm_label: None,
        local_regs: HashMap::new(),
        uses_entry_reg: false,
        file_regs: 0,
        in_naked: false,
        aligned: 0,
        unmodelled_typedefs: HashMap::new(),
        knr_types: HashMap::new(),
        auto_fill,
        uninit_seen: false,
        cleanup: Cleanups::default(),
        may_alias_pending: 0,
        may_alias_std: false,
        char_spelled: false,
        made_typeless: false,
        spec_typeless: false,
        typeless_typedefs: std::collections::HashSet::new(),
        may_alias_lost: 0,
        pinned_seen: false,
        member_packed: false,
        alias_seen: false,
        entered_seen: false,
        nested: Vec::new(),
        nested_calls: 0,
        cur_decl: 0,
        declared: Vec::new(),
        body_at: None,
    };
    let mut spans = Vec::new();
    let mut bodies = Vec::new();
    while !matches!(p.tok().tok, Tok::Eof) {
        p.cur_decl = spans.len() as u32;
        let start = p.pos;
        p.body_at = None;
        p.external_decl()?;
        spans.push((start, p.pos.max(start)));
        bodies.push(p.body_at.filter(|&b| b >= start && b <= p.pos));
    }
    p.may_alias_left();
    Ok(UnitDecls {
        spans,
        bodies,
        declares: std::mem::take(&mut p.declared),
        packed: std::mem::take(&mut p.packed_at),
        optimized: std::mem::take(&mut p.optimize_marks),
        toks: std::mem::take(&mut p.toks),
    })
}

/// From which token on (an index) the members of a structure are aligned to at most how
/// many bytes (0: no limit), in the order of the tokens.
type PackMarks = Vec<(usize, u32)>;

/// How `-fpack-struct` or `-fpack-struct=N` among a unit's options makes its compiler lay
/// out the structures and unions of the unit (measured, GCC 16.2 and clang 22 for ARM).
/// The two differ, so the option is read only of a unit whose compiler is known (see
/// `c::pack_struct`).
///
/// - clang, with N (`-fpack-struct` alone is `-fpack-struct=1`): as under `#pragma pack(N)`
///   from the first line on, and wherever a pragma would lift the limit (`()`, `(0)`,
///   `(push, 0)`, a `pop` back to the start) the limit is N again.
/// - GCC, with N: likewise, but `(0)` and `(push, 0)` do lift the limit; and a zero-width
///   bit-field, which `#pragma pack` leaves alone, is aligned to at most N bytes, whatever
///   pragma is in force.
/// - GCC, `-fpack-struct` alone: every structure and union is laid out as if it were
///   declared `packed`, and `#pragma pack` is dropped (with a warning).  Enumerations are
///   not changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PackStruct {
    #[default]
    No,
    Clang(u32),
    Gcc(u32),
    GccAll,
}

impl PackStruct {
    /// The limit in force where no pragma sets one.
    fn base(self) -> u32 {
        match self {
            PackStruct::Clang(n) | PackStruct::Gcc(n) => n,
            PackStruct::No | PackStruct::GccAll => 0,
        }
    }
}

/// From which token on (an index) GCC builds the functions declared there with which stack
/// protector, where a `#pragma GCC optimize` decides it: None the one of the unit's options,
/// `Some(Some(false))` none, `Some(Some(true))` one, `Some(None)` not known.  And whether
/// without strict aliasing, where one names `no-strict-aliasing`
/// (`Program::optimize_untyped`).
type OptimizeMarks = Vec<(usize, Option<Option<bool>>, bool)>;

/// The unit's tokens without its `#pragma weak`s (the tokens the preprocessor made of them,
/// `lex::PRAGMA_WEAK`), whose names are noted in the program (`Program::weak_pragma`): the
/// address of a symbol one of them names may be null.
///
/// The pragmas come with the tokens so that every way to the parser has them, and the
/// program says that its weak symbols were read (`Program::weak_read`): a program this was
/// not done for says of no symbol that it is not weak (`Program::may_be_weak`).
fn weak_pragmas(prog: &mut Program, mut toks: Vec<Token>) -> Vec<Token> {
    let names = |t: &Token| match &t.tok {
        Tok::Ident(s) => s.strip_prefix(super::lex::PRAGMA_WEAK).map(str::to_string),
        _ => None,
    };
    if toks.iter().any(|t| names(t).is_some()) {
        toks.retain(|t| {
            let Some(names) = names(t) else { return true };
            names.split(' ').for_each(|n| prog.weak_pragma(n));
            false
        });
    }
    prog.weak_read = true;
    toks
}

/// The unit's tokens without its `#pragma pack`s (the tokens the preprocessor made of them,
/// see `lex::Preprocessor::pragma_pack`), and what they say: from which token on (an index
/// of the tokens left) the members of a structure are aligned to at most how many bytes (0:
/// no limit).  The pragmas are obeyed here, in the order of the text, and not as the parser
/// meets them: what one says does not depend on how the parser reads the tokens around it.
///
/// Likewise the pragmas that change the stack protector GCC builds the functions declared
/// after them with (`lex::Preprocessor::options_pragma`).  As GCC does (measured, GCC 13,
/// 14, 15 and 16.2.1): `#pragma GCC optimize` that names the protector sets it;
/// `push_options` saves what is in force and `pop_options` goes back to the last one saved;
/// `reset_options` goes back to the unit's options.  A `pop_options` with nothing saved is
/// dropped with a warning: where an `optimize` is in force then, what follows is taken as
/// not known.  And those that turn strict aliasing off or on by name, in the same way
/// (measured, GCC 16.2.1: `no-strict-aliasing` holds up to the `pop_options` or
/// `reset_options` that ends it, or a later `optimize("strict-aliasing")`; a
/// `pop_options` with nothing saved leaves it in force).
///
/// As GCC and clang do (measured, GCC 16.2 and clang 22 for ARM): `(N)` sets the limit and
/// `()` or `(0)` lifts it; `(push)` saves the limit in force, with a name where it gives
/// one, and `(push, N)` then sets N; `(pop)` goes back to the last one saved, and does
/// nothing where none is; `(pop, id)` goes back to the one saved by the last `push` of that
/// name, dropping those saved since.  Where no `push` has the name the two differ (GCC pops
/// one, clang none): refused.
fn pack_pragmas(toks: Vec<Token>, by_option: PackStruct) -> Result<(Vec<Token>, PackMarks, OptimizeMarks), CError> {
    let pragma = |t: &Token| match &t.tok {
        Tok::Ident(s) => s.strip_prefix(super::lex::PRAGMA_PACK).map(str::to_string),
        _ => None,
    };
    let options = |t: &Token| match &t.tok {
        Tok::Ident(s) => s.strip_prefix(super::lex::PRAGMA_OPTIMIZE).map(str::to_string),
        _ => None,
    };
    if !toks.iter().any(|t| pragma(t).is_some() || options(t).is_some()) {
        return Ok((toks, Vec::new(), Vec::new()));
    }
    let mut out = Vec::with_capacity(toks.len());
    let mut marks = Vec::new();
    // (`-fpack-struct=N`: the limit where no pragma sets one, and with clang where one
    // sets none.)
    let base = by_option.base();
    let lifted = if matches!(by_option, PackStruct::Clang(_)) {
        base
    } else {
        0
    };
    let mut limit = base;
    let mut saved: Vec<(Option<String>, u32)> = Vec::new();
    let mut optimize_marks: OptimizeMarks = Vec::new();
    let mut protector: Option<Option<bool>> = None;
    let mut untyped = false;
    let mut protectors: Vec<(Option<Option<bool>>, bool)> = Vec::new();
    for t in toks {
        if let Some(what) = options(&t) {
            // (What it does to the protector, then to strict aliasing: see
            // `lex::options_pragma`.)
            let (what, aliasing) = what.split_once(' ').unwrap_or((&what, ""));
            match what {
                "push" => protectors.push((protector, untyped)),
                "pop" => match protectors.pop() {
                    Some(p) => (protector, untyped) = p,
                    None => protector = protector.map(|_| None),
                },
                "reset" => (protector, untyped) = (None, false),
                "keep" => {}
                "off" => protector = Some(Some(false)),
                "on" => protector = Some(Some(true)),
                _ => protector = Some(None),
            }
            match aliasing {
                "untyped" => untyped = true,
                "typed" => untyped = false,
                _ => {}
            }
            if optimize_marks.last().map_or((None, false), |m| (m.1, m.2)) != (protector, untyped) {
                optimize_marks.push((out.len(), protector, untyped));
            }
            continue;
        }
        let Some(text) = pragma(&t) else {
            out.push(t);
            continue;
        };
        let words: Vec<&str> = text.split(' ').collect();
        let name = |w: &str| (w != "-").then(|| w.to_string());
        let number = |w: &str| w.parse::<u32>().ok().map(|n| if n == 0 { lifted } else { n });
        match words[..] {
            ["set", n] => limit = number(n).unwrap_or(base),
            ["push", id, n] => {
                saved.push((name(id), limit));
                limit = number(n).unwrap_or(limit);
            }
            ["pop", "-"] => limit = saved.pop().map_or(limit, |s| s.1),
            ["pop", id] => {
                let Some(k) = saved.iter().rposition(|s| s.0.as_deref() == Some(id)) else {
                    return Err(CError {
                        loc: t.loc,
                        msg: format!(
                            "#pragma pack(pop, {id}) without a #pragma pack(push, {id}): GCC and clang differ on it (not modelled)"
                        ),
                    });
                };
                limit = saved[k].1;
                saved.truncate(k);
            }
            _ => {
                return Err(CError {
                    loc: t.loc,
                    msg: format!("stray '{}' in program", t.text()),
                });
            }
        }
        marks.push((out.len(), limit));
    }
    // (GCC drops the pragmas under `-fpack-struct`.)
    if by_option == PackStruct::GccAll {
        marks.clear();
    }
    Ok((out, marks, optimize_marks))
}

/// The external declarations of one unit as parsed, for its readings under the answers
/// only the compiler knows (see `c::readings`).
#[derive(Clone, Debug, Default)]
pub(crate) struct UnitDecls {
    /// The tokens of each external declaration (a range of the unit's tokens).
    pub spans: Vec<(usize, usize)>,
    /// For each, where the body of the function it defines starts (its `{`), if it defines
    /// one.
    pub bodies: Vec<Option<usize>>,
    /// For each name a declaration declares at file scope (an ordinary name or a tag), the
    /// declaration (an index of `spans`).
    pub declares: Vec<(Rc<str>, u32)>,
    /// The structures and unions defined under a `#pragma pack`: the token that opens each
    /// one's members (its `{`, an index of `toks`), and the limit in force there.  The
    /// tokens of the declaration do not say it.
    pub packed: Vec<(usize, u32)>,
    /// Where a `#pragma GCC optimize` decides the stack protector GCC builds the functions
    /// declared there with: from which token on (an index of `toks`), which (see
    /// `OptimizeMarks`).  The tokens of the declarations do not say it.
    pub optimized: Vec<(usize, Option<Option<bool>>, bool)>,
    /// The unit's tokens as the parser left them (it rewrites some: `spans` index these),
    /// without its `#pragma pack`s.
    pub toks: Vec<Token>,
}

/// What is said where the source nests deeper than the stack of the thread that reads it
/// holds (see `Parser::nested`).
pub(crate) const NESTED_TOO_DEEP: &str = "nested too deeply here for the stack of the thread that reads the source \
     (expressions, statements, declarators, initializers or types, one inside the other); a larger stack may do, \
     which RUST_MIN_STACK sets in bytes";

impl<'a> Parser<'a> {
    // ----- token helpers ------------------------------------------------

    fn tok(&self) -> &Token {
        &self.toks[self.pos.min(self.toks.len() - 1)]
    }

    fn peek_at(&self, n: usize) -> &Token {
        &self.toks[(self.pos + n).min(self.toks.len() - 1)]
    }

    fn loc(&self) -> Loc {
        self.tok().loc
    }

    /// What the source nests (an operand in an expression, a statement in a statement, a
    /// declarator, an initializer or a type in another) is read by a call made from inside
    /// the call that reads what it is nested in: as deep as the source nests them, and the
    /// stack of the thread has to hold all of them.  An error here where it is nearly used
    /// up (see `stack::low`: on a thread that said what stack it has), instead of the
    /// process ending a little further down with no report.
    fn nested(&self) -> Res<()> {
        if crate::stack::low() {
            return err(self.loc(), NESTED_TOO_DEEP);
        }
        Ok(())
    }

    /// The limit `#pragma pack` puts on the alignment of the members of a structure at
    /// token `pos` (0: none).
    fn pack_at(&self, pos: usize) -> u32 {
        let k = self.pack_marks.partition_point(|m| m.0 <= pos);
        k.checked_sub(1)
            .map_or(self.pack_struct.base(), |k| self.pack_marks[k].1)
    }

    /// The function `id` is declared here: where a `#pragma GCC optimize` in force names the
    /// stack protector, GCC builds the function with that one, wherever it is defined (see
    /// `Program::optimize_ssp`).
    fn declared_under_pragma(&mut self, id: u32) {
        let k = self.optimize_marks.partition_point(|m| m.0 <= self.pos);
        let Some(&(_, protector, untyped)) = k.checked_sub(1).map(|k| &self.optimize_marks[k]) else {
            return;
        };
        let name = self.prog.funcs[id as usize].name.clone();
        if untyped {
            self.asks_untyped(name.clone());
        }
        if let Some(asked) = protector {
            self.asks_protector(name, asked);
        }
    }

    /// A declaration of function `name` in this unit has GCC build it without strict
    /// aliasing: an `optimize` attribute on it, or a `#pragma GCC optimize` in force where
    /// it is declared, names `no-strict-aliasing` (see `Program::optimize_untyped`).
    fn asks_untyped(&mut self, name: Rc<str>) {
        // (The unit being parsed is the next one of the program.)
        let unit = self.prog.units.len() as u16;
        let units = self.prog.optimize_untyped.entry(name).or_default();
        if !units.contains(&unit) {
            units.push(unit);
        }
    }

    /// A declaration of function `name` in this unit asks GCC for the stack protector
    /// `asked` (see `Program::optimize_ssp`).
    fn asks_protector(&mut self, name: Rc<str>, asked: Option<bool>) {
        // (The unit being parsed is the next one of the program.)
        let unit = self.prog.units.len() as u16;
        let list = self.prog.optimize_ssp.entry(name).or_default();
        match list.iter_mut().find(|e| e.0 == unit) {
            // (Another declaration of the name that asks otherwise: both.)
            Some(e) if e.1 != asked => e.1 = None,
            Some(_) => {}
            None => list.push((unit, asked)),
        }
    }

    fn is(&self, p: &str) -> bool {
        self.tok().is_punct(p)
    }

    fn is_kw(&self, k: &str) -> bool {
        self.tok().ident().is_some_and(|s| &**s == k)
    }

    fn eat(&mut self, p: &str) -> bool {
        if self.is(p) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn eat_kw(&mut self, k: &str) -> bool {
        if self.is_kw(k) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, p: &str) -> Res<()> {
        if self.eat(p) {
            Ok(())
        } else {
            err(self.loc(), format!("expected '{p}' but found '{}'", self.tok().text()))
        }
    }

    fn ident(&mut self) -> Res<Rc<str>> {
        match self.tok().ident() {
            Some(s) => {
                let s = s.clone();
                self.pos += 1;
                Ok(s)
            }
            None => err(
                self.loc(),
                format!("identifier expected, found '{}'", self.tok().text()),
            ),
        }
    }

    fn lookup(&self, name: &str) -> Option<&Sym> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    fn lookup_tag(&self, name: &str) -> Option<TypeId> {
        self.tags.iter().rev().find_map(|s| s.get(name)).copied()
    }

    fn declare(&mut self, name: Rc<str>, s: Sym) {
        if self.scopes.len() == 1 {
            self.note(&name);
        }
        self.scopes.last_mut().unwrap().insert(name, s);
    }

    /// The current external declaration declares `name` (see `UnitDecls`).
    fn note(&mut self, name: &Rc<str>) {
        self.declared.push((name.clone(), self.cur_decl));
    }

    /// The current external declaration declares the tag `name` (a definition, or the
    /// first declaration), where it is at file scope.
    fn note_tag(&mut self, name: &Rc<str>) {
        if self.tags.len() == 1 {
            self.note(name);
        }
    }

    fn enter(&mut self) {
        self.scopes.push(HashMap::new());
        self.tags.push(HashMap::new());
    }

    fn leave(&mut self) {
        self.scopes.pop();
        self.tags.pop();
    }

    fn is_typename(&self) -> bool {
        self.is_typename_at(0)
    }

    /// The offset of the first token at or after offset `n` that does not belong to an
    /// `__attribute__((...))` (or an unbalanced one: Eof's).
    fn past_attrs_at(&self, mut n: usize) -> usize {
        loop {
            let (open, close) = if self.peek_at(n).ident().is_some_and(|s| &**s == "__attribute__")
                && self.peek_at(n + 1).is_punct("(")
            {
                n += 1;
                ("(", ")")
            } else if self.peek_at(n).is_punct("[") && self.peek_at(n + 1).is_punct("[") {
                // A C23 attribute specifier, `[[...]]`.
                ("[", "]")
            } else {
                return n;
            };
            let mut depth = 0;
            loop {
                let t = self.peek_at(n);
                if matches!(t.tok, Tok::Eof) {
                    return n;
                }
                n += 1;
                if t.is_punct(open) {
                    depth += 1;
                } else if t.is_punct(close) {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
        }
    }

    /// The index of the first token at or after token `n` that does not belong to a C23
    /// attribute specifier (`[[...]]`), or to one of several that follow each other.
    fn past_std_attrs(&self, mut n: usize) -> usize {
        let is = |n: usize, p: &str| self.toks.get(n).is_some_and(|t| t.is_punct(p));
        while is(n, "[") && is(n + 1, "[") {
            let mut depth = 0;
            while n < self.toks.len() {
                if is(n, "[") || is(n, "(") || is(n, "{") {
                    depth += 1;
                } else if is(n, "]") || is(n, ")") || is(n, "}") {
                    depth -= 1;
                }
                n += 1;
                if depth == 0 {
                    break;
                }
            }
        }
        n
    }

    fn is_typename_at(&self, n: usize) -> bool {
        match self.peek_at(n).ident() {
            Some(s) => TYPE_KEYWORDS.contains(&&**s) || matches!(self.lookup(s), Some(Sym::Typedef(..))),
            None => false,
        }
    }

    /// Skip `__attribute__((...))` and asm labels.  Returns true if `packed` was seen.
    fn attrs(&mut self) -> Res<bool> {
        self.attrs_with_vector(None)
    }

    /// Only the specifiers and the declarator that can actually build the
    /// vector type accept vector_size. An attribute on a nested declaration
    /// (such as a parameter) must never affect an enclosing declaration.
    fn attrs_with_vector(&mut self, mut vector: Option<&mut u32>) -> Res<bool> {
        let mut packed = false;
        loop {
            if self.is_kw("__attribute__") || self.is_asm_kw() || self.is_kw("_Alignas") {
                if self.is_asm_kw()
                    && self.peek_at(1).is_punct("(")
                    && let Tok::Str(b) = &self.peek_at(2).tok
                {
                    self.asm_label = Some(String::from_utf8_lossy(b).into_owned());
                }
                if self.is_kw("_Alignas") && self.peek_at(1).is_punct("(") {
                    let save = self.pos;
                    self.pos += 2;
                    let a = if self.is_typename() {
                        self.type_name().map(|t| self.prog.align_of(t))
                    } else {
                        self.const_expr().map(|v| v as u32)
                    };
                    self.pos = save;
                    self.aligned = self.aligned.max(a?);
                }
                if self.is_kw("__attribute__") {
                    // `__attribute__((a, b(args), ...))`: each attribute by its name.
                    self.pos += 1;
                    self.expect("(")?;
                    self.expect("(")?;
                    loop {
                        if self.eat(")") {
                            break;
                        }
                        if self.eat(",") {
                            continue;
                        }
                        let Some(name) = self.tok().ident().cloned() else {
                            if matches!(self.tok().tok, Tok::Eof) {
                                return err(self.loc(), "unterminated attribute");
                            }
                            return err(self.loc(), format!("attribute expected, found '{}'", self.tok().text()));
                        };
                        self.gnu_attr(&mut packed, &format!("__attribute__(({name}))"), vector.as_deref_mut())?;
                        self.pos += 1;
                        self.skip_attr_args()?;
                    }
                    self.expect(")")?;
                    continue;
                }
                // An asm label or `_Alignas`: balanced parentheses.
                self.pos += 1;
                self.expect("(")?;
                let mut depth = 1;
                // (Adjacent literals are one string: `asm("na" "me")`.)
                let mut whole: Vec<u8> = Vec::new();
                while depth > 0 {
                    if let Tok::Str(b) = &self.tok().tok {
                        whole.extend_from_slice(b);
                    } else if !whole.is_empty() {
                        // (An asm label: an object so named may be referred to by it.)
                        let name: Rc<str> = String::from_utf8_lossy(&std::mem::take(&mut whole)).into();
                        self.prog.attr_names.insert(name);
                    }
                    if self.is("(") {
                        depth += 1;
                    } else if self.is(")") {
                        depth -= 1;
                    } else if matches!(self.tok().tok, Tok::Eof) {
                        return err(self.loc(), "unterminated attribute");
                    }
                    self.pos += 1;
                }
            } else if self.is_std_attrs() {
                self.std_attrs(&mut packed, vector.as_deref_mut())?;
            } else {
                return Ok(packed);
            }
        }
    }

    /// At the `(` of an attribute's arguments, if there is one: past them.
    fn skip_attr_args(&mut self) -> Res<()> {
        if !self.is("(") {
            return Ok(());
        }
        let open = self.loc();
        let mut depth = 0;
        loop {
            if matches!(self.tok().tok, Tok::Eof) {
                return err(open, "unterminated attribute");
            }
            if self.is("(") {
                depth += 1;
            } else if self.is(")") {
                depth -= 1;
            }
            self.pos += 1;
            if depth == 0 {
                return Ok(());
            }
        }
    }

    /// One GNU attribute (`__attribute__((name(args)))`, or `[[gnu::name(args)]]`), at its
    /// name (`spelled` is how messages call it); its arguments, if any, follow.
    ///
    /// Every attribute GCC and clang know falls in one of three kinds:
    ///
    /// - Those the model represents: read here (`packed`, `aligned`, `may_alias`,
    ///   `noreturn`, `weak`, `alias`, `cleanup`, ...) and used where the declaration is.
    /// - Those that change nothing a program does, which are dropped: they ask for or
    ///   silence diagnostics, choose how code is placed, inlined or instrumented, or only
    ///   let the compiler assume something the source does not say (`nonnull`, `pure`,
    ///   `const`, `malloc`, `assume_aligned`, `returns_nonnull`, `leaf`, `assume`, ...).
    ///   Such an assumption makes more programs undefined; the model, which does not make
    ///   it, gives every one of those a meaning, so a binary that relied on it is reported
    ///   as a difference, never proved against a meaning the program does not have.
    /// - Those that change what the program means and that the model does not represent:
    ///   a type of another size (`mode`, other vector sizes), bytes in another order
    ///   (`scalar_storage_order`), another calling
    ///   convention (`transparent_union`, `pcs`), an object that is another's
    ///   (`alias` on an object), an object the startup code does not initialise (`noinit`),
    ///   or an optimisation option that changes the language (`optimize("wrapv")`).  They
    ///   are refused, as is any attribute this list does not know: the declaration is then
    ///   not read, and what depends on it is reported unsupported rather than verified
    ///   against a meaning the program might not have.
    fn gnu_attr(&mut self, packed: &mut bool, spelled: &str, vector: Option<&mut u32>) -> Res<()> {
        let loc = self.loc();
        let Some(name) = self.tok().ident().cloned() else {
            return err(loc, format!("attribute expected, found '{}'", self.tok().text()));
        };
        let name = name
            .strip_prefix("__")
            .and_then(|s| s.strip_suffix("__"))
            .unwrap_or(&name);
        // An attribute that lets the linker or other code see an object (see
        // `Program::pinned`), and the strings among its arguments (the target of an `alias`
        // or `weakref`, a section name...: an object so named may be referred to by it).
        if PINNING.contains(&name) {
            self.pinned_seen = true;
        }
        if self.peek_at(1).is_punct("(") {
            let mut n = 1;
            let mut depth = 0;
            // (Adjacent literals are one string: `alias("na" "me")`.)
            let mut whole: Vec<u8> = Vec::new();
            loop {
                let t = self.peek_at(n).clone();
                if let Tok::Str(b) = &t.tok {
                    whole.extend_from_slice(b);
                } else if !whole.is_empty() {
                    let s: Rc<str> = String::from_utf8_lossy(&std::mem::take(&mut whole)).into();
                    self.prog.attr_names.insert(s);
                }
                if t.is_punct("(") {
                    depth += 1;
                } else if t.is_punct(")") {
                    depth -= 1;
                }
                if depth == 0 || matches!(t.tok, Tok::Eof) {
                    break;
                }
                n += 1;
            }
        }
        let refuse = |why: &str| err(loc, format!("the attribute {spelled} is not modelled: {why}"));
        match name {
            "packed" => {
                *packed = true;
                self.member_packed = true;
            }
            "aligned" => {
                let mut a = 8;
                if self.peek_at(1).is_punct("(") {
                    let save = self.pos;
                    self.pos += 2;
                    a = self.const_expr()? as u32;
                    self.pos = save;
                }
                self.aligned = self.aligned.max(a);
            }
            "vector_size" => {
                let Some(vector) = vector else {
                    return refuse("vector_size in this position");
                };
                let save = self.pos;
                self.pos += 1;
                self.expect("(")?;
                let size = self.const_expr()?;
                self.expect(")")?;
                self.pos = save;
                if !matches!(size, 8 | 16) || *vector != 0 {
                    return refuse("expected one vector_size(8) or vector_size(16)");
                }
                *vector = size as u32;
            }
            "may_alias" => {
                self.prog.may_alias = true;
                self.may_alias_pending += 1;
            }
            "noreturn" => self.noreturn_seen |= self.decl_attr_applies(),
            "gnu_inline" => self.gnu_inline_seen = true,
            "weak" => {
                self.weak_seen = true;
                self.weak_sym_seen = true;
            }
            "naked" => self.naked_seen = true,
            "returns_twice" => self.returns_twice_seen = true,
            "no_stack_protector" => self.no_ssp_seen = true,
            "cmse_nonsecure_call" => self.nonsecure_seen = true,
            "uninitialized" => self.uninit_seen = true,
            // `cleanup(func)`: `func` is called with the variable's address when control
            // leaves the variable's scope (see `SK::Cleanup`).  It is a variable's of a
            // block only (anywhere else GCC ignores it, with a warning): read where
            // `local_decl` says such a declaration is being read, and given to the variable
            // there.  (The same tokens read again are the same attribute.)
            "cleanup" => {
                if !self.cleanup.ok || !self.decl_attr_applies() {
                    return refuse(
                        "here it is not in the declaration of a variable of a block (but of a parameter, a member, \
                         a type, a statement or a declaration outside a function)",
                    );
                }
                let func = match self.peek_at(2).ident() {
                    Some(f) if self.peek_at(1).is_punct("(") && self.peek_at(3).is_punct(")") => f.clone(),
                    _ => return refuse("its argument is not the name of a function"),
                };
                if !self.cleanup.seen.iter().any(|c| c.at == self.pos) {
                    self.cleanup.seen.push(CleanupAttr {
                        at: self.pos,
                        std: spelled.starts_with("[["),
                        func,
                        loc,
                    });
                }
            }
            "cverif_secret" => self.secret_seen |= MARK_SECRET,
            "cverif_public" => self.secret_seen |= MARK_PUBLIC,
            "cverif_constant_time" => self.ct_seen = true,
            // Another name of a definition: a function's is modelled (see `CExec::alias_of`),
            // an object's is refused where the declaration is read (`alias_seen`).
            "alias" => self.alias_seen = true,
            "weakref" => {
                self.alias_seen = true;
                self.weak_sym_seen = true;
            }
            // The function may be entered from code the source does not show (assembly that
            // names it, the startup code, the vector table, the non-secure state): its
            // callers are not only those of the source (see `Program::entered_elsewhere`).
            // Otherwise nothing changes.
            "used" | "externally_visible" | "constructor" | "destructor" | "interrupt" | "isr"
            | "cmse_nonsecure_entry" => self.entered_seen = true,
            // An optimisation level, or an option that only chooses how code is generated;
            // any other option may change the language (`wrapv`, `fast-math`, ...).
            // `no-strict-aliasing` does, in a way that is modelled: GCC builds the function
            // without the rule, and its code is held to none (`Program::optimize_untyped`;
            // the last of it and `strict-aliasing` named is the one in force, see
            // `target::gcc_optimize_strict_aliasing`).  The stack protector's options change what the
            // function means in a build with a guard, and nothing else (see
            // `target::gcc_optimize_keeps_unit_options`): what they ask for is kept
            // (`Program::optimize_ssp`).  Unless every operand names the stack protector,
            // the unit's strict aliasing and contraction are not taken to be the
            // function's (`c::optimize_attribute`).
            "optimize" => {
                if self.peek_at(1).is_punct("(") {
                    let mut n = 2;
                    let mut ssp = self.optimize_ssp_seen;
                    let mut untyped = self.optimize_untyped_seen;
                    loop {
                        let t = self.peek_at(n);
                        if t.is_punct(")") {
                            break;
                        }
                        let ok = match &t.tok {
                            Tok::Punct(",") => true,
                            Tok::Str(s) if super::target::gcc_optimize_stack_protector(&String::from_utf8_lossy(s))
                                .is_some() =>
                            {
                                let asked = super::target::gcc_optimize_stack_protector(&String::from_utf8_lossy(s))
                                    .unwrap_or(None);
                                ssp = Some(match ssp {
                                    None => asked,
                                    Some(before) => before.filter(|b| Some(*b) == asked),
                                });
                                true
                            }
                            Tok::Str(s)
                                if matches!(
                                    super::target::gcc_optimize_strict_aliasing(&t.text()),
                                    Some(Some(_))
                                ) && !s.contains(&b',') =>
                            {
                                untyped = super::target::gcc_optimize_strict_aliasing(&t.text()) == Some(Some(false));
                                true
                            }
                            Tok::Str(s) => {
                                let s = String::from_utf8_lossy(s);
                                let s = s.strip_prefix('-').unwrap_or(&s);
                                let s = s.strip_prefix('f').unwrap_or(s);
                                matches!(
                                    s,
                                    "O" | "O0"
                                        | "O1"
                                        | "O2"
                                        | "O3"
                                        | "Os"
                                        | "Og"
                                        | "Oz"
                                        | "omit-frame-pointer"
                                        | "no-omit-frame-pointer"
                                        | "unroll-loops"
                                        | "no-unroll-loops"
                                        | "inline-functions"
                                        | "no-inline-functions"
                                        | "tree-loop-distribute-patterns"
                                        | "no-tree-loop-distribute-patterns"
                                )
                            }
                            Tok::Num(..) => true,
                            _ => false,
                        };
                        if !ok {
                            return refuse(&format!(
                                "the option '{}' may change what the program means",
                                t.text()
                            ));
                        }
                        n += 1;
                    }
                    self.optimize_ssp_seen = ssp;
                    self.optimize_untyped_seen = untyped;
                }
            }
            // Diagnostics only.
            "unused" | "maybe_unused" | "deprecated" | "unavailable" | "warning" | "error" | "format"
            | "format_arg" | "nonstring" | "sentinel" | "warn_unused_result" | "nodiscard" | "designated_init"
            | "access" | "fd_arg" | "fd_arg_read" | "fd_arg_write" | "null_terminated_string_arg"
            | "tainted_args" | "warn_if_not_aligned" | "flag_enum" | "fallthrough" | "btf_decl_tag"
            | "btf_type_tag" | "nodebug" | "artificial" | "no_icf" | "abi_tag"
            // How code is inlined, placed, aligned or instrumented, and the symbol's linkage.
            | "always_inline" | "noinline" | "noclone" | "noipa" | "flatten" | "hot" | "cold" | "minsize"
            | "optnone" | "no_reorder" | "retain" | "section" | "visibility" | "symver" | "common"
            | "nocommon" | "long_call" | "short_call" | "noplt" | "target" | "tls_model" | "dllimport"
            | "dllexport" | "no_instrument_function" | "no_profile_instrument_function" | "no_sanitize"
            | "no_sanitize_address" | "no_address_safety_analysis" | "no_sanitize_thread"
            | "no_sanitize_undefined" | "no_sanitize_coverage" | "stack_protect"
            | "no_stack_limit" | "no_split_stack" | "patchable_function_entry" | "zero_call_used_regs"
            | "simd" | "musttail"
            // Assumptions the compiler may make (see above).
            | "const" | "pure" | "leaf" | "nothrow" | "malloc" | "alloc_size" | "alloc_align"
            | "assume_aligned" | "returns_nonnull" | "nonnull" | "nonnull_if_nonzero" | "assume"
            | "expected_throw" => {}
            _ => {
                return refuse("it may change what the program means");
            }
        }
        Ok(())
    }

    /// At `[[`: a C23 attribute specifier sequence (also accepted by GCC and clang before C23).
    /// No expression or declarator can begin with two `[`, so this is never anything else.
    fn is_std_attrs(&self) -> bool {
        self.is("[") && self.peek_at(1).is_punct("[")
    }

    /// A C23 attribute specifier `[[ attribute, ... ]]` (C23 6.7.13).  Each attribute is
    /// read for its meaning to the model, by what GCC and clang make of it:
    ///
    /// - The standard attributes `deprecated`, `fallthrough`, `maybe_unused`, `nodiscard`
    ///   only ask for or silence diagnostics, and `unsequenced` and `reproducible` only
    ///   allow the compiler to optimize calls of the function: none changes what a program
    ///   does, so they are read and dropped.  (Where the compiler did use the permission,
    ///   by dropping or merging calls, the source still makes every call: a difference, not
    ///   a wrong proof.)  `noreturn` (`_Noreturn`) is `_Noreturn`.
    /// - `gnu::name` (`__gnu__::`) is `__attribute__((name))`, with its meaning there; the
    ///   GNU attributes that change the meaning of a type or a declaration in a way the
    ///   model does not represent are refused.
    /// - `clang::` attributes that are only about diagnostics or inlining are dropped.
    /// - Any other attribute (another vendor's, or a standard one that this list does not
    ///   know) might change what the program means to the compiler that built it: refused,
    ///   so that the function is reported unsupported rather than verified against a
    ///   meaning it might not have.
    fn std_attrs(&mut self, packed: &mut bool, mut vector: Option<&mut u32>) -> Res<()> {
        let open = self.loc();
        self.pos += 2;
        loop {
            if self.is("]") && self.peek_at(1).is_punct("]") {
                self.pos += 2;
                return Ok(());
            }
            if self.eat(",") {
                continue;
            }
            let loc = self.loc();
            let strip = |s: &str| -> String {
                s.strip_prefix("__")
                    .and_then(|s| s.strip_suffix("__"))
                    .unwrap_or(s)
                    .to_string()
            };
            let Some(first) = self.tok().ident().cloned() else {
                return err(loc, format!("attribute expected, found '{}'", self.tok().text()));
            };
            let at = self.pos;
            self.pos += 1;
            let (ns, name, name_at) = if self.is(":") && self.peek_at(1).is_punct(":") {
                self.pos += 2;
                let name_at = self.pos;
                let name = self.ident()?;
                (Some(strip(&first)), strip(&name), name_at)
            } else {
                (None, strip(&first), at)
            };
            // The argument clause: balanced tokens in parentheses.
            if self.is("(") {
                let mut depth = 0;
                loop {
                    if matches!(self.tok().tok, Tok::Eof) {
                        return err(open, "unterminated attribute");
                    }
                    if self.is("(") || self.is("[") || self.is("{") {
                        depth += 1;
                    } else if self.is(")") || self.is("]") || self.is("}") {
                        depth -= 1;
                    }
                    self.pos += 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            let end = self.pos;
            let spelled = match &ns {
                Some(ns) => format!("{ns}::{name}"),
                None => name.clone(),
            };
            match (ns.as_deref(), name.as_str()) {
                (
                    None,
                    "deprecated" | "fallthrough" | "maybe_unused" | "nodiscard" | "unsequenced" | "reproducible",
                ) => {}
                (None, "noreturn" | "_Noreturn") => self.noreturn_seen |= self.decl_attr_applies(),
                (Some("gnu"), _) => {
                    // As inside `__attribute__((...))`.
                    self.pos = name_at;
                    let before = self.may_alias_pending;
                    self.gnu_attr(packed, &format!("[[{spelled}]]"), vector.as_deref_mut())?;
                    self.may_alias_std |= self.may_alias_pending > before;
                }
                (
                    Some("clang"),
                    "fallthrough" | "unused" | "maybe_unused" | "nodiscard" | "warn_unused_result" | "deprecated"
                    | "always_inline" | "noinline",
                ) => {}
                _ => {
                    return err(
                        loc,
                        format!("the attribute [[{spelled}]] is not modelled: it may change what the program means"),
                    );
                }
            }
            self.pos = end;
        }
    }

    // ----- types ----------------------------------------------------------

    fn declspec(&mut self) -> Res<(TypeId, Spec)> {
        self.nested()?;
        self.nonsecure_seen = false;
        let mut spec = Spec::default();
        let mut base: Option<TypeId> = None;
        let (mut n_long, mut n_short, mut signed, mut unsigned, mut n_int, mut n_char) = (0, 0, false, false, 0, 0);
        let mut other: Option<&'static str> = None;
        let mut vector = 0;
        let mut typeless_typedef = false;
        // What the model does not keep of the type named (`exact`): of a `base`, and the
        // `restrict` among the specifiers (the `const` is `spec.is_const`).
        let mut base_x: Option<Xq> = None;
        let mut restrict = false;
        loop {
            self.attrs_with_vector(Some(&mut vector))?;
            let Some(id) = self.tok().ident().cloned() else {
                break;
            };
            match &*id {
                "typedef" => spec.typedef = true,
                "static" => spec.is_static = true,
                "extern" => spec.is_extern = true,
                "inline" => spec.is_inline = true,
                "const" => spec.is_const = true,
                "volatile" => spec.is_volatile = true,
                "_Noreturn" => self.noreturn_seen |= self.decl_attr_applies(),
                "_Atomic" if self.peek_at(1).is_punct("(") => {
                    // `_Atomic ( type-name )`, the atomic type specifier (C11 6.7.2.4).
                    let loc = self.loc();
                    self.pos += 1;
                    self.expect("(")?;
                    let t = self.type_name()?;
                    self.expect(")")?;
                    base = Some(self.atomic_type(t, loc)?);
                    base_x = Some(Xq::of(std::mem::take(&mut self.type_x).x));
                    continue;
                }
                "_Atomic" => spec.is_atomic = true,
                "register" => spec.is_register = true,
                "restrict" => restrict = true,
                "auto" | "_Thread_local" => {}
                "void" => other = Some("void"),
                "_Bool" => other = Some("_Bool"),
                "float" => other = Some("float"),
                "double" => other = Some("double"),
                "__builtin_va_list" => other = Some("va_list"),
                "char" => n_char += 1,
                "short" => n_short += 1,
                "int" => n_int += 1,
                "long" => n_long += 1,
                "signed" => signed = true,
                "unsigned" => unsigned = true,
                "struct" | "union" => {
                    self.pos += 1;
                    base = Some(self.record_spec(&*id == "union")?);
                    base_x = Some(Xq::leaf(Leaf::Plain));
                    continue;
                }
                "enum" => {
                    self.pos += 1;
                    // Both compilers follow `may_alias` on an enumeration, whose type the model
                    // does not tell from its integer type: it then counts everywhere.
                    let outer = std::mem::take(&mut self.may_alias_pending);
                    // (`cleanup` in the specifier of an enumeration is no variable's.)
                    let cleanup_ok = std::mem::replace(&mut self.cleanup.ok, false);
                    let e = self.enum_spec();
                    self.cleanup.ok = cleanup_ok;
                    base = Some(e?);
                    base_x = Some(Xq::leaf(Leaf::Enum));
                    if std::mem::replace(&mut self.may_alias_pending, outer) > 0 {
                        self.prog.may_alias_untracked = true;
                    }
                    continue;
                }
                "typeof" | "__typeof__" | "__typeof" | "typeof_unqual" => {
                    self.pos += 1;
                    self.expect("(")?;
                    // C23's `nullptr_t`, as the compilers' own <stddef.h> declare it
                    // (`typedef typeof(nullptr) nullptr_t;`, where the language is C23, which a
                    // reading may say it is).  Its values are not modelled: the typedef is a
                    // type nothing else has, and a declaration that names it is refused (see
                    // `typedef_type`), as is the expression `nullptr`, which is undeclared
                    // here.  So nothing that uses either is verified, and the unit reads on.
                    if spec.typedef
                        && self.tok().ident().is_some_and(|s| &**s == "nullptr")
                        && self.lookup("nullptr").is_none()
                        && self.peek_at(1).is_punct(")")
                    {
                        self.pos += 2;
                        let void_ptr = self.prog.ptr_to(VOID);
                        let t = self.prog.distinct_copy(void_ptr);
                        self.unmodelled_typedefs
                            .insert(t, "C23's nullptr_t is not modelled".to_string());
                        base = Some(t);
                        base_x = None;
                        continue;
                    }
                    let t = if self.is_typename() {
                        let t = self.type_name()?;
                        base_x = Some(std::mem::take(&mut self.type_x));
                        t
                    } else {
                        let from = self.pos;
                        self.ex = None;
                        let t = self.typeof_expr()?;
                        // (The type of the expression as it is, qualifiers and all: no
                        // value is taken, C23 6.7.2.5p4.)
                        base_x = Some(match self.ex.clone() {
                            Some((s, e, ty, x)) if (s, e) == (from, self.pos) && self.same_model_type(ty, t) => x,
                            _ => Xq::default(),
                        });
                        t
                    };
                    self.expect(")")?;
                    if &*id == "typeof_unqual" {
                        // (Of an array it is the elements that lose their qualifiers.)
                        base_x = base_x.map(|x| match x.x {
                            Exact::Array(..) => Xq::default(),
                            x => Xq::of(x),
                        });
                    }
                    base = Some(if &*id == "typeof_unqual" {
                        // (Whether the compilers drop `may_alias` here is not known: kept.)
                        let plain = self.prog.unqual(t);
                        if self.prog.is_may_alias(t) {
                            self.prog.may_alias_of(plain, true)
                        } else {
                            plain
                        }
                    } else {
                        t
                    });
                    continue;
                }
                _ => {
                    let plain = base.is_none()
                        && other.is_none()
                        && n_long + n_short + n_int + n_char == 0
                        && !signed
                        && !unsigned;
                    match self.lookup(&id) {
                        Some(Sym::Typedef(t, x)) if plain => {
                            if let Some(why) = self.unmodelled_typedefs.get(t) {
                                return err(self.loc(), format!("{why} (typedef '{id}')"));
                            }
                            typeless_typedef = self.typeless_typedefs.contains(&id);
                            base_x = Some(self.xs[*x as usize].clone());
                            base = Some(*t)
                        }
                        _ => break,
                    }
                }
            }
            self.pos += 1;
        }
        self.char_spelled = base.is_none() && other.is_none() && n_char > 0;
        self.made_typeless = false;
        self.spec_typeless = typeless_typedef;
        let ty = if let Some(b) = base {
            b
        } else if let Some(o) = other {
            match o {
                "void" => VOID,
                "_Bool" => BOOL,
                "float" => FLOAT,
                "double" => DOUBLE,
                _ => self.va_list_type(),
            }
        } else if n_char > 0 {
            if signed || (!unsigned && self.prog.signed_char) {
                SCHAR
            } else {
                UCHAR
            }
        } else if n_short > 0 {
            if unsigned { USHORT } else { SHORT }
        } else if n_long >= 2 {
            if unsigned { ULLONG } else { LLONG }
        } else if n_long == 1 && self.prog.distinct_long {
            if unsigned { ULONG } else { LONG }
        } else if n_long + n_int > 0 || signed || unsigned {
            if unsigned { UINT } else { INT }
        } else {
            return err(self.loc(), format!("type expected, found '{}'", self.tok().text()));
        };
        let ty = if vector != 0 { self.vector_type(ty, vector)? } else { ty };
        let ty = if spec.is_volatile {
            self.prog.volatile_of(ty)
        } else {
            ty
        };
        let ty = if spec.is_atomic {
            self.atomic_type(ty, self.loc())?
        } else {
            ty
        };
        let x = if vector != 0 {
            Xq::default()
        } else if base.is_some() {
            base_x.unwrap_or_default()
        } else {
            Xq::leaf(match other {
                Some("double") if n_long > 0 => Leaf::LongDouble,
                Some("va_list") => return self.spec_done(ty, spec, Xq::default()),
                Some(_) => Leaf::Plain,
                None if n_char > 0 && !signed && !unsigned => Leaf::Char,
                None => Leaf::Plain,
            })
        };
        let quals = if spec.is_const { exact::CONST } else { 0 } | if restrict { exact::RESTRICT } else { 0 };
        self.spec_done(ty, spec, x.qualified(quals))
    }

    /// The object or function `id` is declared with the exact type `x`: kept in `known`,
    /// unless another declaration of it said otherwise (then nothing is known of it).
    fn declared_exact(known: &mut HashMap<u32, Xq>, id: u32, x: &Xq) {
        match known.get(&id) {
            Some(had) if had != x => {
                known.insert(id, Xq::default());
            }
            Some(_) => {}
            None => {
                known.insert(id, x.clone());
            }
        }
    }

    /// The result of `declspec`: `x` is what the model does not keep of the type `ty`.
    fn spec_done(&mut self, ty: TypeId, mut spec: Spec, x: Xq) -> Res<(TypeId, Spec)> {
        spec.x = if x == Xq::default() {
            0
        } else {
            self.xs.push(x);
            self.xs.len() as u32 - 1
        };
        Ok((ty, spec))
    }

    /// Are `a` and `b` one type of the model, qualifiers and `may_alias` aside?
    fn same_model_type(&mut self, a: TypeId, b: TypeId) -> bool {
        let (a, b) = (self.prog.without_may_alias(a), self.prog.without_may_alias(b));
        self.prog.unqual(a) == self.prog.unqual(b)
    }

    /// What the model does not keep of the expression just read, `e`, whose first token is
    /// `from`: what was followed of exactly these tokens with this type (`Parser::ex`),
    /// nothing otherwise.  (Two expressions made of the same tokens are one expression:
    /// every operator adds a token of its own.)
    fn exact_of(&self, from: usize, e: &Expr) -> Xq {
        match &self.ex {
            Some((s, end, ty, x)) if (*s, *end, *ty) == (from, self.pos, e.ty) => x.clone(),
            _ => Xq::default(),
        }
    }

    /// The expression read from the token `from` up to here, of type `ty`, is of the exact
    /// type `x`.
    fn set_exact(&mut self, from: usize, ty: TypeId, x: Xq) {
        self.ex = (x != Xq::default()).then_some((from, self.pos, ty, x));
    }

    /// The `_Atomic`-qualified variant of `ty` (see `Program::atomic_of`).  An atomic
    /// structure or union whose size is not its alignment, or not 1, 2, 4 or 8 bytes, is
    /// refused: GCC raises the alignment of one of 2, 4, 8 or 16 bytes to its size and
    /// leaves other sizes alone, clang rounds the size up to a power of two as well, so
    /// its layout is not the unqualified type's, which is all the model has.  (A scalar's
    /// alignment is its size on ARM: its atomic type has the same layout.)
    fn atomic_type(&mut self, ty: TypeId, loc: Loc) -> Res<TypeId> {
        let u = self.prog.unqual(ty);
        match self.prog.ty(u) {
            Type::Array(..) | Type::Func(_) | Type::Void => {
                return err(loc, "_Atomic applied to an array, function or void type");
            }
            Type::Record(_) => {
                let (size, align) = (self.prog.size_of(u), self.prog.align_of(u));
                if !(matches!(size, Some(1 | 2 | 4 | 8)) && size == Some(align)) {
                    return err(
                        loc,
                        format!(
                            "_Atomic structure or union of {} bytes aligned to {align}: the compilers give its atomic type another layout (not modelled)",
                            size.map_or("an unknown number of".to_string(), |s| s.to_string())
                        ),
                    );
                }
            }
            _ => {}
        }
        Ok(self.prog.atomic_of(ty))
    }

    fn record_spec(&mut self, is_union: bool) -> Res<TypeId> {
        let outer_aligned = std::mem::take(&mut self.aligned);
        let outer_packed = self.member_packed;
        // (`may_alias` written in the specifier belongs to the structure, not to what the
        // declaration declares.)
        let outer_may_alias = std::mem::take(&mut self.may_alias_pending);
        let outer_std = self.may_alias_std;
        // (Nor is `cleanup` there a variable's.)
        let cleanup_ok = std::mem::replace(&mut self.cleanup.ok, false);
        // (Nor is `noreturn` on a member what the declaration declares.)
        let noreturn = self.noreturn_seen;
        let r = self.record_spec1(is_union);
        self.noreturn_seen = noreturn;
        self.cleanup.ok = cleanup_ok;
        self.aligned = outer_aligned;
        self.member_packed = outer_packed;
        self.may_alias_pending += outer_may_alias;
        self.may_alias_std |= outer_std;
        r
    }

    /// The type a declaration of type `ty` declares, given the attributes `may_alias` of its
    /// specifiers and after its declarator: GCC gives the attribute to the declared type of
    /// an object, a member, a parameter or a type name as it does to a typedef's (it shows
    /// in a pointer to that type: `typeof(x) *`, `&x`), and clang ignores it there.  So
    /// `unsigned short __attribute__((may_alias)) *p` marks the pointer `p`, not `*p`.
    /// Written `[[gnu::may_alias]]` it may belong to another type: the program then counts
    /// as using `may_alias` everywhere.
    fn take_may_alias(&mut self, ty: TypeId) -> TypeId {
        if std::mem::take(&mut self.may_alias_pending) == 0 {
            return ty;
        }
        // (The flag stays until the next declaration starts: it is about all of this one.)
        if self.may_alias_std {
            self.prog.may_alias_untracked = true;
            return ty;
        }
        self.prog.may_alias_of(ty, false)
    }

    /// Attributes at a place in a declarator where GCC gives `may_alias` to the type `ty`
    /// built so far: after a `*` (the pointer type) and at the start of a parenthesised
    /// declarator (what its pointers point to).
    fn attrs_on_type(&mut self, ty: TypeId) -> Res<TypeId> {
        let outer = std::mem::take(&mut self.may_alias_pending);
        self.attrs()?;
        let ty = self.take_may_alias(ty);
        self.may_alias_pending = outer;
        Ok(ty)
    }

    /// An attribute `may_alias` that nothing took (on an enumeration, in an old-style
    /// parameter declaration, after an asm label): which accesses it covers is not
    /// tracked, so every access of the program is taken to alias any other.
    fn may_alias_left(&mut self) {
        self.may_alias_std = false;
        if std::mem::take(&mut self.may_alias_pending) > 0 {
            self.prog.may_alias_untracked = true;
        }
    }

    fn record_spec1(&mut self, is_union: bool) -> Res<TypeId> {
        let mut packed = self.attrs()?;
        let name = if self.tok().ident().is_some() && !self.is_kw("__attribute__") {
            Some(self.ident()?)
        } else {
            None
        };
        packed |= self.attrs()?;
        if let Some(n) = &name
            && self.is("{")
        {
            self.note_tag(n);
        }
        let existing = name.as_ref().and_then(|n| {
            if self.is("{") {
                self.tags.last().unwrap().get(n).copied()
            } else {
                self.lookup_tag(n)
            }
        });
        let ty = match existing {
            Some(t) => t,
            None => {
                let idx = self.prog.records.len() as u32;
                self.prog.records.push(Record {
                    name: name.clone(),
                    is_union,
                    vector: false,
                    fields: Vec::new(),
                    size: 0,
                    align: 1,
                    complete: false,
                    zero_width: Vec::new(),
                    bit_runs: Vec::new(),
                    anon: Vec::new(),
                });
                let t = self.prog.intern(Type::Record(idx));
                if let Some(n) = &name {
                    self.note_tag(n);
                    self.tags.last_mut().unwrap().insert(n.clone(), t);
                }
                t
            }
        };
        if !self.eat("{") {
            // `may_alias` on a tag that is not being defined: GCC drops it, and clang gives
            // it to the structure where that is not defined yet.
            if std::mem::take(&mut self.may_alias_pending) > 0 {
                match *self.prog.ty(ty) {
                    Type::Record(idx) if !self.may_alias_std => {
                        if !self.prog.records[idx as usize].complete {
                            self.prog.set_record_may_alias(idx);
                        }
                    }
                    _ => self.prog.may_alias_untracked = true,
                }
            }
            return Ok(ty);
        }
        let Type::Record(idx) = *self.prog.ty(ty) else {
            return err(self.loc(), "tag is not a struct/union");
        };
        let opened = self.pos - 1;
        let mut fields: Vec<Field> = Vec::new();
        // (What the model does not keep of the types of the named members: `exact`.)
        let mut field_xs: Vec<(Rc<str>, Xq)> = Vec::new();
        let mut zero_width: Vec<u64> = Vec::new();
        // The run of adjacent bit-fields being laid out (first bit, end bit), and those done.
        let mut run: Option<(u64, u64)> = None;
        let mut bit_runs: Vec<(u64, u64, u64)> = Vec::new();
        let mut anon: Vec<Anon> = Vec::new();
        // (name, type, bit-field width, alignment asked for, marks, packed itself)
        #[allow(clippy::type_complexity)]
        let mut raw: Vec<(Option<Rc<str>>, TypeId, Option<u32>, u32, u8, bool)> = Vec::new();
        let mut rec_aligned = std::mem::take(&mut self.aligned);
        let rec_may_alias = std::mem::take(&mut self.may_alias_pending);
        // (A member that is an array of `char`: see `Program::typeless`.)
        let mut typeless = false;
        // (`cverif_public` on a member: see `Field::public`.)
        let outer_marks = std::mem::take(&mut self.secret_seen);
        while !self.eat("}") {
            self.may_alias_left();
            if self.is_kw("_Static_assert") || self.is_kw("__cverif_static_assert") {
                self.static_assert()?;
                continue;
            }
            // An empty declaration (`;;`, a macro ending in `;` used as `M(x);`): GCC accepts
            // it with a pedantic warning, and it declares nothing.
            if self.eat(";") {
                continue;
            }
            self.aligned = 0;
            self.secret_seen = 0;
            self.member_packed = false;
            let (base, base_spec) = self.declspec()?;
            let base_x = self.xs[base_spec.x as usize].clone();
            if self.eat(";") {
                // anonymous struct/union member
                raw.push((None, base, None, self.aligned, self.secret_seen, self.member_packed));
                continue;
            }
            let base_aligned = self.aligned;
            let base_marks = self.secret_seen;
            let base_packed = self.member_packed;
            let base_may_alias = self.may_alias_pending;
            let base_typeless = self.spec_typeless;
            loop {
                self.may_alias_pending = base_may_alias;
                self.secret_seen = base_marks;
                self.member_packed = base_packed;
                let d = if self.is(":") {
                    None
                } else {
                    self.in_fields += 1;
                    self.made_typeless = false;
                    let d = self.declarator(base, base_x.clone());
                    self.in_fields -= 1;
                    let made = self.made_typeless || base_typeless;
                    let d = d?;
                    // (The member is the array itself, not a pointer to one.)
                    let mut elem = d.ty;
                    while let Type::Array(e, _) = self.prog.ty(self.prog.unqual(elem)) {
                        elem = *e;
                    }
                    typeless |= made && elem != d.ty && matches!(self.prog.unqual(elem), UCHAR | SCHAR);
                    Some(d)
                };
                let (name, mut fty) = match d {
                    Some(d) => {
                        if let Some(n) = &d.name {
                            field_xs.push((n.clone(), d.x));
                        }
                        (d.name, d.ty)
                    }
                    None => (None, base),
                };
                let width = if self.eat(":") {
                    let loc = self.loc();
                    let w = self.const_expr()? as u32;
                    let max = match self.prog.ty(fty) {
                        Type::Bool | Type::Int { .. } => self.prog.size_of(fty).unwrap_or(4) * 8,
                        _ => return err(loc, "bit-field has a non-integer type"),
                    };
                    if w > max {
                        return err(loc, "bit-field wider than its type");
                    }
                    Some(w)
                } else {
                    None
                };
                self.attrs()?;
                fty = self.take_may_alias(fty);
                if width.is_some() || name.is_some() {
                    raw.push((name, fty, width, self.aligned, self.secret_seen, self.member_packed));
                }
                self.aligned = base_aligned;
                if !self.eat(",") {
                    break;
                }
            }
            self.expect(";")?;
        }
        // `#pragma pack`: the limit in force where the members are declared.  One that
        // changes among them is read otherwise by GCC (the limit at the `}`) and by clang
        // (the one at the `{`): refused.
        let pack = self.pack_at(opened);
        if self.pack_at(self.pos - 1) != pack {
            return err(
                self.toks[self.pos - 1].loc,
                "#pragma pack changes the alignment among the members of a structure: GCC and clang differ on it (not modelled)",
            );
        }
        if pack != 0 && !self.packed_at.contains(&(opened, pack)) {
            self.packed_at.push((opened, pack));
        }
        self.secret_seen = outer_marks;
        self.aligned = 0;
        self.may_alias_left();
        packed |= self.attrs()?;
        // (GCC's `-fpack-struct`: every structure and union as if declared `packed`.)
        packed |= self.pack_struct == PackStruct::GccAll;
        // (GCC's `-fpack-struct=N`: a zero-width bit-field is aligned to at most N bytes.)
        let zero_limit = match self.pack_struct {
            PackStruct::Gcc(n) => n as u64 * 8,
            _ => u64::MAX,
        };
        if rec_may_alias + std::mem::take(&mut self.may_alias_pending) > 0 {
            self.prog.set_record_may_alias(idx);
        }
        if typeless {
            self.prog.typeless_records.insert(idx);
        }
        rec_aligned = rec_aligned.max(self.aligned);
        // Layout as GCC does it for the ARM EABI.  `bits` is the next free bit.
        let (mut bits, mut size, mut align) = (0u64, 0u32, rec_aligned.max(1));
        for (name, fty, width, faligned, marks, member_packed) in raw {
            // `packed` on the structure packs every member; on a member, that member (GCC:
            // "the smallest possible alignment", one byte, or one bit for a bit-field).
            let packed = packed || member_packed;
            let public = marks & MARK_PUBLIC != 0;
            let pointee_public = marks & MARK_PTR_PUBLIC != 0 && matches!(self.prog.ty(fty), Type::Ptr(_));
            if let Some(w) = width {
                let unit = self.prog.size_of(fty).unwrap_or(4) as u64 * 8;
                let start = if is_union { 0 } else { bits };
                let start = if w == 0 {
                    start.next_multiple_of(unit.min(zero_limit))
                } else if !packed && pack == 0 && start / unit != (start + w as u64 - 1) / unit {
                    // The field would straddle a boundary of its declared type: start a new unit.
                    // (Not under `#pragma pack`, whatever its limit: bit-fields then follow
                    // each other bit by bit, as in a packed structure.)
                    start.next_multiple_of(unit)
                } else {
                    start
                };
                // The declared type of a named bit-field contributes to the alignment of the structure.
                // (Under `#pragma pack` at most the pragma's limit, but for a zero-width
                // one, which the pragma leaves alone: it still starts a unit of its type
                // and aligns the structure to it.)
                // (A zero-width one does so in a `packed` structure too.)
                if (!packed && name.is_some()) || w == 0 {
                    let natural = self.prog.align_of(fty);
                    align = align.max(if pack != 0 && w != 0 {
                        natural.min(pack)
                    } else if w == 0 {
                        (natural as u64).min(zero_limit / 8) as u32
                    } else {
                        natural
                    });
                }
                if w == 0 && !is_union {
                    zero_width.push(start);
                }
                if !is_union {
                    if w == 0 {
                        bit_runs.extend(run.take().map(|(a, b)| (a, b, start)));
                    } else {
                        let first = run.map_or(start, |r| r.0);
                        run = Some((first, start + w as u64));
                    }
                }
                let end = start + w as u64;
                if is_union {
                    size = size.max(end.div_ceil(8) as u32);
                } else {
                    bits = end;
                    size = end.div_ceil(8) as u32;
                }
                if let Some(name) = name {
                    fields.push(Field {
                        name,
                        ty: fty,
                        offset: (start / 8) as u32,
                        bits: Some(((start % 8) as u8, w as u8)),
                        public,
                        pointee_public: false,
                    });
                }
                continue;
            }
            let fsize = match self.prog.size_of(fty) {
                Some(s) => s,
                None if matches!(self.prog.ty(fty), Type::Array(_, None)) => 0, // flexible array member
                None => return err(self.loc(), "field has incomplete type"),
            };
            let falign = if packed { 1 } else { self.prog.align_of(fty) }.max(faligned);
            // (`#pragma pack(N)`: at most N, whatever the member's type or its own
            // `aligned` asks for.  The structure's own `aligned` is not limited.)
            let falign = if pack != 0 { falign.min(pack) } else { falign };
            let off = if is_union { 0 } else { size.next_multiple_of(falign) };
            bit_runs.extend(run.take().map(|(a, b)| (a, b, off as u64 * 8)));
            align = align.max(falign);
            size = if is_union { size.max(fsize) } else { off + fsize };
            bits = size as u64 * 8;
            match name {
                Some(name) => fields.push(Field {
                    name,
                    ty: fty,
                    offset: off,
                    bits: None,
                    public,
                    pointee_public,
                }),
                None => {
                    // Flatten anonymous members.
                    if let Type::Record(inner) = *self.prog.ty(fty) {
                        let inner = &self.prog.records[inner as usize];
                        zero_width.extend(inner.zero_width.iter().map(|z| z + off as u64 * 8));
                        let shift = off as u64 * 8;
                        bit_runs.extend(
                            inner
                                .bit_runs
                                .iter()
                                .map(|&(a, b, l)| (a + shift, b + shift, l + shift)),
                        );
                        let (base, g) = (fields.len(), anon.len());
                        anon.push(Anon {
                            start: base,
                            end: base + inner.fields.len(),
                            ty: fty,
                            offset: off,
                            union: inner.is_union,
                            parent: None,
                        });
                        anon.extend(inner.anon.iter().map(|a| Anon {
                            start: base + a.start,
                            end: base + a.end,
                            offset: off + a.offset,
                            parent: Some(a.parent.map_or(g, |p| g + 1 + p)),
                            ..a.clone()
                        }));
                        for f in inner.fields.clone() {
                            fields.push(Field {
                                offset: off + f.offset,
                                public: f.public || public,
                                ..f
                            });
                        }
                    }
                }
            }
        }
        let end = size.next_multiple_of(align) as u64 * 8;
        bit_runs.extend(run.take().map(|(a, b)| (a, b, end)));
        for (n, x) in field_xs {
            self.field_x.insert((idx, n), x);
        }
        let r = &mut self.prog.records[idx as usize];
        r.fields = fields;
        r.zero_width = zero_width;
        r.bit_runs = bit_runs;
        r.anon = anon;
        r.align = align;
        r.size = size.next_multiple_of(align);
        r.complete = true;
        Ok(ty)
    }

    /// A GNU vector of `size` bytes: consecutive lanes in memory order, aligned
    /// to a doubleword on ARM whatever the lane type. The record holds the lanes
    /// as one array member, so a subscript is an access to an element of that
    /// array. Intern per element type and size, using a name no C tag can have.
    fn vector_type(&mut self, lane: TypeId, size: u32) -> Res<TypeId> {
        let lane_size = match lane {
            UCHAR | SCHAR => 1,
            SHORT | USHORT => 2,
            INT | UINT | LONG | ULONG => 4,
            LLONG | ULLONG => 8,
            _ => {
                return err(
                    self.loc(),
                    "vector_size is not modelled for lanes other than 8-, 16-, 32- and 64-bit integers",
                );
            }
        };
        // An access to a vector or to one of its lanes is not told apart from the others
        // by its type the way a structure's is (see `Program::aliases_all`).
        self.prog.may_alias = true;
        let lanes = self.prog.intern(Type::Array(lane, Some(size / lane_size)));
        if let Some(i) = self
            .prog
            .records
            .iter()
            .position(|r| r.vector && r.fields[0].ty == lanes)
        {
            return Ok(self.prog.intern(Type::Record(i as u32)));
        }
        let fields = vec![Field {
            name: "<lanes>".into(),
            ty: lanes,
            offset: 0,
            bits: None,
            public: false,
            pointee_public: false,
        }];
        let index = self.prog.records.len() as u32;
        self.prog.records.push(Record {
            name: Some(format!("<vector of {} {}>", size / lane_size, self.prog.type_name(lane)).into()),
            is_union: false,
            vector: true,
            fields,
            size,
            align: 8,
            complete: true,
            zero_width: Vec::new(),
            bit_runs: Vec::new(),
            anon: Vec::new(),
        });
        Ok(self.prog.intern(Type::Record(index)))
    }

    /// The lanes of the vector `e`, as the array an element access indexes.
    fn vector_lanes(&mut self, e: Expr, loc: Loc) -> Expr {
        let Type::Record(r) = *self.prog.ty(e.ty) else {
            unreachable!("a vector type is a record")
        };
        let mut ty = self.prog.records[r as usize].fields[0].ty;
        if self.prog.is_volatile(e.ty) {
            ty = self.prog.volatile_of(ty);
        }
        if self.prog.is_atomic(e.ty) {
            ty = self.prog.atomic_of(ty);
        }
        Expr {
            kind: EK::Member(Box::new(e), 0),
            ty,
            loc,
        }
    }

    /// `__builtin_va_list`: per the AAPCS a structure holding one pointer.
    fn va_list_type(&mut self) -> TypeId {
        if let Some(i) = self
            .prog
            .records
            .iter()
            .position(|r| r.name.as_deref() == Some(VA_LIST))
        {
            return self.prog.intern(Type::Record(i as u32));
        }
        let field = Field {
            name: "__ap".into(),
            ty: self.prog.ptr_to(VOID),
            offset: 0,
            bits: None,
            public: false,
            pointee_public: false,
        };
        self.prog.records.push(Record {
            name: Some(VA_LIST.into()),
            is_union: false,
            vector: false,
            fields: vec![field],
            size: 4,
            align: 4,
            complete: true,
            zero_width: Vec::new(),
            bit_runs: Vec::new(),
            anon: Vec::new(),
        });
        self.prog.intern(Type::Record(self.prog.records.len() as u32 - 1))
    }

    fn enum_spec(&mut self) -> Res<TypeId> {
        let mut packed = self.attrs()?;
        let name = if self.tok().ident().is_some() && !self.is("{") {
            Some(self.ident()?)
        } else {
            None
        };
        // A fixed underlying type (`enum E : uint8_t { ... }`, C23 and a GNU extension in
        // earlier modes): the enumeration is that type, and so are its constants.  (`enum E :
        // 3` is a bit-field of type `enum E`: a type name follows the colon only here.)
        let mut fixed: Option<TypeId> = None;
        if self.is(":") && self.is_typename_at(1) {
            self.pos += 1;
            let t = self.type_name()?;
            let t = self.prog.unqual(t);
            if !matches!(self.prog.ty(t), Type::Int { .. } | Type::Bool) {
                return err(
                    self.loc(),
                    "the underlying type of an enumeration must be an integer type",
                );
            }
            fixed = Some(t);
        }
        if let Some(n) = &name {
            self.note_tag(n);
        }
        if !self.eat("{") {
            if let (Some(n), Some(t)) = (&name, fixed) {
                self.tags.last_mut().unwrap().insert(n.clone(), t);
                return Ok(t);
            }
            // Reference to a previously defined enum (or an incomplete one, assumed int-sized).
            return Ok(name.and_then(|n| self.lookup_tag(&n)).unwrap_or(INT));
        }
        if let (Some(n), Some(t)) = (&name, fixed) {
            // Complete from its opening brace on (its constants may use `sizeof(enum E)`).
            self.tags.last_mut().unwrap().insert(n.clone(), t);
        }
        // Values are kept exactly (as i128) so that an enumerator that doesn't fit 32 bits, or
        // an unsigned 64-bit one, chooses the enumeration's type as GCC does.
        let mut next: i128 = 0;
        let (mut lo, mut hi) = (0i128, 0i128);
        let mut consts: Vec<(Rc<str>, i128)> = Vec::new();
        let fits_int = |v: i128| (i32::MIN as i128..=i32::MAX as i128).contains(&v);
        while !self.eat("}") {
            let ename = self.ident()?;
            self.attrs()?;
            if self.eat("=") {
                let e = self.cond()?;
                let e = self.rval(e);
                let Some(v) = self.fold(&e) else {
                    return err(e.loc, "constant expression expected");
                };
                let t = self.prog.unqual(e.ty);
                let wide_unsigned = matches!(
                    self.prog.ty(t),
                    Type::Int {
                        size: 8,
                        signed: false,
                        ..
                    }
                );
                next = if wide_unsigned { v as i128 } else { v as i64 as i128 };
            }
            // Provisional type while the body is read (GCC gives a constant that doesn't fit
            // `int` the type of its value until the enumeration is complete).
            let pty = match fixed {
                Some(t) => t,
                None if fits_int(next) => INT,
                None if next >= 0 && next <= u32::MAX as i128 => UINT,
                None if next >= i64::MIN as i128 && next <= i64::MAX as i128 => LLONG,
                None => ULLONG,
            };
            self.declare(ename.clone(), Sym::EnumConst(next as i64, pty));
            consts.push((ename, next));
            lo = lo.min(next);
            hi = hi.max(next);
            next = next.wrapping_add(1);
            if !self.eat(",") {
                self.expect("}")?;
                break;
            }
        }
        packed |= self.attrs()?;
        // GCC's `finish_enum`: the enumeration is `unsigned int` if every value is
        // non-negative and fits it, `int` if they fit `int`, else the 64-bit type
        // (`unsigned long long` when no value is negative); with -fshort-enums (or a packed
        // enumeration) the smallest such type.
        let wide = if lo >= 0 { ULLONG } else { LLONG };
        let ty = if let Some(t) = fixed {
            t
        } else if lo < i32::MIN as i128 || hi > u32::MAX as i128 || (lo < 0 && hi > i32::MAX as i128) {
            wide
        } else if self.prog.int_enums && !packed {
            // -fno-short-enums: unsigned int unless a value is negative.
            if lo >= 0 { UINT } else { INT }
        } else if lo >= 0 {
            // -fshort-enums (or a packed enum): the smallest type that holds all values.
            if hi <= 0xff {
                UCHAR
            } else if hi <= 0xffff {
                USHORT
            } else {
                UINT
            }
        } else if lo >= -128 && hi <= 127 {
            SCHAR
        } else if lo >= -32768 && hi <= 32767 {
            SHORT
        } else {
            INT
        };
        // Once complete: with GCC 13 and later and clang (C23's rule, applied in every mode),
        // the constants are all `int` if every value fits `int` and all of the enumeration's
        // type otherwise; GCC before 13 kept `int` for each constant whose value fits it.
        if fixed.is_none() {
            let all_int = consts.iter().all(|c| fits_int(c.1));
            // (Where the two rules differ, which is the unit's compiler's is what decides.)
            let per_value = if !all_int && consts.iter().any(|c| fits_int(c.1)) {
                self.prog.enum_rule_used = true;
                match self.prog.per_value_enum_consts {
                    Some(p) => p,
                    None => {
                        return err(
                            self.loc(),
                            "an enumeration with a constant that fits int and one that does not: GCC before 13 \
                             gives each constant that fits type int, GCC 13 and later and clang give them all \
                             the enumeration's type, and the compiler that built the unit is not known: name \
                             it with --compiler",
                        );
                    }
                }
            } else {
                false
            };
            for (n, v) in consts {
                let t = if all_int || (per_value && fits_int(v)) { INT } else { ty };
                self.declare(n, Sym::EnumConst(v as i64, t));
            }
        }
        if let Some(n) = name {
            self.tags.last_mut().unwrap().insert(n, ty);
        }
        Ok(ty)
    }

    fn static_assert(&mut self) -> Res<()> {
        self.pos += 1;
        self.expect("(")?;
        let mut depth = 1;
        while depth > 0 {
            if self.is("(") {
                depth += 1;
            } else if self.is(")") {
                depth -= 1;
            } else if matches!(self.tok().tok, Tok::Eof) {
                return err(self.loc(), "unterminated _Static_assert");
            }
            self.pos += 1;
        }
        self.expect(";")
    }

    fn pointers(&mut self, mut ty: TypeId, mut x: Xq) -> Res<(TypeId, Xq)> {
        loop {
            self.attrs()?;
            if !self.eat("*") {
                return Ok((ty, x));
            }
            ty = self.prog.ptr_to(ty);
            x = x.pointer_to();
            self.last_const = false;
            self.last_restrict = false;
            loop {
                // (Attributes may sit among the qualifiers: `int * __attribute__((x)) const p`.
                // `cverif_public` there is about the memory the pointer points to.)
                let before = self.secret_seen & MARK_PUBLIC;
                self.secret_seen &= !MARK_PUBLIC;
                // (`noreturn` after the `*` of a pointer to a function is said of the
                // function pointed to, not of a function that returns the pointer: clang's
                // reading.  GCC gives it to the function declared, whose calls are then
                // compared with code after them that GCC left out: a difference.)
                let noreturn = self.noreturn_seen;
                let to_func = matches!(self.prog.ty(self.prog.pointee(ty).unwrap_or(ty)), Type::Func(_));
                ty = self.attrs_on_type(ty)?;
                if to_func {
                    self.noreturn_seen = noreturn;
                }
                if self.secret_seen & MARK_PUBLIC != 0 {
                    self.secret_seen = (self.secret_seen & !MARK_PUBLIC) | MARK_PTR_PUBLIC;
                }
                self.secret_seen |= before;
                if self.eat_kw("const") {
                    self.last_const = true;
                    x = x.qualified(exact::CONST);
                } else if self.eat_kw("restrict") {
                    self.last_restrict = true;
                    x = x.qualified(exact::RESTRICT);
                } else if self.eat_kw("volatile") {
                    // `int *volatile p`: the pointer itself is volatile (C11 6.7.6.1), as a
                    // local after a call that may return twice (C11 7.13.2.1p3).
                    ty = self.prog.volatile_of(ty);
                } else if self.is_kw("_Atomic") && !self.peek_at(1).is_punct("(") {
                    // `int *_Atomic p`: the pointer itself is atomic.
                    let loc = self.loc();
                    self.pos += 1;
                    ty = self.atomic_type(ty, loc)?;
                } else {
                    break;
                }
            }
        }
    }

    fn declarator(&mut self, base: TypeId, x: Xq) -> Res<Declarator> {
        self.nested()?;
        let (ty, x) = self.pointers(base, x)?;
        let loc = self.loc();
        // (Attributes may open a nested declarator: `void (__attribute__((x)) *f)(void)`.)
        let inner = self.past_attrs_at(1);
        if self.is("(") && !self.is_typename_at(inner) && !self.peek_at(inner).is_punct(")") {
            // Nested declarator: parse the suffix first, then the inner part with the resulting type.
            let start = self.pos + 1;
            let mut depth = 0;
            loop {
                if self.is("(") {
                    depth += 1;
                } else if self.is(")") {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                } else if matches!(self.tok().tok, Tok::Eof) {
                    return err(loc, "unbalanced parentheses in declarator");
                }
                self.pos += 1;
            }
            // `void (*__attribute__((cmse_nonsecure_call)) f)(void)`: the attribute inside is
            // read after the suffix's function type is built, and belongs to it.  So does one
            // among the declaration specifiers of a typedef, an object or a type name
            // (`__attribute__((cmse_nonsecure_call)) void (*f)(void)`): GCC applies it to the
            // function type the declared pointer points to (#90).  Not that of a parameter or
            // a member: GCC ignores it there, with a warning.
            let ns = |t: &Tok| matches!(t, Tok::Ident(n) if &**n == "cmse_nonsecure_call" || &**n == "__cmse_nonsecure_call__");
            self.nonsecure_seen = (self.nonsecure_seen && self.decl_attr_applies())
                || self.toks[start..self.pos].iter().any(|t| ns(&t.tok));
            self.pos += 1;
            self.last_params = Vec::new();
            self.last_param_restrict = Vec::new();
            self.last_param_secret = Vec::new();
            let (ty, x) = self.type_suffix(ty, x)?;
            let outer = (
                std::mem::take(&mut self.last_params),
                std::mem::take(&mut self.last_param_restrict),
                std::mem::take(&mut self.last_param_secret),
            );
            // Attributes and an asm label after the whole declarator, as GCC allows them:
            // `typedef int (*F)(const char *, ...) __attribute__((format(printf, 1, 2)));`.
            self.attrs()?;
            let end = self.pos;
            self.pos = start;
            let ty = self.attrs_on_type(ty)?;
            let mut d = self.declarator(ty, x)?;
            self.nonsecure_seen = false;
            self.expect(")")?;
            self.pos = end;
            // A parenthesised name (`int (f)(int a) { ... }`, as macros that keep a function
            // from being replaced by a function-like macro write it): the parameters are the
            // outer list's, the inner part adding nothing to the type.
            if d.ty == ty && d.params.is_empty() {
                (d.params, d.restrict, d.secret) = outer;
            }
            return Ok(d);
        }
        let name = if self.tok().ident().is_some() && !self.is_kw("__attribute__") {
            Some(self.ident()?)
        } else {
            None
        };
        if name.is_some() {
            self.cleanup.name_end = self.pos;
        }
        self.last_params = Vec::new();
        self.last_param_restrict = Vec::new();
        self.last_param_secret = Vec::new();
        let is_const = self.last_const;
        let (ty, x) = self.type_suffix(ty, x)?;
        let params = std::mem::take(&mut self.last_params);
        let restrict = std::mem::take(&mut self.last_param_restrict);
        let secret = std::mem::take(&mut self.last_param_secret);
        let mut vector = 0;
        self.attrs_with_vector(Some(&mut vector))?;
        let ty = if vector != 0 { self.vector_type(ty, vector)? } else { ty };
        let x = if vector != 0 { Xq::default() } else { x };
        // `cmse_nonsecure_call` in the declaration of a typedef, an object or a type name
        // whose declarator builds no function type of its own, of a pointer to a function
        // (through a typedef: `typedef __attribute__((cmse_nonsecure_call)) cb_t ns_cb_t;`
        // with `cb_t` a pointer to a function type): GCC applies it to the function type
        // pointed to (#90), through every level of pointers.  In that of a parameter or a
        // member it ignores it, with a warning (as `arm_handle_cmse_nonsecure_call` does).
        // (Left set for the next declarator of the same declaration, to which it applies
        // as well.)
        let ty = if self.nonsecure_seen && self.decl_attr_applies() {
            self.nonsecure_ptr(ty)
        } else {
            ty
        };
        Ok(Declarator {
            ty,
            name,
            loc,
            params,
            restrict,
            secret,
            is_const,
            x,
        })
    }

    /// Does an attribute among the declaration specifiers (or after the declarator) of the
    /// declaration being read apply to its type: not in that of a parameter or a member,
    /// where GCC applies it to the declaration.
    fn decl_attr_applies(&self) -> bool {
        self.in_params == 0 && self.in_fields == 0
    }

    /// `ty`, a pointer to a function type (or to a pointer to one, at any depth), as the
    /// same pointer to that function type with the attribute `cmse_nonsecure_call` (any
    /// other type as it is).
    fn nonsecure_ptr(&mut self, ty: TypeId) -> TypeId {
        let p = &*self.prog;
        let Type::Ptr(f) = *p.ty(p.unqual(ty)) else {
            return ty;
        };
        let to = match p.ty(f) {
            Type::Func(ft) if ft.nonsecure => return ty,
            Type::Func(ft) => {
                let ft = Rc::new(FuncType {
                    nonsecure: true,
                    ..(**ft).clone()
                });
                self.prog.intern(Type::Func(ft))
            }
            Type::Ptr(_) => self.nonsecure_ptr(f),
            _ => return ty,
        };
        if to == f {
            return ty;
        }
        let p = &mut *self.prog;
        let q = p.ptr_to(to);
        if p.is_volatile(ty) { p.volatile_of(q) } else { q }
    }

    fn type_suffix(&mut self, mut ty: TypeId, mut x: Xq) -> Res<(TypeId, Xq)> {
        // (What the specifiers said, before a parameter list or an array bound reads others.)
        let char_spelled = self.char_spelled;
        // C23 attributes after the name or an array declarator (`int x [[maybe_unused]]`,
        // `char b[4] [[gnu::nonstring]]`).
        if self.is_std_attrs() {
            let mut packed = false;
            let mut vector = 0;
            self.std_attrs(&mut packed, Some(&mut vector))?;
            if vector != 0 {
                ty = self.vector_type(ty, vector)?;
                x = Xq::default();
            }
        }
        if self.eat("(") {
            // `cmse_nonsecure_call` seen in this declaration so far applies to this function
            // type, the first one its declarator builds (not to the types of its parameters,
            // whose own declarations come after).
            let nonsecure = std::mem::take(&mut self.nonsecure_seen);
            let mut params = Vec::new();
            let scope = self.param_scope.len();
            let mut restricts = Vec::new();
            let mut secrets = Vec::new();
            let mut variadic = false;
            let mut proto = true;
            let mut params_x = Vec::new();
            if self.eat(")") {
                proto = false;
            } else if self.is_kw("void") && self.peek_at(1).is_punct(")") {
                self.pos += 2;
            } else if self.tok().ident().is_some() && !self.is_typename() && !self.is_kw("__attribute__") {
                // Old-style identifier list; the types follow the declarator (int by default).
                proto = false;
                loop {
                    let name = Some(self.ident()?);
                    self.param_scope.push(Param {
                        name,
                        declared: INT,
                        x: Xq::leaf(Leaf::Plain),
                    });
                    params.push(INT);
                    params_x.push(Exact::Leaf(Leaf::Plain));
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect(")")?;
            } else {
                loop {
                    if self.eat("...") {
                        variadic = true;
                        self.expect(")")?;
                        break;
                    }
                    self.in_params += 1;
                    // `cverif_secret` / `cverif_public` anywhere in the parameter's declaration
                    // marks this parameter.
                    let outer_secret = std::mem::take(&mut self.secret_seen);
                    let outer_may_alias = std::mem::take(&mut self.may_alias_pending);
                    let spec = self.declspec();
                    let saved = (std::mem::take(&mut self.last_params), self.last_const);
                    let saved_restrict = (std::mem::take(&mut self.last_param_restrict), self.last_restrict);
                    let saved_secret = std::mem::take(&mut self.last_param_secret);
                    self.last_restrict = false;
                    let d = spec.and_then(|(base, spec)| {
                        let x = self.xs[spec.x as usize].clone();
                        self.declarator(base, x)
                    });
                    self.in_params -= 1;
                    let mut marks = std::mem::replace(&mut self.secret_seen, outer_secret);
                    if marks & MARK_PTR_PUBLIC != 0 {
                        marks |= MARK_PUBLIC;
                    }
                    secrets.push(marks);
                    let d = d?;
                    restricts.push(self.last_restrict && d.params.is_empty());
                    (self.last_params, self.last_const) = saved;
                    (self.last_param_restrict, self.last_restrict) = saved_restrict;
                    self.last_param_secret = saved_secret;
                    let pty = match self.prog.ty(d.ty).clone() {
                        Type::Array(e, _) => self.prog.ptr_to(e),
                        Type::Func(_) => self.prog.ptr_to(d.ty),
                        _ => d.ty,
                    };
                    // (The attribute is given to the parameter's type as adjusted: a pointer.)
                    let pty = self.take_may_alias(pty);
                    self.may_alias_pending = outer_may_alias;
                    params.push(pty);
                    params_x.push(d.x.clone().parameter());
                    self.param_scope.push(Param {
                        name: d.name,
                        declared: d.ty,
                        x: d.x,
                    });
                    if !self.eat(",") {
                        self.expect(")")?;
                        break;
                    }
                }
            }
            self.char_spelled = char_spelled;
            let (ret, ret_x) = self.type_suffix(ty, x)?;
            self.last_params = self.param_scope.split_off(scope);
            self.last_param_restrict = restricts;
            self.last_param_secret = secrets;
            let ty = self.prog.intern(Type::Func(Rc::new(FuncType {
                ret,
                params,
                variadic,
                proto,
                nonsecure,
            })));
            return Ok((ty, ret_x.returned_by(params_x)));
        }
        if self.eat("[") {
            // (Qualifiers here are those of the pointer a parameter so declared is: not
            // kept, so the pointer's own are not known.)
            let mut bracket_quals = false;
            loop {
                if self.eat_kw("const") || self.eat_kw("restrict") || self.eat_kw("volatile") {
                    bracket_quals = true;
                } else if !self.eat_kw("static") {
                    break;
                }
            }
            let mut outer_vla = false;
            let mut param_bound = None;
            let n = if self.is("]") {
                None
            } else if self.in_params > 0 && self.is("*") && self.peek_at(1).is_punct("]") {
                // `[*]` in a prototype: an array of unspecified variable length.
                self.pos += 1;
                None
            } else {
                let at = self.loc();
                let start = self.pos;
                match self.const_expr() {
                    Ok(n) => Some(n as u32),
                    Err(_) if self.in_params > 0 => {
                        // Defer parsing until we know whether this is a definition.
                        // Its earlier parameters will then be in scope.
                        param_bound = Some(start);
                        self.pos = start;
                        let mut depth = 0;
                        loop {
                            if matches!(self.tok().tok, Tok::Eof) {
                                return err(at, "unterminated array bound");
                            }
                            if self.is("[") || self.is("(") {
                                depth += 1;
                            } else if self.is("]") && depth == 0 {
                                break;
                            } else if self.is("]") || self.is(")") {
                                depth -= 1;
                            }
                            self.pos += 1;
                        }
                        None
                    }
                    // (Inside a function: the name of the last one stays set after its body.)
                    Err(_) if self.scopes.len() > 1 => {
                        if !self.vla_ok {
                            return err(
                                at,
                                "a variable array bound is only modelled in the declaration of a local array and in `sizeof(T[n])` (not in a cast, typedef or member)",
                            );
                        }
                        if self.vla_dim.is_some() {
                            return err(at, "an array with more than one variable bound is not modelled");
                        }
                        self.pos = start;
                        let e = self.assign()?;
                        let e = self.rval(e);
                        if !self.prog.is_integer(e.ty) {
                            return err(at, "array bound is not an integer");
                        }
                        self.vla_dim = Some(self.conv(e, UINT));
                        outer_vla = true;
                        None
                    }
                    Err(e) => return Err(e),
                }
            };
            self.expect("]")?;
            let had = self.vla_dim.is_some();
            self.char_spelled = char_spelled;
            let (elem, elem_x) = self.type_suffix(ty, x)?;
            let mut x = elem_x.array_of();
            if bracket_quals {
                x.quals = None;
            }
            if outer_vla && self.prog.size_of(elem).is_none_or(|s| s == 0) {
                return err(
                    self.loc(),
                    "a variable-length array whose element type has no constant size is not modelled",
                );
            }
            if self.vla_dim.is_some() && !outer_vla && !had {
                return err(self.loc(), "an array of variable-length arrays is not modelled");
            }
            if char_spelled && matches!(self.prog.unqual(elem), UCHAR | SCHAR) {
                self.made_typeless = true;
            }
            let ty = self.prog.intern(Type::Array(elem, n));
            if let Some(start) = param_bound {
                let ty = self.prog.distinct_copy(ty);
                self.param_bounds.insert(ty, start);
                return Ok((ty, x));
            }
            return Ok((ty, x));
        }
        Ok((ty, x))
    }

    /// The type of the operand of `typeof`, an expression.  GCC and clang keep a `may_alias`
    /// type on a value computed from an lvalue of that type, on a cast to it and on a call
    /// that returns it (`typeof(+x)`, `typeof(x = 1)`, `typeof((T)y)`; clang also on
    /// `typeof(x + 0)`), where the model's values have the plain type: the type is marked
    /// again wherever the operand names such a type, and as widely as the attribute can
    /// reach (a pointer and what it points to).
    fn typeof_expr(&mut self) -> Res<TypeId> {
        fn mentions(p: &Program, e: &Expr) -> bool {
            p.is_may_alias(e.ty) || e.children().into_iter().any(|c| mentions(p, c))
        }
        let lost = self.may_alias_lost;
        let e = self.expr()?;
        match self.field_type(&e, "typeof", e.loc)? {
            Asked::Plain => {}
            Asked::Declared(t) | Asked::Standard(t) => return Ok(t),
            Asked::Own(_) => {
                return err(
                    e.loc,
                    "typeof of a bit-field whose width is that of no standard type: GCC gives it a type of that \
                     width (not modelled)",
                );
            }
        }
        if !self.prog.may_alias
            || self.prog.is_may_alias(e.ty)
            || matches!(self.prog.ty(e.ty), Type::Void | Type::Func(_) | Type::Array(..))
            || !(self.may_alias_lost > lost || mentions(self.prog, &e))
        {
            return Ok(e.ty);
        }
        Ok(self.prog.may_alias_of(e.ty, true))
    }

    fn type_name(&mut self) -> Res<TypeId> {
        // (A type name is read inside other declarations: their attributes are not its.)
        let outer = std::mem::take(&mut self.may_alias_pending);
        // (Nor is `cleanup` in it a variable's.)
        let cleanup_ok = std::mem::replace(&mut self.cleanup.ok, false);
        // (Nor `noreturn` in it the function's that the declaration declares.)
        let noreturn = self.noreturn_seen;
        let d = self.declspec().and_then(|(base, spec)| {
            self.last_const = false;
            let x = self.xs[spec.x as usize].clone();
            self.declarator(base, x)
        });
        self.noreturn_seen = noreturn;
        self.cleanup.ok = cleanup_ok;
        let d = d?;
        if d.name.is_some() {
            return err(d.loc, "unexpected identifier in type name");
        }
        self.type_x = d.x;
        let ty = self.take_may_alias(d.ty);
        self.may_alias_pending = outer;
        self.may_alias_lost += self.prog.is_may_alias(ty) as u32;
        Ok(ty)
    }

    // ----- declarations -----------------------------------------------------

    fn external_decl(&mut self) -> Res<()> {
        if self.eat(";") {
            return Ok(());
        }
        if self.is_kw("_Static_assert") || self.is_kw("__cverif_static_assert") {
            return self.static_assert();
        }
        self.noreturn_seen = false;
        self.gnu_inline_seen = false;
        self.weak_seen = false;
        self.weak_sym_seen = false;
        self.naked_seen = false;
        self.returns_twice_seen = false;
        self.no_ssp_seen = false;
        self.optimize_ssp_seen = None;
        self.optimize_untyped_seen = false;
        self.pinned_seen = false;
        self.alias_seen = false;
        self.entered_seen = false;
        self.aligned = 0;
        self.may_alias_left();
        if self.is_asm_kw() {
            // File-scope asm: code or data the source defines in assembly.
            let loc = self.loc();
            self.pos += 1;
            while self.eat_kw("volatile") || self.eat_kw("inline") {}
            self.expect("(")?;
            let text = String::from_utf8_lossy(&self.string_literal()).into_owned();
            self.expect(")")?;
            self.expect(";")?;
            self.prog.file_asm.push((loc, text));
            return Ok(());
        }
        self.secret_seen = 0;
        self.ct_seen = false;
        let (base, spec) = self.declspec()?;
        if self.eat(";") {
            return Ok(());
        }
        // (The alignment the specifiers ask for applies to every declarator; one a
        // declarator's own attributes ask for, to that one.)
        let spec_aligned = self.aligned;
        let spec_may_alias = self.may_alias_pending;
        // (`noreturn` among the specifiers is every declarator's; one before or after a
        // declarator is that declarator's, and says nothing of the next: in `void stop(void)
        // __attribute__((noreturn)), log(int);` only `stop` does not return.)
        let spec_noreturn = self.noreturn_seen;
        // (So is every other attribute, and each mark of `cverif.h`.  GCC 16.2 and clang 22
        // agree, as the binding of the symbols shows: in `void c1(void)
        // __attribute__((weak)), c2(void);` only `c1` is weak, in `void d1(void),
        // __attribute__((weak)) d2(void), d3(void);` only `d2`, in `int
        // *__attribute__((weak)) e1, e2;` only `e1`, and in `__attribute__((weak)) void
        // a1(void), a2(void);` both; `naked` and objects the same.  Kept from one declarator
        // to the next, `uint32_t clock PUBLIC, key;` declared `key` public too.)
        let spec_seen = (
            (
                self.gnu_inline_seen,
                self.weak_seen,
                self.weak_sym_seen,
                self.naked_seen,
            ),
            (
                self.returns_twice_seen,
                self.no_ssp_seen,
                self.optimize_ssp_seen,
                self.optimize_untyped_seen,
            ),
            (
                self.pinned_seen,
                self.alias_seen,
                self.entered_seen,
                self.secret_seen,
                self.ct_seen,
            ),
        );
        loop {
            self.noreturn_seen = spec_noreturn;
            (
                (
                    self.gnu_inline_seen,
                    self.weak_seen,
                    self.weak_sym_seen,
                    self.naked_seen,
                ),
                (
                    self.returns_twice_seen,
                    self.no_ssp_seen,
                    self.optimize_ssp_seen,
                    self.optimize_untyped_seen,
                ),
                (
                    self.pinned_seen,
                    self.alias_seen,
                    self.entered_seen,
                    self.secret_seen,
                    self.ct_seen,
                ),
            ) = spec_seen;
            self.aligned = spec_aligned;
            self.may_alias_pending = self.may_alias_pending.max(spec_may_alias);
            self.last_const = spec.is_const;
            self.asm_label = None;
            let mut d = self.declarator(base, self.xs[spec.x as usize].clone())?;
            if !spec.typedef {
                d.ty = self.take_may_alias(d.ty);
            }
            // An asm label (`int f(void) __asm__("g");`) is the name of the symbol: the
            // assembler name under which the object is defined and referred to.
            let label: Option<Rc<str>> = self.asm_label.take().map(|l| {
                let l = l.strip_prefix('*').unwrap_or(&l);
                Rc::from(l)
            });
            let Some(name) = d.name.clone() else {
                return err(
                    self.loc(),
                    format!("declarator name expected, found '{}'", self.tok().text()),
                );
            };
            if spec.typedef {
                if self.made_typeless || self.spec_typeless {
                    self.typeless_typedefs.insert(name.clone());
                }
                let ty = self.typedef_type(&d)?;
                if !self.unmodelled_typedefs.contains_key(&ty) {
                    self.prog.typedefs.entry(name.clone()).or_default().insert(ty);
                }
                self.xs.push(d.x);
                self.declare(name, Sym::Typedef(ty, self.xs.len() as u32 - 1));
            } else if let Type::Func(mut ft) = self.prog.ty(d.ty).clone() {
                self.knr_types.clear();
                // (`noreturn` in the declaration of an old-style parameter is that parameter's.)
                let noreturn = self.noreturn_seen;
                if !ft.proto && !ft.params.is_empty() && self.is_typename() {
                    // Old-style definition: the parameter declarations follow the declarator.
                    while !self.is("{") {
                        let (pbase, pspec) = self.declspec()?;
                        loop {
                            let pd = self.declarator(pbase, self.xs[pspec.x as usize].clone())?;
                            let Some(pname) = pd.name else {
                                return err(pd.loc, "parameter name expected");
                            };
                            let pty = match self.prog.ty(pd.ty).clone() {
                                Type::Array(el, _) => self.prog.ptr_to(el),
                                Type::Func(_) => self.prog.ptr_to(pd.ty),
                                Type::Float { .. } => {
                                    return err(pd.loc, "floating-point parameter in an old-style definition");
                                }
                                _ => pd.ty,
                            };
                            let Some(i) = d.params.iter().position(|p| p.name.as_ref() == Some(&pname)) else {
                                return err(pd.loc, format!("{pname} is not a parameter"));
                            };
                            self.knr_types.insert(pname, pty);
                            // The caller passes the promoted value; the function converts it.
                            let passed = if self.prog.is_scalar(pty) && self.prog.size_of(pty).unwrap_or(4) < 4 {
                                INT
                            } else {
                                pty
                            };
                            let mut nft = (*ft).clone();
                            nft.params[i] = passed;
                            ft = Rc::new(nft);
                            if !self.eat(",") {
                                break;
                            }
                        }
                        self.expect(";")?;
                    }
                }
                self.noreturn_seen = noreturn;
                let id = self.declare_func(&name, label.as_ref(), ft.clone(), &spec, d.loc);
                Self::declared_exact(&mut self.func_x, id, &d.x);
                let name = self.prog.funcs[id as usize].name.clone();
                self.declared_under_pragma(id);
                self.attrs()?;
                if self.noreturn_seen {
                    // (Of this function, `Program::is_noreturn`; the name is kept for
                    // those who read the set of names.)
                    self.prog.noreturn_fns.insert(id);
                    self.prog.noreturn.insert(name.clone());
                }
                if self.returns_twice_seen {
                    self.prog.returns_twice.insert(name.clone());
                }
                if self.no_ssp_seen {
                    self.prog.no_stack_protector.insert(name.clone());
                }
                if let Some(asked) = self.optimize_ssp_seen {
                    self.asks_protector(name.clone(), asked);
                }
                if self.optimize_untyped_seen {
                    self.asks_untyped(name.clone());
                }
                if self.entered_seen {
                    self.prog.entered_elsewhere.insert(name.clone());
                }
                if self.naked_seen {
                    self.prog.naked.insert(name.clone());
                    self.naked_names.insert(name.clone());
                }
                if self.weak_seen {
                    self.weak_decl.insert(id);
                }
                self.note_weak(&name, label.is_some());
                // (The constant-time marks are this function's, `Program::ct_marks`; the
                // names are kept for those who read the sets of names.)
                if self.ct_seen {
                    self.prog.constant_time.insert(name.clone());
                    self.prog.ct_marks.constant_time.insert(id);
                }
                let marks = &mut self.prog.ct_marks;
                for (mark, all, of) in [
                    (MARK_SECRET, &mut self.prog.secret_params, &mut marks.secret_params),
                    (MARK_PUBLIC, &mut self.prog.public_params, &mut marks.public_params),
                ] {
                    if d.secret.iter().any(|&s| s & mark != 0) {
                        let at = || d.secret.iter().enumerate().filter(|p| p.1 & mark != 0).map(|p| p.0);
                        all.entry(name.clone()).or_default().extend(at());
                        of.entry(id).or_default().extend(at());
                    }
                }
                if self.is("{") {
                    // A weak definition and a strong one (a library's default callback and the
                    // program's): the strong one is the function, as the linker makes it, and
                    // the weak one is dropped wherever it comes.  Of two weak ones the first
                    // is kept (the first in the link order wins); two strong ones are an error.
                    let weak = self.weak_decl.contains(&id);
                    if self.prog.funcs[id as usize].body.is_some() {
                        if weak {
                            // (A `naked` on the weak one says nothing of the strong one.)
                            let f = &self.prog.funcs[id as usize];
                            if self.naked_seen && !f.opaque && !f.naked {
                                self.prog.naked.remove(&name);
                                self.naked_names.remove(&name);
                            }
                            self.skip_braces()?;
                            return Ok(());
                        }
                        if self.prog.weak_defs.contains(&id) {
                            self.forget_definition(id);
                        }
                    }
                    if weak {
                        self.prog.weak_defs.insert(id);
                    } else {
                        self.prog.weak_defs.remove(&id);
                    }
                    let start = self.pos;
                    let (nscopes, ntags) = (self.scopes.len(), self.tags.len());
                    // A function written in assembly: `naked`, or nothing but assembly statements
                    // (which then are not ones the front end has a meaning for, see below).
                    let naked = self.naked_names.contains(&name);
                    self.cur_naked = naked;
                    let asm_body = naked || self.body_is_asm();
                    self.in_naked = naked;
                    if naked && self.body_is_asm() {
                        self.asm_text = Some(Some(String::new()));
                    }
                    self.asm_blocks.clear();
                    self.body_at.get_or_insert(self.pos);
                    let parsed = self.func_body(id, &ft, &d);
                    self.in_naked = false;
                    let blocks = std::mem::take(&mut self.asm_blocks);
                    // A naked function that switches stacks and goes on in C.
                    let c_naked = naked && parsed.is_ok() && blocks.first().is_some_and(|b| b.sets_sp);
                    let naked = naked && !c_naked;
                    if c_naked {
                        self.prog.naked.remove(&name);
                    }
                    if parsed.is_ok() {
                        let f = &mut self.prog.funcs[id as usize];
                        f.asm_blocks = blocks;
                        f.naked = c_naked;
                    }
                    if let Some(text) = self.asm_text.take()
                        && parsed.is_ok()
                    {
                        self.prog.funcs[id as usize].asm = text.map(|t| t.into());
                    }
                    if parsed.is_ok() && naked {
                        // No C semantics: the function is verified by identity with its text
                        // (see `verify`), and its callers treat it as defined elsewhere.
                        self.prog.funcs[id as usize].opaque = true;
                    }
                    if let Err(e) = parsed {
                        // Something in the body is beyond the front end.  Keep the rest of the
                        // file: skip the body and remember why this function cannot be verified.
                        if self.prog.funcs[id as usize].body.is_some() {
                            return Err(e);
                        }
                        self.scopes.truncate(nscopes);
                        self.tags.truncate(ntags);
                        self.pos = start;
                        if self.skip_braces().is_err() {
                            return Err(e);
                        }
                        let f = &mut self.prog.funcs[id as usize];
                        f.ty = ft.clone();
                        f.nparams = ft.params.len();
                        f.locals = ft.params.iter().map(|&ty| Local { name: "".into(), ty }).collect();
                        f.loc = d.loc;
                        f.body = Some(Body::default());
                        let file = self.prog.files.get(e.loc.file as usize).cloned().unwrap_or_default();
                        self.prog.funcs[id as usize].unsupported = Some(if asm_body {
                            format!(
                                "assembly: the function is written in assembly and has no C semantics ({file}:{}: {})",
                                e.loc.line, e.msg
                            )
                        } else {
                            format!("{} ({file}:{})", e.msg, e.loc.line)
                        });
                        self.prog.funcs[id as usize].opaque = asm_body;
                        // What the skipped body names (see `Program::unread_names`).
                        let names = unread_names(&self.toks[start..self.pos]);
                        self.prog.unread_names.extend(names);
                    }
                    return Ok(());
                }
            } else {
                if self.alias_seen {
                    // The object is another one, under another name: what is stored in one
                    // is read from the other, which the model, with an object of its own for
                    // each declaration, would not see.
                    return err(
                        d.loc,
                        format!("the attribute alias of the object '{name}' is not modelled"),
                    );
                }
                if spec.is_register {
                    // GNU register variables have no address, storage or
                    // external linkage. Keep ordinary asm labels on globals
                    // (including a real linker symbol called r8) separate.
                    let reg = label
                        .as_deref()
                        .and_then(|s| crate::thumb::assembler::reg_of(&s.to_ascii_lowercase()))
                        .filter(|r| {
                            (4..=11).contains(r)
                                && matches!(self.prog.ty(d.ty), Type::Int { size: 4, .. })
                                && !self.prog.object_is_volatile(d.ty)
                                && !spec.is_atomic
                                && self.secret_seen == 0
                        });
                    // (Whatever its type, the declaration keeps the register for the variable.)
                    if let Some(r) = label
                        .as_deref()
                        .and_then(|s| crate::thumb::assembler::reg_of(&s.to_ascii_lowercase()))
                        .filter(|r| (4..=11).contains(r))
                    {
                        self.file_regs |= 1 << (r - 4);
                    }
                    self.declare(name, Sym::Register(reg, d.ty));
                    if self.eat(",") {
                        continue;
                    }
                    return self.expect(";");
                }
                // Form the composite type before reading the initializer
                // (C11 6.2.7p3-4). A visible bound can leave a zero-filled
                // tail or no room for a string terminator (#303).
                match *self.prog.ty(d.ty) {
                    Type::Array(elem, Some(n)) => {
                        self.file_arrays.insert(name.clone(), (elem, n));
                    }
                    Type::Array(elem, None) => {
                        if let Some(&(prev, n)) = self.file_arrays.get(&name)
                            && self.prog.may_be_compatible_strict(elem, prev, 0)
                        {
                            d.ty = self.prog.intern(Type::Array(elem, Some(n)));
                        }
                    }
                    _ => {}
                }
                self.global_var(&name, label.as_ref(), &d, &spec)?;
                if let Some(Sym::Global(id)) = self.scopes[0].get(&name) {
                    Self::declared_exact(&mut self.global_x, *id, &d.x);
                }
                // (The marks are this object's, `Program::ct_marks`: the one the
                // declaration just read declares.)
                let gid = match self.scopes[0].get(&name) {
                    Some(Sym::Global(id)) => Some(*id),
                    _ => None,
                };
                if self.secret_seen & MARK_SECRET != 0 {
                    self.prog.secret_globals.insert(label.clone().unwrap_or(name.clone()));
                    self.prog.ct_marks.secret_globals.extend(gid);
                }
                if self.secret_seen & MARK_PUBLIC != 0 {
                    self.prog.public_globals.insert(label.clone().unwrap_or(name.clone()));
                    self.prog.ct_marks.public_globals.extend(gid);
                }
                if self.secret_seen & MARK_PTR_PUBLIC != 0 && matches!(self.prog.ty(d.ty), Type::Ptr(_)) {
                    self.prog.public_pointee_globals.insert(label.unwrap_or(name));
                    self.prog.ct_marks.public_pointee_globals.extend(gid);
                }
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect(";")
    }

    /// The type a typedef declares: `d`'s, with the alignment `aligned` asks for where that
    /// is another (`typedef struct {...} T __attribute__((aligned(1)));`).  GCC documents
    /// that `aligned` on a typedef can both increase and decrease the alignment, and gives
    /// the type nothing else (the members, their offsets and `sizeof` are those of the
    /// structure; clang does the same): see [`Program::aligned_of`].  The attributes that
    /// count are those of the declaration's specifiers and of this declarator, not the ones
    /// after a structure's closing brace, which belong to the structure (and only increase
    /// its alignment, see `record_spec1`).
    ///
    /// A structure, union or array type is given the alignment; for an array only a greater
    /// one (a lesser alignment of the array would not be that of its elements, which an
    /// access to one relies on).  The alignment of a scalar or pointer type, or of a
    /// qualified type, is not modelled: their values and conversions are compared by type in
    /// the model, which a variant of them would not be.  The typedef is then declared with a
    /// type of its own that nothing else has, and what names it is refused (the function
    /// whose body does; the unit where a declaration outside functions does): a typedef that
    /// nothing uses changes nothing.
    ///
    /// A typedef with the attribute `may_alias` (in the specifiers or on this declarator)
    /// names the `may_alias` variant of the type: see [`Program::may_alias_of`].
    fn typedef_type(&mut self, d: &Declarator) -> Res<TypeId> {
        let ty = self.typedef_aligned(d)?;
        if std::mem::take(&mut self.may_alias_pending) == 0 || self.unmodelled_typedefs.contains_key(&ty) {
            return Ok(ty);
        }
        Ok(self.prog.may_alias_of(ty, self.may_alias_std))
    }

    fn typedef_aligned(&mut self, d: &Declarator) -> Res<TypeId> {
        if self.aligned == 0 || self.aligned == self.prog.align_of(d.ty) {
            return Ok(d.ty);
        }
        let ok = !self.prog.is_volatile(d.ty)
            && !self.prog.is_atomic(d.ty)
            && self.aligned.is_power_of_two()
            && match self.prog.ty(d.ty) {
                Type::Record(_) => self.prog.size_of(d.ty).is_some(),
                Type::Array(..) => self.aligned > self.prog.align_of(d.ty),
                _ => false,
            };
        if !ok {
            let t = self.prog.distinct_copy(d.ty);
            self.unmodelled_typedefs.insert(
                t,
                format!(
                    "the attribute aligned({}) of a typedef of this type is not modelled: it changes the layout of what holds the type",
                    self.aligned
                ),
            );
            return Ok(t);
        }
        Ok(self.prog.aligned_of(d.ty, self.aligned))
    }

    /// Skip a brace-enclosed body.
    fn skip_braces(&mut self) -> Res<()> {
        let mut depth = 0usize;
        loop {
            if self.is("{") {
                depth += 1;
            } else if self.is("}") {
                depth -= 1;
            } else if matches!(self.tok().tok, Tok::Eof) {
                return err(self.loc(), "unterminated function body");
            }
            self.pos += 1;
            if depth == 0 {
                return Ok(());
            }
        }
    }

    /// Drop the (weak) definition of function `id`, which a strong one replaces.
    fn forget_definition(&mut self, id: u32) {
        let f = &mut self.prog.funcs[id as usize];
        f.body = None;
        f.unsupported = None;
        f.opaque = false;
        f.asm = None;
        f.asm_blocks = Vec::new();
        f.naked = false;
        f.variadic_def = false;
        f.locals = Vec::new();
        f.nparams = 0;
        let name = f.name.clone();
        // (Unless the strong definition says `naked` itself.)
        if !self.naked_seen {
            self.prog.naked.remove(&name);
            self.naked_names.remove(&name);
        }
        let p = &mut *self.prog;
        p.cov_dropped
            .extend((0..p.cov_info.len() as u32).filter(|&c| p.cov_info[c as usize].0 == id));
    }

    /// Declare function `name` (C's name, in scope), defined or referred to as symbol `label`
    /// when it has an asm label (else as `name`): the symbol is its identity across units.
    fn declare_func(
        &mut self,
        name: &Rc<str>,
        label: Option<&Rc<str>>,
        ft: Rc<FuncType>,
        spec: &Spec,
        loc: Loc,
    ) -> u32 {
        let sym = label.unwrap_or(name);
        // An inline definition never provides the external function, and every translation
        // unit may have its own: it is a function local to this unit that takes the place of
        // the external one here.  That is `extern inline __attribute__((gnu_inline))`, and in
        // C99 a function whose declarations in the unit all say `inline` without `extern`.
        let declared_plain = matches!(self.lookup(name), Some(Sym::Func(id))
            if !self.prog.funcs[*id as usize].is_static);
        let local_inline = spec.is_inline
            && !spec.is_static
            && if self.gnu_inline_seen {
                spec.is_extern
            } else {
                !spec.is_extern && !declared_plain
            };
        let spec = &Spec {
            is_static: spec.is_static || local_inline,
            ..*spec
        };
        let in_scope = match self.lookup(name) {
            Some(Sym::Func(id)) => Some(*id),
            _ => None,
        };
        // A later declaration that is not an inline definition itself.
        if let Some(id) = in_scope
            && !local_inline
            && !spec.is_static
            && let Some(&gnu) = self.local_inlines.get(&id)
        {
            self.local_inlines.remove(&id);
            if gnu {
                // The real definition (or declaration) of the function: the external one.
                self.scopes[0].remove(name);
            } else if spec.is_extern || !spec.is_inline {
                // C99: the unit provides the external definition after all.
                self.prog.funcs[id as usize].is_static = false;
            } else {
                self.local_inlines.insert(id, gnu);
            }
        }
        let existing = match self.lookup(name) {
            Some(Sym::Func(id)) if local_inline && !self.prog.funcs[*id as usize].is_static => None,
            Some(Sym::Func(id)) => Some(*id),
            _ if !spec.is_static => match self.externs.get(sym) {
                Some(Sym::Func(id)) => Some(*id),
                _ => None,
            },
            _ => None,
        };
        let seen = ft.clone();
        let id = match existing {
            Some(id) => {
                check_declared_return(self.prog, id, ft.ret, loc);
                if let Some(l) = label
                    && self.prog.funcs[id as usize].name != *l
                {
                    // (What a pragma said of it under its first name is said of the function.)
                    let old = std::mem::replace(&mut self.prog.funcs[id as usize].name, l.clone());
                    for (_, asked) in self.prog.optimize_ssp.remove(&old).unwrap_or_default() {
                        self.asks_protector(l.clone(), asked);
                    }
                    if let Some(units) = self.prog.optimize_untyped.remove(&old) {
                        self.prog.optimize_untyped.entry(l.clone()).or_default().extend(units);
                    }
                }
                let f = &mut self.prog.funcs[id as usize];
                if (!f.ty.proto || ft.proto) && f.body.is_none() {
                    f.ty = ft;
                }
                f.is_inline |= spec.is_inline;
                id
            }
            None => {
                let id = self.prog.funcs.len() as u32;
                self.prog
                    .funcs
                    .push(Func::declaration(sym.clone(), ft, spec.is_static, spec.is_inline, loc));
                id
            }
        };
        if local_inline {
            self.local_inlines.insert(id, self.gnu_inline_seen);
        }
        // (A declaration without a prototype adds nothing to one with.)
        if !self.decl_ty.get(&id).is_some_and(|old| old.proto && !seen.proto) {
            self.decl_ty.insert(id, seen);
        }
        self.note(name);
        self.scopes[0].insert(name.clone(), Sym::Func(id));
        if !self.prog.funcs[id as usize].is_static {
            let sym = self.prog.funcs[id as usize].name.clone();
            self.externs.insert(sym, Sym::Func(id));
        }
        id
    }

    /// The declaration being read of the object or function `sym` (its symbol; `labelled`:
    /// named by an asm label) is one that leaves its address possibly null: see
    /// `Program::weak_syms`.
    fn note_weak(&mut self, sym: &Rc<str>, labelled: bool) {
        if self.weak_sym_seen || labelled {
            self.prog.weak_syms.insert(sym.clone());
        }
    }

    /// An array expression decays to the address of its first element,
    /// even when another unit declares the symbol as a pointer (#231).
    /// Leave compatible arrays to the normal completion rules, including
    /// an initializer that supplies the bound of an unsized declaration.
    fn object_view(&mut self, id: u32, ty: TypeId) {
        let p = &self.prog;
        let shared = p.globals[id as usize].ty;
        if p.is_scalar(ty) || (matches!(p.ty(ty), Type::Array(..)) && !p.may_be_compatible_strict(ty, shared, 0)) {
            self.gdecl_ty.insert(id, ty);
        }
    }

    /// Declare global `name`, the symbol `label` when it has an asm label (as for functions).
    fn global_var(&mut self, name: &Rc<str>, label: Option<&Rc<str>>, d: &Declarator, spec: &Spec) -> Res<()> {
        let sym = label.unwrap_or(name);
        let existing = match self.scopes[0].get(name) {
            Some(Sym::Global(id)) => Some(*id),
            _ if !spec.is_static => match self.externs.get(sym) {
                Some(Sym::Global(id)) => Some(*id),
                _ => None,
            },
            _ => None,
        };
        let id = match existing {
            Some(id) => {
                if let Some(l) = label {
                    self.prog.globals[id as usize].name = l.clone();
                }
                id
            }
            None => {
                let id = self.prog.globals.len() as u32;
                self.prog.globals.push(Global {
                    name: sym.clone(),
                    ty: d.ty,
                    is_static: spec.is_static,
                    is_local_static: false,
                    is_const: d.is_const,
                    is_volatile: self.prog.object_is_volatile(d.ty),
                    defined: false,
                    init: None,
                    loc: d.loc,
                    literal: false,
                });
                id
            }
        };
        self.note(name);
        self.scopes[0].insert(name.clone(), Sym::Global(id));
        if self.pinned_seen || label.is_some() {
            self.prog.pinned.insert(id);
        }
        let sym = self.prog.globals[id as usize].name.clone();
        self.note_weak(&sym, label.is_some());
        self.object_view(id, d.ty);
        if !self.prog.globals[id as usize].is_static {
            let sym = self.prog.globals[id as usize].name.clone();
            self.externs.insert(sym, Sym::Global(id));
        }
        // A later declaration may complete an array type.
        if self.prog.size_of(self.prog.globals[id as usize].ty).is_none() {
            self.prog.globals[id as usize].ty = d.ty;
        }
        let init = self.eat("=");
        if init || !spec.is_extern {
            let ty = if init { self.global_init(id, d.ty)? } else { d.ty };
            // The definition owns the storage. In particular, an extern
            // array of constant pointers cannot freeze a writable pointer
            // defined in another unit. Preserve an already completed array.
            let complete = self.prog.size_of(ty).is_some();
            let volatile = self.prog.object_is_volatile(ty);
            let g = &mut self.prog.globals[id as usize];
            if init || !g.defined {
                if complete {
                    g.ty = ty;
                }
                g.is_const = d.is_const;
                g.is_volatile = volatile;
                g.loc = d.loc;
                self.gdecl_ty.remove(&id);
            }
            g.defined = true;
        }
        Ok(())
    }

    /// Parse an initializer for global `id`; returns the (possibly completed) type.
    fn global_init(&mut self, id: u32, ty: TypeId) -> Res<TypeId> {
        let loc = self.loc();
        let mut items = Vec::new();
        let ty = self.initializer(ty, 0, &mut items, true)?;
        self.static_init(id, ty, items, loc)?;
        Ok(ty)
    }

    /// Set the initial contents of static object `id` of (complete) type `ty` from its
    /// initializer `items`.
    fn static_init(&mut self, id: u32, ty: TypeId, items: Vec<(u32, Expr)>, loc: Loc) -> Res<()> {
        let Some(size) = self.prog.size_of(ty) else {
            return err(loc, "initializer for incomplete type");
        };
        // The initializer of a flexible array member extends the object past its type's size.
        let extent = items
            .iter()
            .filter(|(_, e)| !matches!(e.kind, EK::Bits(..)))
            .map(|(off, e)| off + self.prog.size_of(e.ty).unwrap_or(4))
            .fold(size, u32::max);
        let mut init = Init {
            bytes: vec![0; extent as usize],
            relocs: Vec::new(),
        };
        self.init_fold = true;
        let r = self.init_items(items, &mut init);
        self.init_fold = false;
        r?;
        self.prog.globals[id as usize].init = Some(init);
        Ok(())
    }

    /// The bytes and relocations of a static object's initializer `items`.
    fn init_items(&mut self, items: Vec<(u32, Expr)>, init: &mut Init) -> Res<()> {
        for (off, e) in items {
            if let EK::Bits(v, bit, w) = &e.kind {
                let Some(v) = self.fold(v) else {
                    return err(e.loc, "initializer element is not a compile-time constant");
                };
                for i in 0..*w as usize {
                    let pos = off as usize * 8 + *bit as usize + i;
                    if let Some(b) = init.bytes.get_mut(pos / 8) {
                        *b = *b & !(1 << (pos % 8)) | (((v >> i) & 1) as u8) << (pos % 8);
                    }
                }
                continue;
            }
            if let Type::Record(_) = self.prog.ty(e.ty) {
                // A compound literal outside functions as the initializer of a structure (GNU
                // C: `static const T x = (const T){...};`, Trezor's `OPTIGA_META_VALUE`): the
                // literal's contents, as GCC initializes the object with them.  Its own
                // initializer is constant: it is a static object's.
                if let EK::Load(l) = &e.kind
                    && let EK::Global(g) = l.kind
                    && let Some(lit) = (self.prog.globals.get(g as usize)).filter(|g| g.literal)
                    && let Some(li) = &lit.init
                {
                    let size = self.prog.size_of(e.ty).unwrap_or(0) as usize;
                    let (o, end) = (off as usize, (off as usize + size).min(init.bytes.len()));
                    let src = &li.bytes[..li.bytes.len().min(end - o)];
                    init.bytes[o..o + src.len()].copy_from_slice(src);
                    init.bytes[o + src.len()..end].fill(0);
                    init.relocs.retain(|r| r.0 as usize + 4 <= o || r.0 as usize >= end);
                    let moved: Vec<_> = (li.relocs.iter()).map(|(ro, t, a)| (ro + off, t.clone(), *a)).collect();
                    init.relocs.extend(moved);
                    continue;
                }
                return err(e.loc, "initializer element is not a compile-time constant");
            }
            let sz = self.prog.size_of(e.ty).unwrap_or(4) as usize;
            // A later initializer of the same element overrides an earlier one
            // (`{ [0 ... 3] = &&a, [1] = &&b }`): an address stored there before is gone.
            init.relocs
                .retain(|r| r.0 as usize + 4 <= off as usize || r.0 as usize >= off as usize + sz);
            if let Some(v) = self.fold(&e) {
                let end = (off as usize + sz).min(init.bytes.len());
                for (i, b) in init.bytes[off as usize..end].iter_mut().enumerate() {
                    *b = (v >> (8 * i)) as u8;
                }
            } else if let Some((sym, add)) = self.fold_addr(&e) {
                init.relocs.push((off, sym, add));
            } else {
                return err(e.loc, "initializer element is not a compile-time constant");
            }
        }
        Ok(())
    }

    /// Parse an initializer for an object of type `ty` at `off`, appending scalar stores.
    /// Returns the type, completed if it was an array of unknown size.
    fn initializer(&mut self, ty: TypeId, off: u32, items: &mut Vec<(u32, Expr)>, top: bool) -> Res<TypeId> {
        self.nested()?;
        let loc = self.loc();
        match self.prog.ty(ty).clone() {
            Type::Array(elem, len) => {
                let esize = match self.prog.size_of(elem) {
                    Some(s) => s,
                    None => return err(loc, "array of incomplete type"),
                };
                // String literal initialising a char array.
                let narrow = |t: &Tok| matches!(t, Tok::Str(_) | Tok::U8Str(_));
                let braced_str = esize == 1 && self.is("{") && self.string_init_at(1, narrow).is_some();
                if esize == 1 && (self.string_init_at(0, narrow).is_some() || braced_str) {
                    if braced_str {
                        self.pos += 1;
                    }
                    let parens = self.string_init_at(0, narrow).unwrap_or(0);
                    self.pos += parens;
                    let s = self.string_literal();
                    for _ in 0..parens {
                        self.expect(")")?;
                    }
                    if braced_str {
                        self.eat(",");
                        self.expect("}")?;
                    }
                    let n = len.unwrap_or(s.len() as u32 + 1);
                    // (Only the bytes that are not zero are stored.)
                    let whole = self.prog.intern(Type::Array(elem, Some(n)));
                    self.reinit(whole, off, items, loc);
                    for (i, &b) in s.iter().enumerate().take(n as usize) {
                        if b != 0 {
                            items.push((
                                off + i as u32,
                                Expr {
                                    kind: EK::Const(b as u64),
                                    ty: UCHAR,
                                    loc,
                                },
                            ));
                        }
                    }
                    return Ok(self.prog.intern(Type::Array(elem, Some(n))));
                }
                // Wide string literal (`u"..."`, `U"..."`, `L"..."`) initialising an array of its
                // code units (C11 6.7.9p15): optionally braced, adjacent literals concatenated.
                let wide = |t: &Tok| match t {
                    Tok::WStr(_, u) => *u as u32 == esize,
                    Tok::UStr(_) => esize == 4,
                    _ => false,
                };
                let braced_w = self.is("{") && self.string_init_at(1, wide).is_some();
                if braced_w || self.string_init_at(0, wide).is_some() {
                    if braced_w {
                        self.pos += 1;
                    }
                    let parens = self.string_init_at(0, wide).unwrap_or(0);
                    self.pos += parens;
                    let mut units = Vec::new();
                    loop {
                        let b = match &self.tok().tok {
                            Tok::WStr(b, u) if *u as u32 == esize => b,
                            Tok::UStr(b) if esize == 4 => b,
                            Tok::WStr(..) | Tok::UStr(_) => {
                                return err(loc, "concatenation of different kinds of wide string");
                            }
                            _ => break,
                        };
                        units.extend(
                            b.chunks(esize as usize)
                                .map(|c| c.iter().rev().fold(0u64, |v, &x| v << 8 | x as u64)),
                        );
                        self.pos += 1;
                    }
                    for _ in 0..parens {
                        self.expect(")")?;
                    }
                    if braced_w {
                        self.eat(",");
                        self.expect("}")?;
                    }
                    let n = len.unwrap_or(units.len() as u32 + 1);
                    let whole = self.prog.intern(Type::Array(elem, Some(n)));
                    self.reinit(whole, off, items, loc);
                    for (i, &v) in units.iter().enumerate().take(n as usize) {
                        if v != 0 {
                            items.push((
                                off + i as u32 * esize,
                                Expr {
                                    kind: EK::Const(v),
                                    ty: elem,
                                    loc,
                                },
                            ));
                        }
                    }
                    return Ok(self.prog.intern(Type::Array(elem, Some(n))));
                }
                let braces = self.eat("{");
                if !braces && top {
                    return err(loc, "array initializer must be brace-enclosed");
                }
                if braces && len.is_some() {
                    self.reinit(ty, off, items, loc);
                }
                let max = self.array_list(elem, len, off, items, braces, 0, false)?;
                if braces {
                    self.expect("}")?;
                }
                Ok(self.prog.intern(Type::Array(elem, Some(len.unwrap_or(max)))))
            }
            Type::Record(r) => {
                if !self.is("{") {
                    // Either a struct-valued expression (locals) or brace elision.
                    let save = self.pos;
                    let e = self.assign()?;
                    if self.same_record(e.ty, ty) {
                        let e = self.rval(e);
                        items.push((off, e));
                        return Ok(ty);
                    }
                    if top {
                        return err(loc, "invalid initializer");
                    }
                    self.pos = save;
                }
                let braces = self.eat("{");
                if braces {
                    self.reinit(ty, off, items, loc);
                }
                self.record_list(r, off, items, braces, 0, false)?;
                if braces {
                    self.expect("}")?;
                }
                Ok(ty)
            }
            _ => {
                let braces = self.eat("{");
                let e = self.assign()?;
                let e = self.conv(e, self.prog.unqual(ty));
                if braces {
                    self.eat(",");
                    self.expect("}")?;
                }
                items.push((off, e));
                Ok(ty)
            }
        }
    }

    /// Whether the tokens `n` ahead are a string literal that is a whole initializer, made of
    /// tokens `first` accepts: adjacent literals (concatenated), in any number of
    /// parentheses, followed by the end of the initializer (`,`, `}` or `;`).  Returns the
    /// number of parentheses around it.  A parenthesised string literal initialises a
    /// character array as the bare literal does: GCC and clang both accept `char s[] =
    /// ("abc");` and `{ ("abc") }` as an extension (GCC warns only under `-pedantic`), size
    /// and zero padding included.  A literal that is only the start of an expression
    /// (`("abc")[0]`, `"abc" + 1`) is not the initializer of the array, and is left to the
    /// expression parser, as the compilers read it.
    fn string_init_at(&self, n: usize, first: impl Fn(&Tok) -> bool) -> Option<usize> {
        let mut i = n;
        while self.peek_at(i).is_punct("(") {
            i += 1;
        }
        let parens = i - n;
        if !first(&self.peek_at(i).tok) {
            return None;
        }
        while first(&self.peek_at(i).tok) {
            i += 1;
        }
        for _ in 0..parens {
            if !self.peek_at(i).is_punct(")") {
                return None;
            }
            i += 1;
        }
        let end = self.peek_at(i);
        (end.is_punct(",") || end.is_punct("}") || end.is_punct(";")).then_some(parens)
    }

    /// The same structure type, or the same structure as another translation unit declared
    /// it (each unit reads the headers afresh; a function defined in one unit keeps the
    /// types of that unit).
    fn same_record(&self, a: TypeId, b: TypeId) -> bool {
        let (a, b) = (self.prog.unqual(a), self.prog.unqual(b));
        if a == b {
            return true;
        }
        let (Type::Record(ra), Type::Record(rb)) = (self.prog.ty(a), self.prog.ty(b)) else {
            return false;
        };
        // (A typedef's variant of the structure with another alignment is the structure.)
        if ra == rb {
            return true;
        }
        let (ra, rb) = (&self.prog.records[*ra as usize], &self.prog.records[*rb as usize]);
        ra.name.is_some()
            && ra.name == rb.name
            && ra.is_union == rb.is_union
            && ra.size == rb.size
            && ra.fields.len() == rb.fields.len()
            && ra
                .fields
                .iter()
                .zip(&rb.fields)
                .all(|(x, y)| x.name == y.name && x.offset == y.offset)
    }

    /// A brace-enclosed initializer (or a string literal) for the sub-object of type `ty` at
    /// `off` initializes all of it (C11 6.7.9p19-21), whatever an earlier initializer of the
    /// same list stored there: `{ .s = {1, 2, 3}, .s = {4} }` leaves `s` as `{4, 0, 0}`, as GCC
    /// and clang do.  When an earlier item overlaps the sub-object, its bytes (padding apart,
    /// which no initializer gives a value) are cleared first.  The earlier items stay, and are
    /// still evaluated (an initializer that is overridden may or may not be evaluated,
    /// 6.7.9p19 footnote: GCC evaluates it).
    fn reinit(&mut self, ty: TypeId, off: u32, items: &mut Vec<(u32, Expr)>, loc: Loc) {
        let Some(size) = self.prog.size_of(ty) else { return };
        let p = &self.prog;
        let end = off + size;
        let overlaps = |(o, e): &(u32, Expr)| *o < end && off < o + p.size_of(e.ty).unwrap_or(0).max(1);
        if !items.iter().any(overlaps) {
            return;
        }
        let mut data = vec![true; size as usize];
        for (o, n) in self.prog.padding(ty) {
            data[o as usize..(o + n) as usize].fill(false);
        }
        for (i, _) in data.iter().enumerate().filter(|x| *x.1) {
            items.push((off + i as u32, self.konst(0, UCHAR, loc)));
        }
    }

    /// After an element of a list without its own braces (brace elision, or the elements
    /// that follow a designation in the sub-aggregate it designates), at a `,`: the next
    /// initializer is not this list's but its enclosing list's, if it is a designator (which
    /// designates a member or element of the enclosing brace-enclosed list's object) or the
    /// closing brace.
    fn elided_list_ends(&self) -> bool {
        let next = self.peek_at(1);
        next.is_punct("}") || next.is_punct(".") || next.is_punct("[")
    }

    /// The initializers of the elements of an array of `len` elements of type `elem` at `off`,
    /// from element `idx`: a whole brace-enclosed list when `braces`, else as many elements as
    /// the list gives before the array is complete (or one, if its size is not known), it
    /// reaches a designator or its end.  With `resumed`, element `idx - 1` has just been
    /// initialized by a designation and the next initializer, if any, comes after a comma.
    /// Returns one past the highest element initialized.
    #[allow(clippy::too_many_arguments)]
    fn array_list(
        &mut self,
        elem: TypeId,
        len: Option<u32>,
        off: u32,
        items: &mut Vec<(u32, Expr)>,
        braces: bool,
        mut idx: u32,
        resumed: bool,
    ) -> Res<u32> {
        let Some(esize) = self.prog.size_of(elem) else {
            return err(self.loc(), "array of incomplete type");
        };
        let mut max = idx;
        let mut first = !resumed;
        loop {
            if !first {
                if !self.is(",") {
                    break;
                }
                if !braces && (len.is_none_or(|n| idx >= n) || self.elided_list_ends()) {
                    break;
                }
                self.pos += 1;
            }
            first = false;
            if braces && self.is("}") {
                break;
            }
            if !braces && len.is_some_and(|n| idx >= n) {
                break;
            }
            let mut last = None;
            let mut designated = false;
            if braces && self.eat("[") {
                idx = self.const_expr()? as u32;
                if self.eat("...") {
                    // GNU range designator: the same initializer for every index.
                    last = Some(self.const_expr()? as u32);
                }
                self.expect("]")?;
                designated = true;
            }
            let last = last.unwrap_or(idx);
            if last < idx || len.is_some_and(|n| last >= n) {
                return err(self.loc(), "excess elements in array initializer");
            }
            let start = self.pos;
            for i in idx..=last {
                self.pos = start;
                if designated {
                    self.designated_rest(elem, off + i * esize, items)?;
                } else {
                    self.initializer(elem, off + i * esize, items, false)?;
                }
            }
            idx = last + 1;
            max = max.max(idx);
        }
        Ok(max)
    }

    /// The initializers of the members of structure or union `r` at `off`, from field `idx`
    /// (of the flattened `fields`), as `array_list` for an array.  In a union, a list without
    /// braces initializes one member.
    fn record_list(
        &mut self,
        r: u32,
        off: u32,
        items: &mut Vec<(u32, Expr)>,
        braces: bool,
        mut idx: usize,
        resumed: bool,
    ) -> Res<()> {
        let rec = self.prog.records[r as usize].clone();
        let mut first = !resumed;
        loop {
            if !first {
                if !self.is(",") {
                    break;
                }
                if !braces && (rec.is_union || idx >= rec.fields.len() || self.elided_list_ends()) {
                    break;
                }
                self.pos += 1;
            }
            first = false;
            if braces && self.is("}") {
                break;
            }
            let mut designated = false;
            if braces && self.is(".") {
                self.pos += 1;
                let name = self.ident()?;
                match rec.fields.iter().position(|f| f.name == name) {
                    Some(i) => idx = i,
                    None => return err(self.loc(), format!("no member named {name}")),
                }
                if self.is(".") || self.is("[") {
                    // Nested designator: `.a.b = x`, `.a[2] = x` (and the initializers after
                    // it that are `a`'s).
                    let f = rec.fields[idx].clone();
                    if f.bits.is_some() {
                        return err(self.loc(), "designator inside a bit-field");
                    }
                    self.designated_rest(f.ty, off + f.offset, items)?;
                    idx = rec.after_field(idx);
                    continue;
                }
                self.expect("=")?;
                designated = true;
            }
            // An anonymous structure or union member is one member of this one, its
            // members flattened into `fields`: without a designator it takes an
            // initializer of its own (braced, or by brace elision: one for each
            // member of a structure, one for the first of a union), as GCC does.
            if !designated && let Some(g) = rec.anon_at(idx) {
                let a = &rec.anon[g];
                self.initializer(a.ty, off + a.offset, items, false)?;
                idx = rec.after_anon(g);
                continue;
            }
            let Some(f) = rec.fields.get(idx).cloned() else {
                if braces {
                    return err(self.loc(), "excess elements in struct initializer");
                }
                break;
            };
            self.member_init(&f, off, items)?;
            idx = rec.after_field(idx);
        }
        Ok(())
    }

    /// The initializer of member `f` of the structure or union at `off`.
    fn member_init(&mut self, f: &Field, off: u32, items: &mut Vec<(u32, Expr)>) -> Res<()> {
        match f.bits {
            Some((bit, w)) => {
                let braces = self.eat("{");
                let e = self.assign()?;
                let e = self.conv(e, self.prog.unqual(f.ty));
                if braces {
                    self.eat(",");
                    self.expect("}")?;
                }
                let (ty, loc) = (e.ty, e.loc);
                items.push((
                    off + f.offset,
                    Expr {
                        kind: EK::Bits(Box::new(e), bit, w),
                        ty,
                        loc,
                    },
                ));
            }
            None => {
                self.initializer(f.ty, off + f.offset, items, false)?;
            }
        }
        Ok(())
    }

    /// The rest of a designation after its first designator, for the sub-object of type `ty`
    /// at `off` that designator designates: more designators, then `=` and the initializer of
    /// the designated sub-object.  A designator that reaches inside the sub-object makes it
    /// the current object of the initializers that follow (C11 6.7.9p17, 6.7.9p20): they
    /// initialize the next members (elements) of the sub-object, in order, until it is
    /// complete or a designator or the end of the list is reached (`{ .s.b = 1, 2, 3 }` is `s.b
    /// = 1, s.c = 2` and then the member after `s`), as GCC and clang read it.
    fn designated_rest(&mut self, ty: TypeId, off: u32, items: &mut Vec<(u32, Expr)>) -> Res<TypeId> {
        let loc = self.loc();
        if self.eat("[") {
            let Type::Array(elem, len) = *self.prog.ty(ty) else {
                return err(loc, "array designator for a non-array");
            };
            let Some(esize) = self.prog.size_of(elem) else {
                return err(loc, "array of incomplete type");
            };
            let idx = self.const_expr()? as u32;
            self.expect("]")?;
            if len.is_some_and(|n| idx >= n) {
                return err(loc, "array designator out of range");
            }
            self.designated_rest(elem, off + idx * esize, items)?;
            self.array_list(elem, len, off, items, false, idx + 1, true)?;
            return Ok(ty);
        }
        if self.eat(".") {
            let Type::Record(r) = *self.prog.ty(ty) else {
                return err(loc, "member designator for a non-structure");
            };
            let name = self.ident()?;
            let rec = &self.prog.records[r as usize];
            let Some(idx) = rec.fields.iter().position(|f| f.name == name) else {
                return err(loc, format!("no member named {name}"));
            };
            let f = rec.fields[idx].clone();
            let next = rec.after_field(idx);
            if f.bits.is_some() {
                // A bit-field (`.flags.a = x`): no designator can go further.
                self.expect("=")?;
                self.member_init(&f, off, items)?;
            } else {
                self.designated_rest(f.ty, off + f.offset, items)?;
            }
            self.record_list(r, off, items, false, next, true)?;
            return Ok(ty);
        }
        self.expect("=")?;
        self.initializer(ty, off, items, false)
    }

    /// A row keeps its byte size even when the variables in its bound change.
    fn row_size(&mut self, ty: TypeId, loc: Loc) -> Option<Expr> {
        let &var = self.row_sizes.get(&ty)?;
        Some(self.rval(Expr {
            kind: EK::Local(var),
            ty: UINT,
            loc,
        }))
    }

    /// C11 6.7.6.3p7, 6.9.1p10: an array parameter adjusts to a pointer
    /// to its first element. Evaluate bounds in the definition, capturing
    /// the size of every variable row behind that pointer (#216).
    fn param_rows(&mut self, ty: TypeId, adjusted: bool, init: &mut Vec<Stmt>) -> Res<()> {
        let (elem, count) = match *self.prog.ty(ty) {
            Type::Ptr(to) => return self.param_rows(to, false, init),
            Type::Array(elem, count) => (elem, count),
            _ => return Ok(()),
        };
        self.param_rows(elem, false, init)?;
        let bound = if let Some(&start) = self.param_bounds.get(&ty) {
            let body = std::mem::replace(&mut self.pos, start);
            let e = self.assign()?;
            self.expect("]")?;
            self.pos = body;
            let e = self.rval(e);
            if !self.prog.is_integer(e.ty) {
                return err(e.loc, "array bound is not an integer");
            }
            Some(e)
        } else {
            None
        };
        if adjusted {
            // The outermost bound contributes no factor to the stride.
            if let Some(e) = bound
                && !matches!(&e.kind, EK::Load(l) if matches!(l.kind, EK::Local(_)) && !self.prog.is_volatile(l.ty))
            {
                init.push(Stmt {
                    loc: e.loc,
                    kind: SK::Expr(e),
                });
            }
            return Ok(());
        }
        let loc = bound.as_ref().map_or_else(|| self.loc(), |e| e.loc);
        let row = self.row_size(elem, loc);
        if bound.is_none() && row.is_none() {
            return Ok(());
        }
        let n = match (bound, count) {
            (Some(e), _) => self.conv(e, UINT),
            (_, Some(n)) => self.konst(n as u64, UINT, loc),
            _ => return err(loc, "variable row of unknown length"),
        };
        let scale = match (row, self.prog.size_of(elem)) {
            (Some(e), _) => e,
            (_, Some(s)) => self.konst(s as u64, UINT, loc),
            _ => return err(loc, "variable row with incomplete element type"),
        };
        let bytes = self.binop("*", n, scale, loc)?;
        let var = self.locals.len() as u32;
        self.locals.push(Local {
            name: "<row-size>".into(),
            ty: UINT,
        });
        init.push(Stmt {
            loc,
            kind: SK::Init {
                var,
                zero: false,
                items: vec![(0, bytes)],
            },
        });
        self.row_sizes.insert(ty, var);
        Ok(())
    }

    fn func_body(&mut self, id: u32, ft: &Rc<FuncType>, d: &Declarator) -> Res<()> {
        if self.prog.funcs[id as usize].body.is_some() {
            return err(d.loc, format!("redefinition of {}", self.prog.funcs[id as usize].name));
        }
        // This definition supplies the return type even if earlier
        // declarations disagreed (see `check_declared_return`).
        self.prog.funcs[id as usize].return_conflict = None;
        self.prog.funcs[id as usize].variadic_def = ft.variadic;
        self.locals = Vec::new();
        self.local_x.clear();
        self.field_values.clear();
        self.auto_filled.clear();
        self.prog.stmt_exprs.clear();
        self.literal_locals.clear();
        self.vla_sizes.clear();
        self.row_sizes.clear();
        self.param_scope.clear();
        self.vla_live.clear();
        (self.vla_total, self.in_params, self.vla_ok, self.vla_dim) = (0, 0, false, None);
        self.local_regs.clear();
        self.uses_entry_reg = false;
        self.nested.clear();
        self.cleanup = Cleanups::default();
        self.cur_ret = ft.ret;
        self.cur_fn = id;
        self.cur_fn_name = self.prog.funcs[id as usize].name.clone();
        self.enter();
        for (i, &pty) in ft.params.iter().enumerate() {
            let name: Rc<str> = d
                .params
                .get(i)
                .and_then(|p| p.name.clone())
                .unwrap_or_else(|| "".into());
            // (An old-style definition declares the types after the list: not followed.)
            if let Some(p) = d.params.get(i).filter(|_| !self.knr_types.contains_key(&name)) {
                self.local_x.insert(i as u32, p.x.clone().adjusted());
            }
            let pty = self.knr_types.get(&name).copied().unwrap_or(pty);
            self.locals.push(Local {
                name: name.clone(),
                ty: pty,
            });
            if d.restrict.get(i) == Some(&true) && self.prog.is_ptr(pty) {
                self.prog.restrict_params.insert((id, i as u32));
            }
        }
        // Reserve the parameter slots first so hidden locals do not change
        // their indices. Each bound sees only the preceding declarations.
        let mut entry = Vec::new();
        for (i, p) in d.params.iter().enumerate() {
            self.param_rows(p.declared, true, &mut entry)?;
            if let Some(name) = &p.name {
                self.declare(name.clone(), Sym::Local(i as u32));
            }
        }
        let loc = self.loc();
        let mut body = self.block()?;
        if !entry.is_empty()
            && let SK::Block(stmts) = &mut body
        {
            stmts.splice(..0, entry);
        }
        self.leave();
        let f = &mut self.prog.funcs[id as usize];
        f.ty = ft.clone();
        f.nparams = ft.params.len();
        f.locals = std::mem::take(&mut self.locals);
        f.auto_filled = std::mem::take(&mut self.auto_filled);
        f.nested = (self.nested.drain(..).flatten()).map(|n| n.name).collect();
        f.loc = d.loc;
        // Only discard the individual statements once we know the entire
        // body can be verified as one piece of assembly text.
        let body = if matches!(self.asm_text, Some(Some(_))) {
            SK::Block(Vec::new())
        } else {
            body
        };
        let mut cfg = super::lower::lower(self.prog, id, &Stmt { kind: body, loc })?;
        self.prog.register_inputs.remove(&id);
        fn uses(e: &Expr, test: fn(&EK) -> bool) -> bool {
            test(&e.kind) || e.children().into_iter().any(|child| uses(child, test))
        }
        let call_or_asm = |e: &Expr| uses(e, |k| matches!(k, EK::Call(..) | EK::Asm(_) | EK::AsmBlock(_)));
        if self.uses_entry_reg {
            // Inspect the lowered body. A name in sizeof or a discarded
            // branch need not turn into an implicit register input.
            if cfg.exprs().any(|e| uses(e, |k| matches!(k, EK::EntryReg(_)))) {
                self.prog.register_inputs.insert(id);
                if cfg.exprs().any(call_or_asm) {
                    return err(loc, "file-scope register variable with calls or inline assembly");
                }
            }
        }
        // A single move at entry can explicitly read a saved register without
        // declaring a variable for it. Use the same input and call checks as
        // for a GNU register variable, without reserving it in the caller.
        if !self.cur_naked
            && let Some(first) = cfg.blocks[0].ops.first()
            && let OpKind::Eval(e) = &first.kind
            && let EK::Asm(a) = &e.kind
            && let Some(read) = entry_register_move(self.prog, a, e.loc)
            && !cfg.exprs().skip(1).any(call_or_asm)
        {
            cfg.blocks[0].ops[0].kind = OpKind::Eval(read);
            self.prog.register_inputs.insert(id);
        }
        self.prog.funcs[id as usize].body = Some(cfg);
        self.prog.funcs[id as usize].file_regs = self.file_regs;
        // (The unit being parsed is the next one `units` will list.)
        let unit = self.prog.units.len() as u16;
        let defs = &mut self.prog.func_def_unit;
        if defs.len() <= id as usize {
            defs.resize(id as usize + 1, None);
        }
        defs[id as usize] = Some(unit);
        Ok(())
    }

    // ----- nested functions -------------------------------------------------

    /// The definition of nested function `name` (a GNU C extension), at its body's `{`.
    ///
    /// Its semantics, when its address is never taken, are those of a block of statements
    /// run on each call in a new activation for its parameters and locals, that uses the
    /// objects of the enclosing activation by name.  This is what a call is replaced with
    /// (see `nested_call`).  The activations of one nested function never overlap (it cannot
    /// name itself, and the functions it calls are defined before it, so they cannot call it
    /// either), which lets every call use the same locals for its parameters and locals.
    fn nested_def(&mut self, name: Rc<str>, ft: Rc<FuncType>, d: &Declarator) -> Res<()> {
        let loc = d.loc;
        if ft.variadic {
            return err(
                loc,
                format!("nested function {name} with variable arguments is not modelled"),
            );
        }
        if matches!(self.scopes.last().and_then(|s| s.get(&name)), Some(Sym::Func(_))) {
            return err(
                loc,
                format!("nested function {name} declared before its definition (`auto`) is not modelled"),
            );
        }
        let k = self.nested.len() as u32;
        self.nested.push(None);
        self.declare(name.clone(), Sym::Nested(k));
        let saved = (
            self.cur_ret,
            self.cur_fn_name.clone(),
            self.loop_body,
            self.sub_block,
            self.vla_total,
        );
        self.cur_ret = ft.ret;
        self.cur_fn_name = name.clone();
        (self.loop_body, self.sub_block) = (false, false);
        let first = self.locals.len() as u32;
        self.enter();
        let mut params = Vec::with_capacity(ft.params.len());
        for (i, &pty) in ft.params.iter().enumerate() {
            let pname: Rc<str> = d
                .params
                .get(i)
                .and_then(|p| p.name.clone())
                .unwrap_or_else(|| "".into());
            let v = self.locals.len() as u32;
            if let Some(p) = d.params.get(i) {
                self.local_x.insert(v, p.x.clone().adjusted());
            }
            self.locals.push(Local {
                name: pname.clone(),
                ty: pty,
            });
            if !pname.is_empty() {
                self.declare(pname, Sym::Local(v));
            }
            params.push(v);
        }
        let bloc = self.loc();
        let body = self.block();
        self.leave();
        let vlas = self.vla_total != saved.4;
        (self.cur_ret, self.cur_fn_name, self.loop_body, self.sub_block) = (saved.0, saved.1, saved.2, saved.3);
        let body = Stmt { kind: body?, loc: bloc };
        if vlas {
            return err(
                loc,
                format!("variable-length array in nested function {name} is not modelled"),
            );
        }
        let mut keys: Vec<u32> = (self.prog.stmt_exprs.keys().copied()).filter(|&t| t >= first).collect();
        keys.sort_unstable();
        let inner: Vec<(u32, StmtExpr)> = (keys.iter())
            .map(|t| (*t, self.prog.stmt_exprs.remove(t).expect("listed")))
            .collect();
        // A `break` or `continue` outside a loop of its own would bind to the caller's loop;
        // a label's address names a label of the enclosing function.
        for s in std::iter::once(&body).chain(inner.iter().flat_map(|x| x.1.stmts.iter())) {
            if let Some(at) = stray_jump(s, false, false) {
                return err(
                    at,
                    format!("in nested function {name}: break, continue or label address not modelled"),
                );
            }
        }
        self.nested[k as usize] = Some(NestedFn {
            name,
            ft,
            params,
            body,
            inner,
        });
        Ok(())
    }

    /// A call of nested function `k`, at its name: the statement expression
    /// `({ T1 a1 = arg1; ...; P1 = a1; ...; body; <return>: ; })`, whose value is the local
    /// its `return` statements assign before they jump to the end.  The arguments are
    /// evaluated into locals of their own before any parameter is set (an argument may call
    /// the function again: that call sets the parameters for itself, and must not overwrite
    /// those of this one).  Labels inside get a name of their own for the call.  Any other
    /// use of the name takes the function's address, for which GCC builds a trampoline on
    /// the stack: not modelled.
    fn nested_call(&mut self, k: u32, loc: Loc) -> Res<Expr> {
        let Some(nf) = self.nested[k as usize].clone() else {
            return err(loc, "a nested function that calls itself is not modelled");
        };
        let name = &nf.name;
        if !self.eat("(") {
            return err(
                loc,
                format!("the address of nested function {name} is taken (a trampoline on the stack): not modelled"),
            );
        }
        let mut args = Vec::new();
        while !self.eat(")") {
            let a = self.assign()?;
            let Some(&pt) = nf.ft.params.get(args.len()) else {
                return err(loc, format!("too many arguments to nested function {name}"));
            };
            args.push(self.conv(a, pt));
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        if args.len() != nf.params.len() {
            return err(loc, format!("too few arguments to nested function {name}"));
        }
        let n = self.nested_calls;
        self.nested_calls += 1;
        let suffix = format!("#{name}.{n}");
        let ret = nf.ft.ret;
        let void = ret == VOID;
        let t = self.locals.len() as u32;
        self.locals.push(Local {
            name: "<stmt-expr>".into(),
            ty: if void { INT } else { ret },
        });
        let local = |v: u32, ty: TypeId| Expr {
            kind: EK::Local(v),
            ty,
            loc,
        };
        let mut stmts = Vec::new();
        let mut temps = Vec::new();
        for a in args {
            let v = self.locals.len() as u32;
            self.locals.push(Local {
                name: "<arg>".into(),
                ty: a.ty,
            });
            temps.push((v, a.ty));
            stmts.push(Stmt {
                kind: SK::Init {
                    var: v,
                    zero: false,
                    items: vec![(0, a)],
                },
                loc,
            });
        }
        for (&p, (v, ty)) in nf.params.iter().zip(temps) {
            stmts.push(Stmt {
                kind: SK::Init {
                    var: p,
                    zero: false,
                    items: vec![(
                        0,
                        Expr {
                            kind: EK::Load(Box::new(local(v, ty))),
                            ty,
                            loc,
                        },
                    )],
                },
                loc,
            });
        }
        // Fresh copies of the statement expressions inside.
        let mut map: HashMap<u32, u32> = HashMap::new();
        for (old, _) in &nf.inner {
            let v = self.locals.len() as u32;
            self.locals.push(Local {
                name: "<stmt-expr>".into(),
                ty: self.locals[*old as usize].ty,
            });
            map.insert(*old, v);
        }
        let end: Rc<str> = format!("<return>{suffix}").into();
        let rw = Rewrite {
            map: &map,
            suffix: &suffix,
            end: &end,
            ret: (!void).then_some((t, ret)),
        };
        for (old, se) in &nf.inner {
            let stmts = se.stmts.iter().map(|s| rw.stmt(s)).collect();
            self.prog.stmt_exprs.insert(map[old], StmtExpr { stmts, void: se.void });
        }
        stmts.push(rw.stmt(&nf.body));
        stmts.push(Stmt {
            kind: SK::Label(end.clone()),
            loc,
        });
        stmts.push(Stmt { kind: SK::Empty, loc });
        self.prog.stmt_exprs.insert(t, StmtExpr { stmts, void });
        let read = Expr {
            kind: EK::Load(Box::new(local(t, if void { INT } else { ret }))),
            ty: if void { INT } else { ret },
            loc,
        };
        Ok(if void {
            Expr {
                kind: EK::Cast(Box::new(read)),
                ty: VOID,
                loc,
            }
        } else {
            read
        })
    }

    // ----- statements -------------------------------------------------------

    /// What `-ftrivial-auto-var-init=zero` or `=pattern` makes of the declaration of local
    /// `var` without an initialiser: the compiler fills the variable where it is declared,
    /// every time the declaration is reached (a declaration a jump passes, such as one at the
    /// top of a `switch` body, is not filled, as with the compilers), with `byte` in every
    /// byte of its members.  The padding between members keeps no value (GCC zeroes it under
    /// `pattern`, clang fills it): reading it is reading an indeterminate value either way.
    /// With zero bytes that is the initialiser `= {0}` (which leaves the padding as well).
    fn auto_init(&mut self, var: u32, byte: u8, loc: Loc) -> Stmt {
        let ty = self.locals[var as usize].ty;
        if byte == 0 {
            return Stmt {
                kind: SK::Init {
                    var,
                    zero: true,
                    items: Vec::new(),
                },
                loc,
            };
        }
        let size = self.prog.size_of(ty).unwrap_or(0);
        let mut items = Vec::new();
        let mut at = 0;
        for (off, len) in self.prog.padding(ty).into_iter().chain([(size, 0)]) {
            while at < off {
                let (n, t) = match off - at {
                    4.. => (4, UINT),
                    2 | 3 => (2, USHORT),
                    _ => (1, UCHAR),
                };
                let v = (0..n).fold(0u64, |v, _| v << 8 | byte as u64);
                items.push((at, self.konst(v, t, loc)));
                at += n;
            }
            at = off + len;
        }
        Stmt {
            kind: SK::Init {
                var,
                zero: false,
                items,
            },
            loc,
        }
    }

    /// The compiler knows the library prototype even without `<string.h>`: the built-in,
    /// without looking up or declaring the ordinary name in C scope.
    fn memory_builtin(&mut self, plain: &str, loc: Loc) -> Expr {
        let vp = self.prog.ptr_to(VOID);
        let ft = Rc::new(FuncType {
            ret: vp,
            params: vec![vp, if plain == "memset" { INT } else { vp }, UINT],
            variadic: false,
            proto: true,
            nonsecure: false,
        });
        self.builtin_function(plain, ft, loc)
    }

    /// The compiler's built-in function `__builtin_<plain>`, called through the type `ft`.
    ///
    /// What the source means by it is the function the compiler documents: the C library's
    /// function of that name, with its contract (`__builtin_memcpy` is C11 7.24.2.1's
    /// `memcpy`, undefined where the objects overlap), in a hosted program and in a
    /// freestanding one, and whatever the program defines under the plain name: a `memcpy`
    /// of the program's own is another function, which a call of the built-in does not
    /// make (#242).  So the built-in is a function of its own (`Func::builtin`) that never
    /// has a body: it is not in the C scope, nor among the external names, where a
    /// declaration or a definition of the plain name would find it.  It keeps the plain
    /// name, which is the symbol the compiler calls where it does not expand the built-in
    /// itself: what the code there is proved to do decides what such a call does (see
    /// `verify::own_definition`).
    fn builtin_function(&mut self, plain: &str, ft: Rc<FuncType>, loc: Loc) -> Expr {
        let id = match self.builtin_funcs.get(plain) {
            Some(&id) => id,
            None => {
                let name: Rc<str> = plain.into();
                let id = self.prog.funcs.len() as u32;
                let mut f = Func::declaration(name.clone(), ft.clone(), false, false, loc);
                f.builtin = true;
                self.prog.funcs.push(f);
                self.builtin_funcs.insert(name, id);
                id
            }
        };
        Expr {
            kind: EK::Func(id),
            ty: self.prog.intern(Type::Func(ft)),
            loc,
        }
    }

    /// Fill a variable-length array (storage at local `ptr`, size in bytes in local
    /// `size`): the compilers fill it with a call to the library's `memset` (`__aeabi_memset`
    /// or `__aeabi_memclr` with clang), which belongs to the declaration.
    fn vla_fill(&mut self, ptr: u32, size: u32, byte: u8, loc: Loc) -> Stmt {
        let vp = self.prog.ptr_to(VOID);
        let callee = self.memory_builtin("memset", loc);
        let callee = self.rval(callee);
        let load = |i: u32, ty: TypeId| Expr {
            kind: EK::Load(Box::new(Expr {
                kind: EK::Local(i),
                ty,
                loc,
            })),
            ty,
            loc,
        };
        let pty = self.locals[ptr as usize].ty;
        let p = self.conv(load(ptr, pty), vp);
        let b = self.konst(byte as u64, INT, loc);
        let n = load(size, UINT);
        Stmt {
            kind: SK::Expr(Expr {
                kind: EK::Call(Box::new(callee), vec![p, b, n]),
                ty: vp,
                loc,
            }),
            loc,
        }
    }

    fn block(&mut self) -> Res<SK> {
        self.expect("{")?;
        self.enter();
        let mut stmts = Vec::new();
        let outer = std::mem::take(&mut self.cleanup.scope);
        while !self.eat("}") {
            if matches!(self.tok().tok, Tok::Eof) {
                return err(self.loc(), "unexpected end of file in block");
            }
            self.block_item(&mut stmts)?;
        }
        self.leave();
        scope_cleanups(&mut stmts, std::mem::replace(&mut self.cleanup.scope, outer));
        Ok(SK::Block(stmts))
    }

    fn block_item(&mut self, out: &mut Vec<Stmt>) -> Res<()> {
        let is_label = self.tok().ident().is_some() && self.peek_at(1).is_punct(":");
        if self.is_kw("_Static_assert") || self.is_kw("__cverif_static_assert") {
            return self.static_assert();
        }
        // An attribute on its own is a statement: `__attribute__((fallthrough));`.
        if self.is_kw("__attribute__") {
            let save = (self.pos, self.may_alias_pending, self.may_alias_std);
            // (`cleanup` may start a declaration, which reads it again: not kept here.)
            let (cleanup_ok, seen) = (std::mem::replace(&mut self.cleanup.ok, true), self.cleanup.seen.len());
            let r = self.attrs();
            self.cleanup.ok = cleanup_ok;
            let on_nothing = self.cleanup.seen.drain(seen..).next();
            r?;
            if self.eat(";") {
                if let Some(c) = on_nothing {
                    return err(c.loc, "the attribute cleanup on no declaration is not modelled");
                }
                return Ok(());
            }
            // (Read again by the declaration or the statement it starts.)
            (self.pos, self.may_alias_pending, self.may_alias_std) = save;
        }
        if self.is_typename() && !is_label {
            return self.local_decl(out);
        }
        // A C23 attribute specifier before a declaration (read by its declaration specifiers),
        // or before a statement (see `stmt_inner`).
        if self.is_std_attrs() {
            let n = self.past_attrs_at(0);
            let label = self.peek_at(n).ident().is_some() && self.peek_at(n + 1).is_punct(":");
            if self.is_typename_at(n) && !label {
                return self.local_decl(out);
            }
        }
        let s = self.stmt()?;
        out.push(s);
        Ok(())
    }

    fn local_decl(&mut self, out: &mut Vec<Stmt>) -> Res<()> {
        self.uninit_seen = false;
        self.pinned_seen = false;
        self.aligned = 0;
        self.may_alias_left();
        // The attributes `cleanup` of this declaration: those among its specifiers are every
        // declarator's, those in a declarator its own (see `gnu_attr`, `take_cleanup`).
        if let Some(c) = self.cleanup.seen.first() {
            return err(c.loc, "the attribute cleanup on no declaration is not modelled");
        }
        let lead = self.past_std_attrs(self.pos);
        self.cleanup.ok = true;
        let spec = self.declspec();
        self.cleanup.ok = false;
        let (base, spec) = spec?;
        let spec_cleanup = std::mem::take(&mut self.cleanup.seen);
        if let Some(c) = spec_cleanup.iter().find(|c| c.std && c.at >= lead) {
            return err(
                c.loc,
                "the attribute [[gnu::cleanup]] after the type of a declaration is not the variable's (GCC \
                 ignores it there): not modelled",
            );
        }
        let spec_uninit = std::mem::take(&mut self.uninit_seen);
        if self.eat(";") {
            return self.no_cleanup(&spec_cleanup, "a declaration that declares no variable");
        }
        let spec_aligned = self.aligned;
        let spec_may_alias = self.may_alias_pending;
        loop {
            self.aligned = spec_aligned;
            self.may_alias_pending = self.may_alias_pending.max(spec_may_alias);
            self.uninit_seen = spec_uninit;
            self.last_const = spec.is_const;
            self.vla_dim = None;
            self.vla_ok = !spec.typedef && !spec.is_static && !spec.is_extern;
            self.asm_label = None;
            self.cleanup.ok = true;
            let d = self.declarator(base, self.xs[spec.x as usize].clone());
            self.cleanup.ok = false;
            self.vla_ok = false;
            let mut d = d?;
            if !spec.typedef {
                d.ty = self.take_may_alias(d.ty);
            }
            let label = self.asm_label.take();
            if let Some(count) = self.vla_dim.take() {
                self.no_cleanup(&spec_cleanup, "a variable-length array")?;
                let name = d.name.clone().unwrap_or_else(|| "?".into());
                let Type::Array(elem, None) = self.prog.ty(d.ty).clone() else {
                    return err(
                        d.loc,
                        format!(
                            "{name}: a pointer to (or function returning) a variable-length array type is not modelled"
                        ),
                    );
                };
                let es = self.prog.size_of(elem).unwrap_or(0);
                if self.is("=") {
                    return err(d.loc, format!("variable-length array {name} may not be initialised"));
                }
                // Two hidden locals: the address of the storage and its size in bytes.
                let pty = self.prog.ptr_to(elem);
                let (ptr, size) = (self.locals.len() as u32, self.locals.len() as u32 + 1);
                self.locals.push(Local {
                    name: format!("{name}.<vla>").into(),
                    ty: pty,
                });
                self.locals.push(Local {
                    name: format!("{name}.<size>").into(),
                    ty: UINT,
                });
                let local = |i: u32, ty| Expr {
                    kind: EK::Local(i),
                    ty,
                    loc: d.loc,
                };
                let assign = |lv: Expr, v: Expr| Stmt {
                    kind: SK::Expr(Expr {
                        ty: lv.ty,
                        loc: d.loc,
                        kind: EK::Assign(Box::new(lv), Box::new(v)),
                    }),
                    loc: d.loc,
                };
                // The bound is evaluated once; the allocation and the size use that value.
                out.push(assign(local(size, UINT), count));
                let n = Expr {
                    kind: EK::Load(Box::new(local(size, UINT))),
                    ty: UINT,
                    loc: d.loc,
                };
                out.push(assign(
                    local(ptr, pty),
                    Expr {
                        kind: EK::Alloca(Box::new(n.clone()), es, Some(ptr)),
                        ty: pty,
                        loc: d.loc,
                    },
                ));
                let scale = self.konst(es as u64, UINT, d.loc);
                let bytes = self.binop("*", n, scale, d.loc)?;
                out.push(assign(local(size, UINT), bytes));
                // (`__attribute__((uninitialized))` after the declarator.)
                self.attrs()?;
                if let Some((byte, _)) = self.auto_fill.filter(|_| !self.uninit_seen) {
                    out.push(self.vla_fill(ptr, size, byte, d.loc));
                }
                self.vla_sizes.insert(ptr, size);
                self.vla_live.push(ptr);
                self.vla_total += 1;
                self.declare(name, Sym::Vla(ptr, d.ty));
                if !self.eat(",") {
                    break;
                }
                continue;
            }
            let Some(name) = d.name.clone() else {
                return err(
                    self.loc(),
                    format!("declarator name expected, found '{}'", self.tok().text()),
                );
            };
            if let Some(l) = &label
                && !spec.is_static
                && !spec.is_extern
                && !matches!(self.prog.ty(d.ty), Type::Func(_))
            {
                // A local register variable: the register it occupies when it is an asm operand.
                match crate::thumb::assembler::reg_of(&l.to_ascii_lowercase()) {
                    Some(r) if r < 13 => {
                        self.local_regs.insert(self.locals.len() as u32, r);
                    }
                    _ => return err(d.loc, format!("register variable in `{l}` is not modelled")),
                }
            }
            // (GCC ignores the attribute on a typedef, a function and a static variable, with
            // a warning; on a variable declared `extern` in the block it calls the function.)
            let automatic =
                !spec.typedef && !spec.is_extern && !spec.is_static && !matches!(self.prog.ty(d.ty), Type::Func(_));
            if !automatic {
                self.no_cleanup(
                    &spec_cleanup,
                    "a typedef, a function or a variable declared static or extern",
                )?;
            }
            if spec.typedef {
                if self.made_typeless || self.spec_typeless {
                    self.typeless_typedefs.insert(name.clone());
                }
                let ty = self.typedef_type(&d)?;
                self.xs.push(d.x);
                self.declare(name, Sym::Typedef(ty, self.xs.len() as u32 - 1));
            } else if let Type::Func(ft) = self.prog.ty(d.ty).clone()
                && self.is("{")
                && !spec.is_extern
            {
                return self.nested_def(name, ft, &d);
            } else if let Type::Func(ft) = self.prog.ty(d.ty).clone() {
                let id = self.declare_func(&name, None, ft, &spec, d.loc);
                Self::declared_exact(&mut self.func_x, id, &d.x);
                self.declared_under_pragma(id);
                let sym = self.prog.funcs[id as usize].name.clone();
                self.note_weak(&sym, false);
                self.declare(name, Sym::Func(id));
            } else if spec.is_extern {
                let gid = match self.scopes[0].get(&name).or_else(|| self.externs.get(&name)) {
                    Some(Sym::Global(g)) => {
                        let g = *g;
                        self.object_view(g, d.ty);
                        let sym = self.prog.globals[g as usize].name.clone();
                        self.note_weak(&sym, false);
                        g
                    }
                    _ => {
                        let save = self.scopes.len();
                        let _ = save;
                        self.global_var(&name, None, &d, &spec)?;
                        match self.scopes[0].get(&name) {
                            Some(Sym::Global(g)) => *g,
                            _ => return err(d.loc, "bad extern declaration"),
                        }
                    }
                };
                Self::declared_exact(&mut self.global_x, gid, &d.x);
                self.declare(name, Sym::Global(gid));
            } else if spec.is_static {
                let id = self.prog.globals.len() as u32;
                self.prog.globals.push(Global {
                    name: name.clone(),
                    ty: d.ty,
                    is_static: true,
                    is_local_static: true,
                    is_const: d.is_const,
                    is_volatile: self.prog.object_is_volatile(d.ty),
                    defined: true,
                    init: None,
                    loc: d.loc,
                    literal: false,
                });
                self.global_x.insert(id, d.x.clone());
                self.declare(name, Sym::Global(id));
                if self.pinned_seen || label.is_some() {
                    self.prog.pinned.insert(id);
                }
                if self.eat("=") {
                    self.label_init = true;
                    let ty = self.global_init(id, d.ty);
                    self.label_init = false;
                    if ty.is_err() {
                        // The function is not verified (see `func_body`'s caller), and the
                        // object's initial contents are unknown, not zero: nothing to compare.
                        self.prog.globals[id as usize].defined = false;
                    }
                    self.prog.globals[id as usize].ty = ty?;
                }
            } else {
                let var = self.locals.len() as u32;
                self.local_x.insert(var, d.x.clone());
                self.locals.push(Local {
                    name: name.clone(),
                    ty: d.ty,
                });
                // (`__attribute__((uninitialized))` after the declarator.)
                self.attrs()?;
                let cleanup = self.take_cleanup(&spec_cleanup)?;
                if !self.is("=")
                    && let Some((byte, clang)) = self.auto_fill.filter(|_| !self.uninit_seen)
                {
                    if clang {
                        out.push(self.auto_init(var, byte, d.loc));
                    } else {
                        self.auto_filled.push(var);
                    }
                }
                // In scope from the end of its declarator, so inside its own initializer
                // (C11 6.2.1p7): there the name is this object, not one of an outer scope.
                self.declare(name.clone(), Sym::Local(var));
                if self.eat("=") {
                    let mut items = Vec::new();
                    let ty = self.initializer(d.ty, 0, &mut items, true)?;
                    self.locals[var as usize].ty = ty;
                    // (An element an item assigns that another item initializes too, `{ t[0] =
                    // f(), [0] = 1 }`, would end up with either value.)
                    let p = &self.prog;
                    let overlap = |i: usize| {
                        let (off, e) = (items[i].0, &items[i].1);
                        let end = off + p.size_of(e.ty).unwrap_or(0);
                        (items.iter().enumerate())
                            .find(|&(j, (o, x))| j != i && *o < end && off < o + p.size_of(x.ty).unwrap_or(0).max(1))
                    };
                    let assigning = |e: &Expr| self_use_addr(e, var, false).is_some();
                    let used = (items.iter().enumerate())
                        .find_map(|(i, (off, e))| {
                            self_use(p, var, *off, e).or_else(|| (assigning(e) && overlap(i).is_some()).then_some(e))
                        })
                        .map(|e| e.loc);
                    // A statement expression with control flow in the initializer is placed
                    // before the initialization (see `StmtExpr`): it must not use the object.
                    let used = used.or_else(|| {
                        (self.prog.stmt_exprs.iter())
                            .filter(|(t, _)| **t > var)
                            .find(|(_, se)| se.stmts.iter().any(|s| stmt_mentions_local(s, var)))
                            .map(|_| d.loc)
                    });
                    if let Some(loc) = used {
                        return err(
                            loc,
                            format!(
                                "{name} is used in its own initializer other than by taking its address or by \
                                 assigning its element's own value to the element: the result would depend on \
                                 the unspecified order of the initialization (C11 6.7.9p23)"
                            ),
                        );
                    }
                    let aggregate = matches!(self.prog.ty(ty), Type::Array(..) | Type::Record(_));
                    let whole = items.len() == 1
                        && items[0].0 == 0
                        && items[0].1.ty == self.prog.unqual(ty)
                        && !matches!(items[0].1.kind, EK::Bits(..));
                    out.push(Stmt {
                        kind: SK::Init {
                            var,
                            zero: aggregate && !whole,
                            items,
                        },
                        loc: d.loc,
                    });
                }
                if self.prog.size_of(self.locals[var as usize].ty).is_none() {
                    return err(d.loc, format!("variable {name} has incomplete type"));
                }
                // The variable's scope, for its cleanup function, is what follows in the
                // block: the statements after those of this declarator (the other
                // declarators of the declaration included, as GCC has it).  After a label
                // these statements are the label's, not the block's (see `stmt_inner`).
                if let Some(c) = cleanup {
                    if matches!(
                        out.first().map(|s| &s.kind),
                        Some(SK::Label(_) | SK::Case(..) | SK::Default)
                    ) {
                        return err(
                            c.loc,
                            format!("{name}, declared with the attribute cleanup right after a label, is not modelled"),
                        );
                    }
                    let call = self.cleanup_call(&c, var)?;
                    self.cleanup.scope.push((out.len(), call));
                }
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect(";")
    }

    /// The declarator just read, or the declaration (`spec`: the attributes `cleanup` among
    /// its specifiers), declares `what`, which is no automatic variable: an attribute
    /// `cleanup` on it is refused.
    fn no_cleanup(&mut self, spec: &[CleanupAttr], what: &str) -> Res<()> {
        let own = std::mem::take(&mut self.cleanup.seen);
        match spec.iter().chain(&own).next() {
            Some(c) => err(c.loc, format!("the attribute cleanup on {what} is not modelled")),
            None => Ok(()),
        }
    }

    /// The attribute `cleanup` of the automatic variable whose declarator was just read, if
    /// it has one: among the specifiers of its declaration (`spec`) or in the declarator.
    ///
    /// Written `__attribute__((cleanup(f)))`, it is the variable's wherever it stands in
    /// the declaration: GCC treats an attribute that applies to declarations only, written
    /// where one of the type would stand, as the declaration's.  Written
    /// `[[gnu::cleanup(f)]]` it is the variable's at the start of the declaration and right
    /// after the variable's name (C23 6.7, 6.7.7.1); anywhere else it would be a type's,
    /// where GCC ignores it.  Two on one variable are refused: GCC calls one of the two
    /// functions, by an order it does not document.
    fn take_cleanup(&mut self, spec: &[CleanupAttr]) -> Res<Option<CleanupAttr>> {
        let own = std::mem::take(&mut self.cleanup.seen);
        let after_name = self.cleanup.name_end..self.past_std_attrs(self.cleanup.name_end);
        if let Some(c) = own.iter().find(|c| c.std && !after_name.contains(&c.at)) {
            return err(
                c.loc,
                "the attribute [[gnu::cleanup]] in a declarator, other than right after the variable's name, is \
                 not the variable's (GCC ignores it there): not modelled",
            );
        }
        let mut all = spec.iter().chain(&own);
        match (all.next(), all.next()) {
            (c, None) => Ok(c.cloned()),
            (_, Some(c)) => err(c.loc, "two attributes cleanup on one variable are not modelled"),
        }
    }

    /// The call `func(&var)` that the attribute `cleanup(func)` of local `var` makes when
    /// control leaves the variable's scope: what the same call written there would be (the
    /// address converted to the type of the parameter), its value not used.
    fn cleanup_call(&mut self, c: &CleanupAttr, var: u32) -> Res<Expr> {
        let loc = c.loc;
        let refuse = |why: &str| err(loc, format!("the attribute cleanup({}) is not modelled: {why}", c.func));
        let Some(Sym::Func(f)) = self.lookup(&c.func).cloned() else {
            return refuse("its argument is not a function declared before it");
        };
        let ft = (self.decl_ty.get(&f).cloned()).unwrap_or_else(|| self.prog.funcs[f as usize].ty.clone());
        let param = match ft.params.as_slice() {
            &[param] if ft.proto && !ft.variadic && self.prog.is_ptr(param) => param,
            _ => return refuse("its function is not declared with one parameter, a pointer"),
        };
        let fty = self.prog.intern(Type::Func(ft.clone()));
        let callee = self.rval(Expr {
            kind: EK::Func(f),
            ty: fty,
            loc,
        });
        let ty = self.locals[var as usize].ty;
        let addr = Expr {
            kind: EK::Addr(Box::new(Expr {
                kind: EK::Local(var),
                ty,
                loc,
            })),
            ty: self.prog.ptr_to(ty),
            loc,
        };
        let arg = self.conv(addr, param);
        Ok(Expr {
            kind: EK::Call(Box::new(callee), vec![arg]),
            ty: ft.ret,
            loc,
        })
    }

    /// The body of a loop: a statement (see `EK::RoundEnd`).
    fn body(&mut self) -> Res<Stmt> {
        self.loop_body = true;
        self.stmt()
    }

    /// A substatement of a selection statement: a block of its own (C11 6.8.4p3), compound or
    /// not.
    fn sub_stmt(&mut self) -> Res<Stmt> {
        self.sub_block = true;
        self.stmt()
    }

    /// A statement.  Variable-length arrays declared inside it are out of scope after it,
    /// however control leaves it (falling out, `break`, `goto`); a labelled statement can be
    /// reached from anywhere, so the same is said there.
    fn stmt(&mut self) -> Res<Stmt> {
        self.nested()?;
        let loc = self.loc();
        let is_label = self
            .tok()
            .ident()
            .is_some_and(|id| !matches!(&**id, "default" | "case"))
            && self.peek_at(1).is_punct(":");
        let (live, total) = (self.vla_live.len(), self.vla_total);
        let first = self.locals.len() as u32;
        let body = std::mem::take(&mut self.loop_body);
        // A block (C11 6.8p3, 6.8.4p3, 6.8.5p5): a compound statement, a selection or
        // iteration statement, or a substatement of one.  The compound literals inside it
        // (and outside a block inside it) live until it ends (6.5.2.5p5).
        let block = std::mem::take(&mut self.sub_block)
            || body
            || self.is("{")
            || ["if", "switch", "while", "do", "for"].iter().any(|k| self.is_kw(k));
        let s = self.stmt_inner()?;
        let marker = |live: &[u32]| Stmt {
            kind: SK::Expr(Expr {
                kind: EK::VlaLive(live.into()),
                ty: VOID,
                loc,
            }),
            loc,
        };
        if is_label {
            // (a declaration that follows the label stays in scope)
            if self.vla_total == 0 {
                return Ok(s);
            }
            let SK::Block(mut v) = s.kind else {
                return Ok(s);
            };
            v.insert(1, marker(&self.vla_live[..live.min(self.vla_live.len())]));
            return Ok(Stmt {
                kind: SK::Block(v),
                loc,
            });
        }
        self.vla_live.truncate(live);
        // The locals declared inside the statement whose address it takes are dead once
        // control falls out of it. Lowering also places a marker on each goto out of
        // the block, which skips the marker at its end.
        let mut dead = Vec::new();
        addressed_locals_stmt(&s, first, &mut dead);
        // (And inside the statement expressions with control flow of the statement, which
        // stand in it as the local of their value.)
        for se in (self.prog.stmt_exprs.iter()).filter(|(t, _)| **t >= first).map(|x| x.1) {
            se.stmts.iter().for_each(|t| addressed_locals_stmt(t, first, &mut dead));
        }
        dead.retain(|l| !self.vla_sizes.contains_key(l));
        // (A compound literal of an expression statement lives on after it, until its block
        // ends: `p = (int[]){1};` then `f(p);`.  Nested blocks ended theirs already.)
        if block {
            dead.extend(self.literal_locals.iter().copied().filter(|&l| l >= first));
        } else {
            dead.retain(|l| !self.literal_locals.contains(l));
        }
        if self.vla_total == total && dead.is_empty() {
            return Ok(s);
        }
        let mut v = vec![s];
        if self.vla_total != total {
            v.push(marker(&self.vla_live));
        }
        if !dead.is_empty() {
            dead.sort_unstable();
            dead.dedup();
            // (At the end of a round of a loop body the locals' contents are forgotten, the
            // next round beginning new lifetimes, but they stay reachable by callees until
            // control falls out of the loop statement, which ends their scope: see
            // `EK::RoundEnd`.)
            let kind = if body {
                EK::RoundEnd(dead.into())
            } else {
                EK::ScopeEnd(dead.into())
            };
            v.push(Stmt {
                kind: SK::Expr(Expr { kind, ty: VOID, loc }),
                loc,
            });
        }
        Ok(Stmt {
            kind: SK::Block(v),
            loc,
        })
    }

    fn stmt_inner(&mut self) -> Res<Stmt> {
        let loc = self.loc();
        let mk = |kind| Ok(Stmt { kind, loc });
        if self.is("{") {
            return mk(self.block()?);
        }
        if self.eat(";") {
            return mk(SK::Empty);
        }
        if self.is_std_attrs() {
            // A C23 attribute specifier sequence on a statement, or on its own (an attribute
            // declaration, `[[fallthrough]];`): see `std_attrs` for what they mean.
            let mut packed = false;
            self.std_attrs(&mut packed, None)?;
            return self.stmt_inner();
        }
        if let Some(id) = self.tok().ident().cloned() {
            if self.peek_at(1).is_punct(":") && !matches!(&*id, "default" | "case") {
                self.pos += 2;
                self.attrs()?;
                let mut v = vec![Stmt {
                    kind: SK::Label(id),
                    loc,
                }];
                if !self.is("}") {
                    self.block_item(&mut v)?;
                }
                return mk(SK::Block(v));
            }
            match &*id {
                "if" => {
                    self.pos += 1;
                    self.expect("(")?;
                    let c = self.cond_expr()?;
                    self.expect(")")?;
                    let t = self.sub_stmt()?;
                    let e = if self.eat_kw("else") {
                        Some(Box::new(self.sub_stmt()?))
                    } else {
                        None
                    };
                    return mk(SK::If(c, Box::new(t), e));
                }
                "while" => {
                    self.pos += 1;
                    self.expect("(")?;
                    let c = self.cond_expr()?;
                    self.expect(")")?;
                    let b = self.body()?;
                    return mk(SK::While(c, Box::new(b)));
                }
                "do" => {
                    self.pos += 1;
                    let b = self.body()?;
                    if !self.eat_kw("while") {
                        return err(self.loc(), "expected 'while'");
                    }
                    self.expect("(")?;
                    let c = self.cond_expr()?;
                    self.expect(")")?;
                    self.expect(";")?;
                    return mk(SK::DoWhile(Box::new(b), c));
                }
                "for" => {
                    self.pos += 1;
                    self.expect("(")?;
                    self.enter();
                    let outer = std::mem::take(&mut self.cleanup.scope);
                    let first = self.locals.len() as u32;
                    let init = if self.eat(";") {
                        None
                    } else if self.is_typename() {
                        let mut v = Vec::new();
                        self.local_decl(&mut v)?;
                        Some(Box::new(Stmt {
                            kind: SK::Block(v),
                            loc,
                        }))
                    } else {
                        let e = self.expr()?;
                        let e = self.rval(e);
                        self.expect(";")?;
                        Some(Box::new(Stmt { kind: SK::Expr(e), loc }))
                    };
                    let cond = if self.is(";") { None } else { Some(self.cond_expr()?) };
                    self.expect(";")?;
                    let step = if self.is(")") {
                        None
                    } else {
                        let e = self.expr()?;
                        Some(self.rval(e))
                    };
                    self.expect(")")?;
                    // A variable of the first clause with a cleanup function: its scope is
                    // the rest of the loop (C11 6.8.5p5), which the function is called at
                    // the end of, not of each round.  `for (decl; c; s) body` is then read
                    // as `{ decl; for (; c; s) body }`, which is the same loop unless a
                    // `break` or `continue` leaves a statement expression of the
                    // declaration (see `lower::HEADER`).
                    let own = std::mem::replace(&mut self.cleanup.scope, outer);
                    if !own.is_empty() && self.prog.stmt_exprs.keys().any(|t| *t >= first) {
                        return err(
                            loc,
                            "a statement expression with control flow in a for statement that declares a variable \
                             with the attribute cleanup is not modelled",
                        );
                    }
                    let body = self.body()?;
                    self.leave();
                    if own.is_empty() {
                        return mk(SK::For(init, cond, step, Box::new(body)));
                    }
                    // (Only a declaration declares such a variable.)
                    let mut v = match init.map(|i| i.kind) {
                        Some(SK::Block(v)) => v,
                        _ => Vec::new(),
                    };
                    v.push(Stmt {
                        kind: SK::For(None, cond, step, Box::new(body)),
                        loc,
                    });
                    scope_cleanups(&mut v, own);
                    return mk(SK::Block(v));
                }
                "switch" => {
                    self.pos += 1;
                    self.expect("(")?;
                    let e = self.expr()?;
                    let e = self.operand(e, loc)?;
                    let pt = self.promote(e.ty);
                    let e = self.conv(e, pt);
                    self.expect(")")?;
                    let b = self.sub_stmt()?;
                    return mk(SK::Switch(e, Box::new(b)));
                }
                "case" => {
                    self.pos += 1;
                    let v = self.const_expr()?;
                    let hi = if self.eat("...") { self.const_expr()? } else { v };
                    self.expect(":")?;
                    let mut items = vec![Stmt {
                        kind: SK::Case(v, hi),
                        loc,
                    }];
                    if !self.is("}") {
                        self.block_item(&mut items)?;
                    }
                    return mk(SK::Block(items));
                }
                "default" => {
                    self.pos += 1;
                    self.expect(":")?;
                    let mut items = vec![Stmt { kind: SK::Default, loc }];
                    if !self.is("}") {
                        self.block_item(&mut items)?;
                    }
                    return mk(SK::Block(items));
                }
                "break" => {
                    self.pos += 1;
                    self.expect(";")?;
                    return mk(SK::Break);
                }
                "continue" => {
                    self.pos += 1;
                    self.expect(";")?;
                    return mk(SK::Continue);
                }
                "return" => {
                    self.pos += 1;
                    if self.eat(";") {
                        return mk(SK::Return(None));
                    }
                    let e = self.expr()?;
                    self.expect(";")?;
                    if self.cur_ret == VOID {
                        let e = self.rval(e);
                        return mk(SK::Block(vec![
                            Stmt { kind: SK::Expr(e), loc },
                            Stmt {
                                kind: SK::Return(None),
                                loc,
                            },
                        ]));
                    }
                    let e = self.conv(e, self.cur_ret);
                    return mk(SK::Return(Some(e)));
                }
                "goto" => {
                    self.pos += 1;
                    if self.is("*") {
                        return err(loc, "computed goto is not modelled");
                    }
                    let l = self.ident()?;
                    self.expect(";")?;
                    return mk(SK::Goto(l));
                }
                "asm" | "__asm" | "__asm__" => return self.asm_stmt(loc),
                _ => {}
            }
        }
        let e = self.expr()?;
        // (Not promoted: a statement expression that ends here has this value, of a type
        // that is its compiler's choice for a bit-field, see `stmt_expr`.)
        let e = self.field_kept(e);
        self.expect(";")?;
        mk(SK::Expr(e))
    }

    /// Is the function body starting at the current `{` made of inline assembly statements only?
    fn body_is_asm(&self) -> bool {
        let mut n = 1;
        let mut seen = false;
        loop {
            let t = self.peek_at(n);
            if t.is_punct("}") {
                return seen;
            }
            if t.is_punct(";") {
                n += 1;
                continue;
            }
            if !t.ident().is_some_and(|s| matches!(&**s, "asm" | "__asm" | "__asm__")) {
                return false;
            }
            n += 1;
            while self
                .peek_at(n)
                .ident()
                .is_some_and(|s| matches!(&**s, "volatile" | "__volatile__" | "inline" | "goto"))
            {
                n += 1;
            }
            if !self.peek_at(n).is_punct("(") {
                return false;
            }
            let mut depth = 0usize;
            loop {
                let t = self.peek_at(n);
                if t.is_punct("(") {
                    depth += 1;
                } else if t.is_punct(")") {
                    depth -= 1;
                } else if matches!(t.tok, Tok::Eof) {
                    return false;
                }
                n += 1;
                if depth == 0 {
                    break;
                }
            }
            seen = true;
        }
    }

    fn is_asm_kw(&self) -> bool {
        self.is_kw("asm") || self.is_kw("__asm") || self.is_kw("__asm__")
    }

    /// Eat one `:` of an asm statement (`::` is lexed as one token by some front ends).
    fn asm_colon(&mut self, pending: &mut bool) -> bool {
        if *pending {
            *pending = false;
            return true;
        }
        if self.eat(":") {
            return true;
        }
        if self.eat("::") {
            *pending = true;
            return true;
        }
        false
    }

    /// `asm [volatile] [inline] ( template [: outputs [: inputs [: clobbers [: labels]]]] );`
    fn asm_stmt(&mut self, loc: Loc) -> Res<Stmt> {
        self.pos += 1;
        let mut volatile = false;
        let mut goto = false;
        loop {
            if self.eat_kw("volatile") || self.eat_kw("__volatile") {
                volatile = true;
            } else if self.eat_kw("inline") || self.eat_kw("__inline") {
            } else if self.eat_kw("goto") {
                goto = true;
            } else {
                break;
            }
        }
        if goto {
            return err(loc, "asm goto is not modelled");
        }
        self.expect("(")?;
        if !matches!(self.tok().tok, Tok::Str(_)) {
            return err(self.loc(), "asm template string expected");
        }
        let template = String::from_utf8_lossy(&self.string_literal()).into_owned();
        let mut asm = Asm {
            template,
            volatile,
            basic: true,
            outputs: Vec::new(),
            inputs: Vec::new(),
            clobbers: Vec::new(),
        };
        let mut pending = false;
        if self.asm_colon(&mut pending) {
            asm.basic = false;
            // An asm without outputs is implicitly volatile.
            asm.outputs = self.asm_operands(true, &mut pending)?;
            if asm.outputs.is_empty() {
                asm.volatile = true;
            }
            if self.asm_colon(&mut pending) {
                asm.inputs = self.asm_operands(false, &mut pending)?;
                if self.asm_colon(&mut pending) {
                    while let Tok::Str(_) = self.tok().tok {
                        let c = String::from_utf8_lossy(&self.string_literal())
                            .trim()
                            .to_ascii_lowercase();
                        asm.clobbers.push(c);
                        if !self.eat(",") {
                            break;
                        }
                    }
                    if pending || self.is(":") || self.is("::") {
                        return err(loc, "asm goto is not modelled");
                    }
                }
            }
        }
        self.expect(")")?;
        self.expect(";")?;
        if let Some(all) = &mut self.asm_text {
            // The body of a function written in assembly: kept as text (see `Func::asm`).
            // A statement with operands is not plain text: the function is then verified by
            // identity with its assembled statements instead (see `verify_naked`).
            match all {
                Some(t) if asm.outputs.is_empty() && asm.inputs.is_empty() && asm.clobbers.is_empty() => {
                    t.push_str(&asm.template);
                    t.push('\n');
                }
                _ => *all = None,
            }
        }
        // A statement that cannot be given a meaning may still be comparable as a block of
        // instructions (see [`AsmBlock`]); otherwise it makes the function unsupported (and,
        // if the body is nothing but assembly, a function written in assembly: see above).
        if self.asm_text.is_none()
            && let Err(why) = crate::c::exec::asm::check_meaning(&asm)
        {
            let op = |o: &AsmOperand| (o.name.clone(), o.constraint.clone(), Some(o.expr.clone()));
            let outs: Vec<_> = asm.outputs.iter().map(op).collect();
            let ins: Vec<_> = asm.inputs.iter().map(op).collect();
            let memory = asm.clobbers.iter().any(|c| c == "memory");
            let naked = self.cur_naked;
            match self.asm_block(loc, &asm.template, &outs, &ins, memory, naked) {
                Ok(s) => return Ok(s),
                Err(_) if self.in_naked => {}
                Err(_) => {
                    let shown: String = asm.template.split_whitespace().collect::<Vec<_>>().join(" ");
                    return err(loc, format!("inline assembly is not modelled: `{shown}`: {why}"));
                }
            }
        }
        Ok(Stmt {
            kind: SK::Expr(Expr {
                kind: EK::Asm(Rc::new(asm)),
                ty: VOID,
                loc,
            }),
            loc,
        })
    }

    fn asm_operands(&mut self, outputs: bool, pending: &mut bool) -> Res<Vec<AsmOperand>> {
        let mut ops = Vec::new();
        if *pending {
            return Ok(ops);
        }
        while self.is("[") || matches!(self.tok().tok, Tok::Str(_)) {
            let name = if self.eat("[") {
                let n = self.ident()?;
                self.expect("]")?;
                Some(n)
            } else {
                None
            };
            let loc = self.loc();
            let constraint = String::from_utf8_lossy(&self.string_literal()).into_owned();
            self.expect("(")?;
            let e = self.expr()?;
            self.expect(")")?;
            let memory = constraint.contains(['m', 'Q', 'o', 'V']) && !constraint.contains(['r', 'l', 'h', 'g']);
            let reg = match &e.kind {
                EK::Local(v) => self.local_regs.get(v).copied(),
                _ => None,
            };
            let expr = if outputs || memory {
                if !Self::is_lvalue(&e) {
                    return err(loc, "asm output operand is not an lvalue");
                }
                e
            } else {
                self.rval(e)
            };
            if outputs && !constraint.starts_with(['=', '+']) {
                return err(loc, format!("asm output constraint `{constraint}` lacks `=` or `+`"));
            }
            ops.push(AsmOperand {
                name,
                constraint,
                expr,
                reg,
            });
            if !self.eat(",") {
                break;
            }
        }
        Ok(ops)
    }

    /// An assembly statement as a block (see [`AsmBlock`]), or why it cannot be one.
    #[allow(clippy::type_complexity)]
    fn asm_block(
        &mut self,
        loc: Loc,
        text: &str,
        outs: &[(Option<Rc<str>>, String, Option<Expr>)],
        ins: &[(Option<Rc<str>>, String, Option<Expr>)],
        memory: bool,
        naked: bool,
    ) -> Result<Stmt, String> {
        use crate::thumb::asm::{Item, parse};
        use crate::thumb::decode::{Cond, Op};
        if !outs.is_empty() || ins.len() > 1 {
            return Err(": operands other than one register input".into());
        }
        let mut low = false;
        let input = match ins.first() {
            None => None,
            Some((_, c, Some(v))) if matches!(c.as_str(), "r" | "l") => {
                low = c == "l";
                let v = self.rval(v.clone());
                if !self.prog.is_scalar(v.ty) || self.prog.is_float(v.ty) || self.prog.size_of(v.ty).unwrap_or(8) > 4 {
                    return Err(": the input operand must be an integer or a pointer of at most 32 bits".into());
                }
                let pt = self.promote(v.ty);
                let v = self.conv(v, pt);
                Some(self.conv(v, UINT))
            }
            _ => return Err(": the input operand must be a register (\"r\")".into()),
        };
        let src = parse(&asm_operand(text, "r0")).map_err(|e| format!(": {e}"))?;
        let items: Vec<&Item> = src.lines.iter().map(|l| &l.item).collect();
        if items
            .iter()
            .any(|i| !matches!(i, Item::Insn(..) | Item::LoadLit(..) | Item::Label(_)))
        {
            return Err(": data or directives in the statement".into());
        }
        // (An instruction that an `it` of the statement makes conditional is passed over
        // when the condition does not hold: a statement that ends in one falls through.)
        let (mut in_it, mut conditional) = (0u32, false);
        for i in &items {
            match i {
                Item::Insn(Op::It { mask, .. }, _) => in_it = 4 - (mask & 0xf).trailing_zeros().min(3),
                Item::Insn(..) | Item::LoadLit(..) => {
                    conditional = in_it > 0;
                    in_it = in_it.saturating_sub(1);
                }
                _ => {}
            }
        }
        let terminal = !conditional
            && match items.last() {
                Some(Item::Insn(Op::B { cond: Cond::Al, .. } | Op::Bx { .. }, _)) => true,
                Some(Item::Insn(Op::LoadMulti { regs, .. }, _)) => regs & 0x8000 != 0,
                _ => false,
            };
        let sets_sp = !terminal && input.is_none() && naked && matches!(items[..], [Item::LoadLit(13, _)]);
        if sets_sp && !self.asm_blocks.is_empty() {
            return Err(": the stack is switched after other assembly".into());
        }
        if !terminal && !sets_sp {
            return Err(String::new());
        }
        let words: Vec<&str> = text.split_whitespace().collect();
        let name: Rc<str> = format!("{{{}}}", words.join(" ")).into();
        self.asm_blocks.push(AsmBlock {
            name: name.clone(),
            text: text.into(),
            operand: input.is_some(),
            low,
            sets_sp,
        });
        let e = Expr {
            kind: EK::AsmBlock(Box::new(AsmInsn {
                name,
                input,
                output: false,
                // (Control leaves C: everything stored so far must be in place.)
                memory: memory || terminal,
                noreturn: terminal,
                block: true,
            })),
            ty: UINT,
            loc,
        };
        Ok(Stmt {
            kind: SK::Block(vec![Stmt { kind: SK::Expr(e), loc }]),
            loc,
        })
    }

    fn cond_expr(&mut self) -> Res<Expr> {
        let e = self.expr()?;
        let e = self.rval(e);
        if !self.prog.is_scalar(e.ty) {
            return err(e.loc, "scalar expression required");
        }
        Ok(e)
    }

    // ----- expressions ------------------------------------------------------

    fn promote(&self, t: TypeId) -> TypeId {
        match self.prog.ty(t) {
            Type::Bool => INT,
            Type::Int { size, .. } if *size < 4 => INT,
            _ => t,
        }
    }

    fn usual(&self, a: TypeId, b: TypeId) -> TypeId {
        if self.prog.is_float(a) || self.prog.is_float(b) {
            return if a == DOUBLE || b == DOUBLE { DOUBLE } else { FLOAT };
        }
        let (a, b) = (self.promote(a), self.promote(b));
        if a == ULLONG || b == ULLONG {
            ULLONG
        } else if a == LLONG || b == LLONG {
            LLONG
        } else if a == ULONG || b == ULONG || ((a == UINT || b == UINT) && (a == LONG || b == LONG)) {
            // `long` cannot represent every `unsigned int`: their common type is `unsigned long`.
            ULONG
        } else if a == UINT || b == UINT {
            UINT
        } else if a == LONG || b == LONG {
            LONG
        } else {
            INT
        }
    }

    fn is_lvalue(e: &Expr) -> bool {
        matches!(
            e.kind,
            EK::Str(_)
                | EK::Local(_)
                | EK::Global(_)
                | EK::Func(_)
                | EK::Deref(_)
                | EK::Member(..)
                | EK::BitField(..)
                | EK::Compound { .. }
        )
    }

    /// Lvalue conversion, array decay and function decay.
    fn rval(&mut self, e: Expr) -> Expr {
        if !Self::is_lvalue(&e) {
            return e;
        }
        let loc = e.loc;
        match self.prog.ty(e.ty).clone() {
            Type::Array(elem, _) => {
                let ty = self.prog.ptr_to(elem);
                Expr {
                    kind: EK::Addr(Box::new(e)),
                    ty,
                    loc,
                }
            }
            Type::Func(_) => {
                let ty = self.prog.ptr_to(e.ty);
                Expr {
                    kind: EK::Addr(Box::new(e)),
                    ty,
                    loc,
                }
            }
            _ => {
                self.may_alias_lost += self.prog.is_may_alias(e.ty) as u32;
                let ty = self.prog.unqual(e.ty);
                // A bit-field narrower than int promotes to int, whatever type it is
                // declared with (see `field_promoted`).
                let promoted = match e.kind {
                    EK::BitField(_, _, _, w) => self.field_promoted(ty, w),
                    _ => None,
                };
                let v = Expr {
                    kind: EK::Load(Box::new(e)),
                    ty,
                    loc,
                };
                match promoted {
                    Some(to) if to != ty => Expr {
                        kind: EK::Cast(Box::new(v)),
                        ty: to,
                        loc,
                    },
                    _ => v,
                }
            }
        }
    }

    /// The type the integer promotions give the value of a bit-field of `width` bits declared
    /// with the type `ty`, where that is not the promotion of `ty` itself (C11 6.3.1.1p2:
    /// "as restricted by the width, for a bit-field"): `int` for one narrower than `int`,
    /// also where it is declared `unsigned`, `long long` or `unsigned long long`, and `int`
    /// or `unsigned int` for one of 32 bits declared with a 64-bit type.  GCC 16.2.1 and
    /// clang 22.1.8 agree on these (`sizeof(+s->f)`, `s->f - 1 < 0`).  `None` where the
    /// declared type says it all: a type narrower than `int`, a bit-field of the full width
    /// of its type, and one of 33 bits or more (see `operand` for those).
    fn field_promoted(&self, ty: TypeId, width: u8) -> Option<TypeId> {
        let Type::Int { size, signed, .. } = *self.prog.ty(self.prog.unqual(ty)) else {
            return None;
        };
        match (size, width) {
            (4 | 8, w) if w < 32 => Some(INT),
            (8, 32) => Some(if signed { INT } else { UINT }),
            _ => None,
        }
    }

    /// The bit-field whose value `e` has with the type of the bit-field, where it is one: the
    /// type it is declared with, its width, and whether `e` is its value before an
    /// increment written after it.  A bit-field keeps its type, which is not the one it is
    /// declared with, through the expressions that hand a value on unchanged: an
    /// assignment to it, its increment, a comma expression that ends in it (measured on GCC
    /// 16.2.1: `sizeof(s->a = 1)` is 4 for `unsigned long long a : 20`, and `_Generic`
    /// matches none of the standard types; clang 22.1.8 gives each the declared type).  A
    /// cast, and any operator that promotes its operands, give a value of an ordinary type.
    fn field_of(&self, e: &Expr) -> Option<(TypeId, u8, bool)> {
        match &e.kind {
            EK::BitField(_, _, _, w) => Some((self.prog.unqual(e.ty), *w, false)),
            EK::Load(l) if matches!(l.kind, EK::BitField(..)) => self.field_of(l),
            EK::Assign(l, _) if matches!(l.kind, EK::BitField(..)) => self.field_of(l),
            EK::AssignOp(l, _, post) if matches!(l.kind, EK::BitField(..)) => {
                self.field_of(l).map(|(t, w, _)| (t, w, *post))
            }
            EK::Comma(_, r) => self.field_of(r),
            _ => None,
        }
    }

    /// Is the bit-field `(declared type, width, ..)` of `field_of` one whose type is not the
    /// type it is declared with: one narrower than that type.
    fn field_own_type(&self, (ty, width, _): (TypeId, u8, bool)) -> bool {
        // (A `_Bool` bit-field has the width of `_Bool`: GCC's `_Generic` matches it.)
        !matches!(self.prog.ty(ty), Type::Bool) && self.prog.size_of(ty).is_some_and(|s| (width as u32) < s * 8)
    }

    /// Does `e` have the value of a statement expression that ends in the value of a
    /// bit-field (`field_values`)?
    fn field_value_held(&self, e: &Expr) -> bool {
        match &e.kind {
            EK::Load(l) => matches!(l.kind, EK::Local(t) if self.field_values.contains(&t)),
            EK::Comma(_, r) => self.field_value_held(r),
            _ => false,
        }
    }

    /// The type of `e` where its type is asked (`_Generic`, `sizeof`, `typeof`) and `e` has
    /// the value of a bit-field narrower than the type it is declared with (`field_of`),
    /// for the bit-field itself and for each of the expressions that keep its type.
    /// Measured on GCC 16.2.1 and clang 22.1.8:
    ///
    /// - clang gives it the declared type;
    /// - GCC gives it an integer type of the bit-field's width and of the signedness of
    ///   the declared type.  For a width of 8, 16 or 32 bits that is `signed char` or
    ///   `unsigned char` (never plain `char`), `short` or `unsigned short`, `int` or
    ///   `unsigned int`, whatever the declared type (`unsigned f : 8`, `long long f : 16`,
    ///   an enumerated type).  For any other width it is none of the standard types
    ///   (`_Generic` selects `default`), of 1 byte up to 8 bits, 2 up to 16, 4 up to 32 and
    ///   8 beyond (`sizeof(s->a = 1)` is 4 for `unsigned long long a : 20`).
    ///
    /// Refused where the compiler is not known.
    fn field_type(&mut self, e: &Expr, what: &str, loc: Loc) -> Res<Asked> {
        if self.field_value_held(e) {
            return err(
                loc,
                format!(
                    "{what} of a statement expression whose value is a bit-field's: its type is the compiler's own (not modelled)"
                ),
            );
        }
        let Some(field) = self.field_of(e).filter(|f| self.field_own_type(*f)) else {
            return Ok(Asked::Plain);
        };
        let signed = matches!(self.prog.ty(field.0), Type::Int { signed: true, .. });
        match self.built_by_gcc() {
            Some(true) => Ok(match (field.1, signed) {
                (8, true) => Asked::Standard(SCHAR),
                (8, false) => Asked::Standard(UCHAR),
                (16, true) => Asked::Standard(SHORT),
                (16, false) => Asked::Standard(USHORT),
                (32, true) => Asked::Standard(INT),
                (32, false) => Asked::Standard(UINT),
                (w, _) => Asked::Own(match w {
                    0..=8 => 1,
                    9..=16 => 2,
                    17..=32 => 4,
                    _ => 8,
                }),
            }),
            Some(false) => Ok(Asked::Declared(field.0)),
            None => err(
                loc,
                format!(
                    "{what} of a bit-field narrower than its type: GCC gives it a type of the bit-field's width \
                     and clang the type it is declared with, and the compiler that built the unit is not known: \
                     name it with --compiler"
                ),
            ),
        }
    }

    /// What is followed of the type of `l op r`, of type `ty` in the model: the operands'
    /// types `lt` and `rt` with what was followed of each.  A sum with a `long double` is
    /// one, a pointer moved keeps its type, and an integer result is of the type the usual
    /// arithmetic conversions give, never plain `char` or an enumerated type (measured:
    /// `e + 0` of an `enum E e` is compatible with another enumerated type of the same
    /// integer type, to GCC and clang).  The same holds for a conditional expression of
    /// two arithmetic operands.
    fn binary_exact(&self, ty: TypeId, (lt, lx): (TypeId, Xq), (rt, rx): (TypeId, Xq)) -> Xq {
        let p = &*self.prog;
        let long_double = |t: TypeId, x: &Xq| match x.x {
            _ if p.unqual(t) != DOUBLE => Some(false),
            Exact::Leaf(Leaf::LongDouble) => Some(true),
            Exact::Leaf(Leaf::Plain) => Some(false),
            _ => None,
        };
        let pointer = |t: TypeId| matches!(p.ty(p.unqual(t)), Type::Ptr(_) | Type::Array(..));
        match p.ty(ty) {
            Type::Float { size: 8 } => match (long_double(lt, &lx), long_double(rt, &rx)) {
                (Some(a), Some(b)) => Xq::leaf(if a || b { Leaf::LongDouble } else { Leaf::Plain }),
                _ => Xq::default(),
            },
            Type::Ptr(_) => match (pointer(lt), pointer(rt)) {
                (true, false) => lx.value(),
                (false, true) => rx.value(),
                _ => Xq::default(),
            },
            Type::Int { .. } | Type::Bool | Type::Float { .. } => Xq::leaf(Leaf::Plain),
            _ => Xq::default(),
        }
    }

    /// The compiler that built the unit being parsed, for what GCC and clang do differently:
    /// `Some(true)` for GCC, `Some(false)` for clang, `None` where it is not known.  A result
    /// that rests on it says so where the compiler is only assumed.
    fn built_by_gcc(&mut self) -> Option<bool> {
        self.prog.enum_rule_used = true;
        match self.prog.parsed_by {
            super::target::Compiler::Gcc(..) => Some(true),
            super::target::Compiler::Clang(..) => Some(false),
            _ => None,
        }
    }

    /// The value of `e` as an operand that is promoted (of an arithmetic operator, of a
    /// conditional expression, of `switch`, an argument without a parameter): `rval`, and
    /// for the value of a bit-field that kept the bit-field's type (`field_of`) the
    /// promotion of that type.
    ///
    /// - An assignment to a bit-field narrower than `int`, or its increment written before
    ///   it, promotes to `int` like a read of it (`(s->f = 7) - 8 < 0` is true for
    ///   `unsigned f : 3` with both compilers).
    /// - Its value before an increment written after it (`s->f++`) has the bit-field's
    ///   type to GCC and the declared type to clang: `(s->f++) - 8 < 0` is true with GCC
    ///   and false with clang.  The compiler of the unit decides.
    /// - A bit-field of 33 to 63 bits has to GCC a type of its own width, in which it
    ///   computes (`s->h << 30` loses the bits above the width, a comparison with `-1`
    ///   converts the `-1` to that width): not modelled.  clang computes in the declared
    ///   type, which is what is done here.
    fn operand(&mut self, e: Expr, loc: Loc) -> Res<Expr> {
        let Some(field) = self.field_of(&e) else {
            return Ok(self.rval(e));
        };
        let (decl, width, post) = field;
        let e = self.rval(e);
        if width > 32 && self.field_own_type(field) {
            return match self.built_by_gcc() {
                Some(false) => Ok(e),
                Some(true) => err(
                    loc,
                    format!(
                        "arithmetic on a bit-field of {width} bits: GCC computes in a type of that width (not modelled)"
                    ),
                ),
                None => err(
                    loc,
                    format!(
                        "arithmetic on a bit-field of {width} bits: GCC computes in a type of that width and clang \
                         in the declared type, and the compiler that built the unit is not known: name it with \
                         --compiler"
                    ),
                ),
            };
        }
        let Some(to) = self.field_promoted(decl, width) else {
            return Ok(e);
        };
        if to == e.ty {
            return Ok(e);
        }
        if post {
            match self.built_by_gcc() {
                Some(true) => {}
                Some(false) => return Ok(e),
                None => {
                    return err(
                        loc,
                        "the value of a bit-field before its increment (`s->f++`) is promoted to int by GCC and \
                         has the declared type to clang, and the compiler that built the unit is not known: name \
                         it with --compiler",
                    );
                }
            }
        }
        Ok(Expr {
            kind: EK::Cast(Box::new(e)),
            ty: to,
            loc,
        })
    }

    /// The old value `prev` of the bit-field `lv` in `lv op= x`, as the operand it is:
    /// promoted as a read of the bit-field is (`s->f /= -1` divides an `int` for `unsigned
    /// f : 3`).  For one of 33 to 63 bits the result of `/` and `%` depends on the type
    /// GCC computes in (`operand`); the other operators give the same bits of the width
    /// in either type.
    fn field_prev(&mut self, lv: &Expr, prev: Expr, op: &str, loc: Loc) -> Res<Expr> {
        let EK::BitField(_, _, _, width) = lv.kind else {
            return Ok(prev);
        };
        if width > 32 && self.field_own_type((prev.ty, width, false)) && matches!(op, "/" | "%") {
            if self.built_by_gcc() != Some(false) {
                return err(
                    loc,
                    format!(
                        "division of a bit-field of {width} bits: GCC computes in a type of that width (not \
                         modelled), clang in the declared type: only a unit known to be clang's is read"
                    ),
                );
            }
            return Ok(prev);
        }
        Ok(match self.field_promoted(prev.ty, width) {
            Some(to) if to != prev.ty => Expr {
                kind: EK::Cast(Box::new(prev)),
                ty: to,
                loc,
            },
            _ => prev,
        })
    }

    /// Convert to an rvalue of type `ty`.
    fn conv(&mut self, e: Expr, ty: TypeId) -> Expr {
        let e = self.rval(e);
        if e.ty == ty {
            return e;
        }
        let loc = e.loc;
        Expr {
            kind: EK::Cast(Box::new(e)),
            ty,
            loc,
        }
    }

    /// A GNU statement expression whose statements `stmts` include control flow (see
    /// [`StmtExpr`]).  Its value is that of its last statement if that is an expression
    /// statement (GCC's rule), else it has type `void`.  The value is assigned to a new hidden
    /// local at the end of the statements, and the expression reads that local; `lower` places
    /// the statements where the expression is evaluated.  Control flow inside is that of
    /// ordinary statements of the function: a `break` or `continue` outside a loop or `switch`
    /// of its own binds to the loop or `switch` the expression is in, a `return` returns from
    /// the function, a `goto` may leave the expression.
    fn stmt_expr(&mut self, mut stmts: Vec<Stmt>, loc: Loc) -> Res<Expr> {
        if self.scopes.len() < 2 {
            return err(loc, "statement expression outside a function");
        }
        let t = self.locals.len() as u32;
        // The value: the last statement, an expression statement, maybe followed by the
        // markers `stmt` adds when it ends the scope of what the statement declared.
        let marker = |s: &Stmt| matches!(&s.kind, SK::Expr(e) if matches!(e.kind, EK::VlaLive(_) | EK::ScopeEnd(_) | EK::RoundEnd(_)));
        let value: Option<&mut Stmt> = match stmts.last_mut() {
            Some(s) if matches!(&s.kind, SK::Expr(e) if e.ty != VOID) && !marker(s) => Some(s),
            Some(Stmt { kind: SK::Block(v), .. })
                if v.len() > 1
                    && matches!(&v[0].kind, SK::Expr(e) if e.ty != VOID)
                    && !marker(&v[0])
                    && v[1..].iter().all(marker) =>
            {
                Some(&mut v[0])
            }
            _ => None,
        };
        let Some(value) = value else {
            self.locals.push(Local {
                name: "<stmt-expr>".into(),
                ty: INT,
            });
            self.prog.stmt_exprs.insert(t, StmtExpr { stmts, void: true });
            let read = Expr {
                kind: EK::Load(Box::new(Expr {
                    kind: EK::Local(t),
                    ty: INT,
                    loc,
                })),
                ty: INT,
                loc,
            };
            return Ok(Expr {
                kind: EK::Cast(Box::new(read)),
                ty: VOID,
                loc,
            });
        };
        let SK::Expr(e) = std::mem::replace(&mut value.kind, SK::Empty) else {
            return err(loc, "unexpected statement in a statement expression");
        };
        // The value of a bit-field narrower than its type (measured on GCC 16.2.1 and clang
        // 22.1.8, `({ s->f; }) - 8 < 0` for `unsigned f : 3` and `sizeof(({ s->f; }))`): to
        // GCC the statement expression has the bit-field's type, so its value is promoted
        // as the bit-field's is, here, and a query of its type is refused (`field_type`);
        // to clang it has the declared type, whichever of the expressions that keep a
        // bit-field's type it ends in.
        let e = match self.field_of(&e).filter(|f| self.field_own_type(*f)) {
            None => self.operand(e, loc)?,
            Some((decl, width, _)) => match self.built_by_gcc() {
                Some(false) => e,
                Some(true) => {
                    self.field_values.insert(t);
                    self.operand(e, loc)?
                }
                // (The same value either way where the declared type promotes as the
                // bit-field does.)
                None if width <= 32 && self.field_promoted(decl, width).is_none() => {
                    self.field_values.insert(t);
                    self.operand(e, loc)?
                }
                None => {
                    return err(
                        loc,
                        "a statement expression whose value is a bit-field's has the type of the bit-field to GCC \
                         and the type it is declared with to clang, and the compiler that built the unit is not \
                         known: name it with --compiler",
                    );
                }
            },
        };
        let ty = e.ty;
        self.locals.push(Local {
            name: "<stmt-expr>".into(),
            ty,
        });
        let local = Expr {
            kind: EK::Local(t),
            ty,
            loc,
        };
        let vloc = e.loc;
        value.kind = SK::Expr(Expr {
            kind: EK::Assign(Box::new(local.clone()), Box::new(e)),
            ty,
            loc: vloc,
        });
        self.prog.stmt_exprs.insert(t, StmtExpr { stmts, void: false });
        Ok(Expr {
            kind: EK::Load(Box::new(local)),
            ty,
            loc,
        })
    }

    /// The result and parameter types of the built-in `name` of `BUILTINS`, where the table's
    /// are not its prototype's: `long __builtin_labs(long)` where `long` is a type of its
    /// own, and `uint32_t __builtin_bswap32(uint32_t)`, whose `uint32_t` is `unsigned long`
    /// to GCC and `unsigned int` to clang (measured with `_Generic` on both).  The values
    /// are the same either way; the type shows in `_Generic`, `typeof` and what the result
    /// is combined with.
    fn builtin_types(&mut self, name: &str, ret: TypeId, params: &[TypeId], loc: Loc) -> Res<(TypeId, Vec<TypeId>)> {
        let all = |t: TypeId| (t, vec![t; params.len()]);
        if !self.prog.distinct_long {
            return Ok((ret, params.to_vec()));
        }
        Ok(match name {
            "__builtin_labs" => all(LONG),
            "__builtin_bswap32" => {
                self.prog.enum_rule_used = true;
                match self.prog.parsed_by {
                    super::target::Compiler::Gcc(..) => all(ULONG),
                    super::target::Compiler::Clang(..) => all(UINT),
                    _ => {
                        return err(
                            loc,
                            "the type of __builtin_bswap32 (uint32_t) is unsigned long to GCC and unsigned int \
                             to clang, and the compiler that built the unit is not known: name it with \
                             --compiler",
                        );
                    }
                }
            }
            _ => (ret, params.to_vec()),
        })
    }

    /// The type of a character with the prefix `L` (`wchar_t`), `u` (`char16_t`) or `U`
    /// (`char32_t`), in a character constant or a string literal.  GCC and clang agree on
    /// `unsigned int` for `wchar_t` (`unsigned short` under -fshort-wchar) and on `unsigned
    /// short` for `char16_t`; `char32_t` is `unsigned long` to GCC and `unsigned int` to
    /// clang (measured with `_Generic`; their `__CHAR32_TYPE__` say the same).
    fn wide_type(&mut self, prefix: u8, loc: Loc) -> Res<TypeId> {
        Ok(match prefix {
            b'u' => USHORT,
            b'L' if self.prog.short_wchar => USHORT,
            b'L' => UINT,
            // (Read with `long` as `int`, the two compilers' types are one.)
            _ if !self.prog.distinct_long => UINT,
            _ => {
                self.prog.enum_rule_used = true;
                match self.prog.parsed_by {
                    super::target::Compiler::Gcc(..) => ULONG,
                    super::target::Compiler::Clang(..) => UINT,
                    _ => {
                        return err(
                            loc,
                            "the type of a `U` character (char32_t) is unsigned long to GCC and unsigned int \
                             to clang, and the compiler that built the unit is not known: name it with \
                             --compiler",
                        );
                    }
                }
            }
        })
    }

    /// The type of an integer constant of value `v` with the suffix `u` (`unsigned`) and
    /// `longs` times `l`, decimal or not: the first type of its list that holds the value
    /// (C11 6.4.4.1p5), `int` and `long` having 32 bits and `long long` 64.  A decimal
    /// constant no signed type holds has no type in C; GCC gives it the type `long long`
    /// (the value wraps) and clang `unsigned long long`, each with a warning.
    fn int_constant_type(&mut self, v: u64, unsigned: bool, longs: u8, decimal: bool, loc: Loc) -> Res<TypeId> {
        let (long, ulong) = if self.prog.distinct_long {
            (LONG, ULONG)
        } else {
            (INT, UINT)
        };
        let (int32, uint32, int64) = (v <= i32::MAX as u64, v <= u32::MAX as u64, v <= i64::MAX as u64);
        Ok(match (unsigned, longs) {
            (true, 0) if uint32 => UINT,
            (true, 1) if uint32 => ulong,
            (true, _) => ULLONG,
            (false, 0) if int32 => INT,
            (false, 1) if int32 => long,
            (false, 0) if uint32 && !decimal => UINT,
            (false, 1) if uint32 && !decimal => ulong,
            (false, _) if int64 => LLONG,
            (false, _) if !decimal => ULLONG,
            (false, _) => {
                self.prog.enum_rule_used = true;
                match self.prog.parsed_by {
                    super::target::Compiler::Gcc(..) => LLONG,
                    super::target::Compiler::Clang(..) => ULLONG,
                    _ => {
                        return err(
                            loc,
                            "a decimal constant above LLONG_MAX without `u`: GCC gives it the type long long, \
                             clang unsigned long long, and the compiler that built the unit is not known: \
                             name it with --compiler",
                        );
                    }
                }
            }
        })
    }

    fn konst(&self, v: u64, ty: TypeId, loc: Loc) -> Expr {
        Expr {
            kind: EK::Const(v),
            ty,
            loc,
        }
    }

    /// The value of `e` (`rval`), which for a bit-field is its value with the type of the
    /// bit-field, not promoted: what the right operand of a comma and the last expression
    /// of a statement expression hand on (`field_of`).
    fn field_kept(&mut self, e: Expr) -> Expr {
        if !matches!(e.kind, EK::BitField(..)) {
            return self.rval(e);
        }
        self.may_alias_lost += self.prog.is_may_alias(e.ty) as u32;
        let (ty, loc) = (self.prog.unqual(e.ty), e.loc);
        Expr {
            kind: EK::Load(Box::new(e)),
            ty,
            loc,
        }
    }

    fn expr(&mut self) -> Res<Expr> {
        let from = self.pos;
        let mut e = self.assign()?;
        while self.is(",") {
            let loc = self.loc();
            self.pos += 1;
            let l = self.rval(e);
            let right = self.pos;
            let r = self.assign()?;
            let rx = self.exact_of(right, &r).value();
            // (The value of a bit-field keeps the bit-field's type through a comma: it is
            // promoted where the comma expression is an operand, see `field_of`.)
            let r = self.field_kept(r);
            let ty = r.ty;
            e = Expr {
                kind: EK::Comma(Box::new(l), Box::new(r)),
                ty,
                loc,
            };
            self.set_exact(from, ty, rx);
        }
        Ok(e)
    }

    fn const_expr(&mut self) -> Res<u64> {
        let e = self.cond()?;
        let e = self.rval(e);
        match self.fold(&e) {
            Some(v) => Ok(v),
            None => err(e.loc, "constant expression expected"),
        }
    }

    fn assign(&mut self) -> Res<Expr> {
        let from = self.pos;
        let lhs = self.cond()?;
        // (An assignment has the type of its left operand, without the qualifiers.)
        let lx = self.exact_of(from, &lhs).value();
        let loc = self.loc();
        let Tok::Punct(p) = self.tok().tok else {
            return Ok(lhs);
        };
        if p == "=" {
            self.pos += 1;
            let rhs = self.assign()?;
            let ty = self.prog.unqual(lhs.ty);
            if matches!(self.prog.ty(ty), Type::Array(..)) || !Self::is_lvalue(&lhs) {
                return err(loc, "assignment to non-lvalue");
            }
            let rhs = self.conv(rhs, ty);
            self.set_exact(from, ty, lx);
            return Ok(Expr {
                kind: EK::Assign(Box::new(lhs), Box::new(rhs)),
                ty,
                loc,
            });
        }
        let op = match p {
            "+=" => "+",
            "-=" => "-",
            "*=" => "*",
            "/=" => "/",
            "%=" => "%",
            "&=" => "&",
            "|=" => "|",
            "^=" => "^",
            "<<=" => "<<",
            ">>=" => ">>",
            _ => return Ok(lhs),
        };
        self.pos += 1;
        let rhs = self.assign()?;
        let ty = self.prog.unqual(lhs.ty);
        if !Self::is_lvalue(&lhs) {
            return err(loc, "assignment to non-lvalue");
        }
        let prev = Expr {
            kind: EK::Prev,
            ty,
            loc,
        };
        let prev = self.field_prev(&lhs, prev, op, loc)?;
        let v = self.binop(op, prev, rhs, loc)?;
        let v = self.conv(v, ty);
        self.set_exact(from, ty, lx);
        Ok(Expr {
            kind: EK::AssignOp(Box::new(lhs), Box::new(v), false),
            ty,
            loc,
        })
    }

    fn cond(&mut self) -> Res<Expr> {
        self.nested()?;
        let from = self.pos;
        let c = self.binary(0)?;
        if !self.is("?") {
            return Ok(c);
        }
        // (What is followed of the types of the second and third operands: `exact`.)
        let mut xa = Xq::default();
        let (loc, asked) = (self.loc(), self.pos);
        self.pos += 1;
        let c = self.rval(c);
        if self.prog.is_vector(c.ty) {
            return err(loc, "vector condition is not modelled");
        }
        let (c, a) = if self.is(":") {
            // GNU `a ?: b`: the first operand is evaluated once and is also the result.
            if self.fold(&c).is_some() {
                (c.clone(), c)
            } else if self.scopes.len() > 1 && self.prog.is_scalar(c.ty) {
                let var = self.locals.len() as u32;
                let ty = c.ty;
                self.locals.push(Local { name: "".into(), ty });
                let cloc = c.loc;
                let lv = Expr {
                    kind: EK::Compound {
                        var,
                        zero: false,
                        items: vec![(0, c)],
                    },
                    ty,
                    loc: cloc,
                };
                let pty = self.prog.ptr_to(ty);
                let init = Expr {
                    kind: EK::Addr(Box::new(lv)),
                    ty: pty,
                    loc: cloc,
                };
                let local = Expr {
                    kind: EK::Local(var),
                    ty,
                    loc: cloc,
                };
                let load = Expr {
                    kind: EK::Load(Box::new(local)),
                    ty,
                    loc: cloc,
                };
                let first = Expr {
                    kind: EK::Comma(Box::new(init), Box::new(load.clone())),
                    ty,
                    loc: cloc,
                };
                (first, load)
            } else {
                return err(loc, "conditional with omitted operand is not modelled here");
            }
        } else {
            let a = self.expr()?;
            xa = self.exact_of(asked + 1, &a).value();
            (c, a)
        };
        // (The tokens of the second operand, none where it is omitted, and of the third.)
        let second = (asked + 1, self.pos);
        self.expect(":")?;
        let third = self.pos;
        let b = self.cond()?;
        let xb = self.exact_of(third, &b).value();
        let third = (third, self.pos);
        let (a, b) = (self.operand(a, loc)?, self.operand(b, loc)?);
        let nulls = (self.null_constant(&a, second), self.null_constant(&b, third));
        let ty = if self.prog.is_arith(a.ty) && self.prog.is_arith(b.ty) {
            self.usual(a.ty, b.ty)
        } else if let Some(ty) = self.cond_of_pointers(&a, &b, nulls) {
            ty
        } else if self.prog.is_ptr(a.ty) && (!self.prog.is_ptr(b.ty) || self.prog.pointee(a.ty) != Some(VOID)) {
            a.ty
        } else if self.prog.is_ptr(b.ty) {
            b.ty
        } else {
            a.ty
        };
        // Two arithmetic operands: the type of their sum.  Two operands of one type, all
        // of it followed: that type (the composite of a type with itself, C11 6.5.15p6).
        // Anything else (a null pointer constant, pointers to two types that differ in a
        // qualifier, a pointer to `void`) is not followed.
        let x = if self.prog.is_arith(a.ty) && self.prog.is_arith(b.ty) {
            self.binary_exact(ty, (a.ty, xa), (b.ty, xb))
        } else if a.ty == b.ty && a.ty == ty && xa == xb && xa.quals == Some(0) && xa.x.settled() {
            xa
        } else {
            Xq::default()
        };
        let (a, b) = (self.conv(a, ty), self.conv(b, ty));
        self.set_exact(from, ty, x);
        Ok(Expr {
            kind: EK::Cond(Box::new(c), Box::new(a), Box::new(b)),
            ty,
            loc,
        })
    }

    /// The type of a conditional expression whose second and third operands `a` and `b` are
    /// two pointers, where it is not known (`Program::untold_pointer`):
    ///
    /// - the two point to two types (neither of them `void`), which their compiler either
    ///   takes for compatible or gives the type `void *`;
    /// - the two point to one type that may be two, `long` being read as `int`
    ///   (`Program::long_not_told`);
    /// - one is a pointer to `void` that is not written as a null pointer constant (`nulls`,
    ///   of `a` and of `b`: `null_constant`), which leaves the type of the other (C11
    ///   6.5.15p6): the type is `void *` (`(c ? p : v) + 1` steps by one byte in GNU C)
    ///   unless its compiler has the operand for such a constant after all.
    fn cond_of_pointers(&mut self, a: &Expr, b: &Expr, nulls: (bool, bool)) -> Option<TypeId> {
        let (pa, pb) = (self.prog.pointee(a.ty)?, self.prog.pointee(b.ty)?);
        let (pa, pb) = (self.prog.without_may_alias(pa), self.prog.without_may_alias(pb));
        // (An atomic type is another type than the one it is made of, C11 6.2.5p20.)
        let atomic = self.prog.is_atomic(pa) != self.prog.is_atomic(pb);
        let (pa, pb) = (self.prog.unqual(pa), self.prog.unqual(pb));
        let alike = pa == pb && !atomic;
        let known = match (pa == VOID, pb == VOID) {
            (true, true) => true,
            (true, false) => nulls.0,
            (false, true) => nulls.1,
            (false, false) => alike && !self.prog.long_not_told(pa),
        };
        // (Two pointers to functions that read alike: what a call through the expression
        // is made with, see `Program::untold_read`.)
        let read = (alike && matches!(self.prog.ty(pa), Type::Func(_))).then_some(a.ty);
        (!known).then(|| self.prog.untold_pointer(read))
    }

    /// Is `e`, read from the tokens `at` (first, one past the last), written as a null
    /// pointer constant of type `void *`: `(void *)0`, an integer constant zero converted
    /// to `void *` (C11 6.3.2.3p3), in parentheses or not?  By its spelling, since that is
    /// what makes it one and the compilers differ on the rest (`(void *)(void *)0` and
    /// `(const void *)0` are none to GCC, and `const` is no part of a type here): another
    /// spelling of such a constant is not known to be one.
    fn null_constant(&self, e: &Expr, at: (usize, usize)) -> bool {
        let (mut from, mut to) = at;
        let punct = |i: usize, p: &str| self.toks.get(i).is_some_and(|t| t.is_punct(p));
        while to > from + 5 && punct(from, "(") && punct(to - 1, ")") {
            (from, to) = (from + 1, to - 1);
        }
        to == from + 5
            && punct(from, "(")
            && self.toks[from + 1].ident().is_some_and(|s| &**s == "void")
            && punct(from + 2, "*")
            && punct(from + 3, ")")
            && matches!(&self.toks[from + 4].tok, Tok::Num(n) if matches!(parse_int(n), Some((0, ..))))
            && self.prog.pointee(e.ty) == Some(VOID)
            && matches!(&e.kind, EK::Cast(z) if matches!(z.kind, EK::Const(0)) && self.prog.is_integer(z.ty))
    }

    /// Refuses what depends on the type `t` where that is not known (`Program::untold`).
    fn told(&self, t: TypeId, what: &str, loc: Loc) -> Res<()> {
        if self.prog.untold(t) {
            return err(loc, format!("{what}: {UNTOLD}"));
        }
        Ok(())
    }

    fn binary(&mut self, min: u8) -> Res<Expr> {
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
        let from = self.pos;
        let mut l = self.cast()?;
        let mut lx = self.exact_of(from, &l);
        loop {
            let Tok::Punct(p) = self.tok().tok else {
                return Ok(l);
            };
            let Some(&(op, prec)) = OPS.iter().find(|(o, pr)| *o == p && *pr >= min) else {
                return Ok(l);
            };
            let loc = self.loc();
            self.pos += 1;
            let right = self.pos;
            let r = self.binary(prec + 1)?;
            let rx = self.exact_of(right, &r);
            let (lt, rt) = (l.ty, r.ty);
            l = self.binop(op, l, r, loc)?;
            lx = self.binary_exact(l.ty, (lt, lx), (rt, rx));
            self.set_exact(from, l.ty, lx.clone());
        }
    }

    fn pointer_add(&mut self, ptr: Expr, index: Expr, loc: Loc) -> Res<Expr> {
        let ty = ptr.ty;
        self.told(ty, "pointer arithmetic", loc)?;
        let elem = self.prog.pointee(ty).unwrap();
        let (offset, scale) = if let Some(bytes) = self.row_size(elem, loc) {
            // Compute the byte offset modulo the address width. Preserve
            // the sign of the index for steps backwards into the array.
            let count = index.ty;
            let offset = self.binop("*", index, bytes, loc)?;
            (self.conv(offset, count), 1)
        } else if let Some(size) = self.prog.size_of(elem) {
            (index, size.max(1))
        } else {
            return err(loc, "pointer arithmetic on an element of unknown size");
        };
        Ok(Expr {
            kind: EK::PtrAdd(Box::new(ptr), Box::new(offset), scale),
            ty,
            loc,
        })
    }

    fn binop(&mut self, op: &str, l: Expr, r: Expr, loc: Loc) -> Res<Expr> {
        let (l, r) = if op == "&&" || op == "||" {
            (self.rval(l), self.rval(r))
        } else {
            (self.operand(l, loc)?, self.operand(r, loc)?)
        };
        if self.prog.is_vector(l.ty) || self.prog.is_vector(r.ty) {
            return err(loc, format!("vector operator {op} is not modelled"));
        }
        let bx = Box::new;
        if op == "&&" || op == "||" {
            let kind = if op == "&&" {
                EK::LogAnd(bx(l), bx(r))
            } else {
                EK::LogOr(bx(l), bx(r))
            };
            return Ok(Expr { kind, ty: INT, loc });
        }
        let (lp, rp) = (self.prog.is_ptr(l.ty), self.prog.is_ptr(r.ty));
        // The count of `p + n` keeps the value of its type: an `unsigned int` is not read as
        // an `int` (whose negative values step back), so that `p + u` stays apart from
        // `p + (int)u` (see the count in `CExec::pointer`).
        let count = |s: &mut Self, e: Expr| {
            if matches!(
                s.prog.ty(s.prog.unqual(e.ty)),
                Type::Int {
                    signed: false,
                    size: 4,
                    ..
                }
            ) {
                e
            } else {
                s.conv(e, INT)
            }
        };
        match op {
            "+" | "-" if lp && !rp => {
                let mut idx = if op == "+" { count(self, r) } else { self.conv(r, INT) };
                if op == "-" {
                    idx = Expr {
                        kind: EK::Neg(bx(idx)),
                        ty: INT,
                        loc,
                    };
                }
                return self.pointer_add(l, idx, loc);
            }
            "+" if rp && !lp => {
                let idx = count(self, l);
                return self.pointer_add(r, idx, loc);
            }
            "-" if lp && rp => {
                self.told(l.ty, "pointer subtraction", loc)?;
                self.told(r.ty, "pointer subtraction", loc)?;
                let elem = self.prog.pointee(l.ty).unwrap();
                let row = self.row_size(elem, loc);
                let es = match (self.prog.size_of(elem), &row) {
                    (Some(s), _) => s.max(1),
                    (_, Some(_)) => 1,
                    _ => return err(loc, "pointer subtraction on an element of unknown size"),
                };
                let diff = Expr {
                    kind: EK::PtrDiff(bx(l), bx(r), es),
                    ty: INT,
                    loc,
                };
                if let Some(bytes) = row {
                    let divisor = self.conv(bytes, INT);
                    return self.binop("/", diff, divisor, loc);
                }
                return Ok(diff);
            }
            "==" | "!=" | "<" | ">" | "<=" | ">=" => {
                let (l, r) = if lp || rp {
                    let ty = if lp { l.ty } else { r.ty };
                    (self.conv(l, ty), self.conv(r, ty))
                } else {
                    let ty = self.usual(l.ty, r.ty);
                    (self.conv(l, ty), self.conv(r, ty))
                };
                let kind = match op {
                    "==" => EK::Bin(BinOp::Eq, bx(l), bx(r)),
                    "!=" => EK::Bin(BinOp::Ne, bx(l), bx(r)),
                    "<" => EK::Bin(BinOp::Lt, bx(l), bx(r)),
                    "<=" => EK::Bin(BinOp::Le, bx(l), bx(r)),
                    ">" => EK::Bin(BinOp::Lt, bx(r), bx(l)),
                    _ => EK::Bin(BinOp::Le, bx(r), bx(l)),
                };
                return Ok(Expr { kind, ty: INT, loc });
            }
            "<<" | ">>" => {
                let ty = self.promote(l.ty);
                let rt = self.promote(r.ty);
                let (l, r) = (self.conv(l, ty), self.conv(r, rt));
                let b = if op == "<<" { BinOp::Shl } else { BinOp::Shr };
                return Ok(Expr {
                    kind: EK::Bin(b, bx(l), bx(r)),
                    ty,
                    loc,
                });
            }
            _ => {}
        }
        if !self.prog.is_arith(l.ty) || !self.prog.is_arith(r.ty) {
            return err(loc, format!("invalid operands to binary {op}"));
        }
        let ty = self.usual(l.ty, r.ty);
        let (l, r) = (self.conv(l, ty), self.conv(r, ty));
        let b = match op {
            "+" => BinOp::Add,
            "-" => BinOp::Sub,
            "*" => BinOp::Mul,
            "/" => BinOp::Div,
            "%" => BinOp::Rem,
            "&" => BinOp::And,
            "|" => BinOp::Or,
            "^" => BinOp::Xor,
            _ => return err(loc, format!("unknown operator {op}")),
        };
        Ok(Expr {
            kind: EK::Bin(b, bx(l), bx(r)),
            ty,
            loc,
        })
    }

    fn cast(&mut self) -> Res<Expr> {
        if self.is("(") && self.is_typename_at(1) {
            let loc = self.loc();
            let from = self.pos;
            self.pos += 1;
            let (ty, is_const, is_volatile) = if self.scopes.len() < 2 {
                // (Outside functions the qualifiers matter: a compound literal there is an
                // object of its own, `const` or not, as a declared one is.)
                let saved = self.last_const;
                let (base, spec) = self.declspec()?;
                self.last_const = spec.is_const;
                let mut d = self.declarator(base, self.xs[spec.x as usize].clone())?;
                self.last_const = saved;
                if d.name.is_some() {
                    return err(d.loc, "unexpected identifier in type name");
                }
                self.type_x = std::mem::take(&mut d.x);
                d.ty = self.take_may_alias(d.ty);
                self.may_alias_lost += self.prog.is_may_alias(d.ty) as u32;
                (d.ty, d.is_const, self.prog.object_is_volatile(d.ty))
            } else {
                (self.type_name()?, false, false)
            };
            // (What is followed of the type named: the type of a compound literal, and
            // without its qualifiers that of a cast.)
            let tx = std::mem::take(&mut self.type_x);
            self.expect(")")?;
            if self.is("{") {
                if self.scopes.len() < 2 {
                    let e = self.file_literal(ty, is_const, is_volatile, loc)?;
                    self.set_exact(from, e.ty, tx);
                    return self.postfix_ops(e);
                }
                let var = self.locals.len() as u32;
                self.locals.push(Local { name: "".into(), ty });
                self.literal_locals.push(var);
                let mut items = Vec::new();
                let ty = self.initializer(ty, 0, &mut items, true)?;
                self.locals[var as usize].ty = ty;
                let aggregate = matches!(self.prog.ty(ty), Type::Array(..) | Type::Record(_));
                let e = Expr {
                    kind: EK::Compound {
                        var,
                        zero: aggregate,
                        items,
                    },
                    ty,
                    loc,
                };
                self.set_exact(from, e.ty, tx);
                return self.postfix_ops(e);
            }
            let ty = self.prog.unqual(ty);
            let e = self.cast()?;
            let e = self.rval(e);
            self.set_exact(from, ty, Xq::of(tx.x));
            // (A product cast to its own floating type keeps the cast: the cast removes extra
            // range and precision, so the product cannot be contracted with a sum around it,
            // see `CExec::contraction`.)
            let product = matches!(e.kind, EK::Bin(BinOp::Mul, ..)) && self.prog.is_float(ty);
            // (Nor is the value of a bit-field that kept the bit-field's type one of the
            // type it is declared with until it is cast to it: see `field_of`.)
            if e.ty == ty && !product && self.field_of(&e).is_none() {
                // Still an rvalue; wrap so it is not mistaken for an lvalue.
                return Ok(e);
            }
            return Ok(Expr {
                kind: EK::Cast(Box::new(e)),
                ty,
                loc,
            });
        }
        self.unary()
    }

    /// A compound literal outside any function, at its `{`: an unnamed object of static
    /// storage duration (C11 6.5.2.5p5) whose initializer is constant (6.5.2.5p3), as an
    /// lvalue.  It is a static object of the unit like a declared one: its initial contents
    /// are compared with the binary's copy, and code is verified against that copy (see
    /// `Global::literal` for where it is looked for).
    fn file_literal(&mut self, ty: TypeId, is_const: bool, is_volatile: bool, loc: Loc) -> Res<Expr> {
        let key = self.pos;
        let mut items = Vec::new();
        let ty = self.initializer(ty, 0, &mut items, true)?;
        let id = match self.file_literals.get(&key) {
            Some(&id) => id,
            None => {
                // (GCC numbers it when its initializer ends.)
                let n = self.literal_count;
                self.literal_count += 1;
                let id = self.prog.globals.len() as u32;
                self.prog.globals.push(Global {
                    name: format!("__compound_literal.{n}").into(),
                    ty,
                    is_static: true,
                    is_local_static: false,
                    is_const,
                    is_volatile,
                    defined: true,
                    init: None,
                    loc,
                    literal: true,
                });
                self.file_literals.insert(key, id);
                self.static_init(id, ty, items, loc)?;
                id
            }
        };
        Ok(Expr {
            kind: EK::Global(id),
            ty,
            loc,
        })
    }

    fn unary(&mut self) -> Res<Expr> {
        self.nested()?;
        let loc = self.loc();
        let bx = Box::new;
        if let Tok::Punct(p) = self.tok().tok {
            match p {
                "&&" if self.peek_at(1).ident().is_some() => {
                    if !self.label_init {
                        return err(loc, "computed goto (address of a label) is not modelled");
                    }
                    self.pos += 1;
                    let l = self.ident()?;
                    return Ok(Expr {
                        kind: EK::LabelAddr(l),
                        ty: self.prog.ptr_to(VOID),
                        loc,
                    });
                }
                "+" | "-" | "~" => {
                    let from = self.pos;
                    self.pos += 1;
                    self.ex = None;
                    let e = self.cast()?;
                    let x = self.exact_of(from + 1, &e);
                    let e = self.operand(e, loc)?;
                    // (`-x` is a `long double` where `x` is one, and of the promoted type,
                    // no enumerated type, where `x` is an integer.)
                    if e.ty == DOUBLE && matches!(x.x, Exact::Leaf(_)) {
                        self.set_exact(from, DOUBLE, Xq::of(x.x));
                    } else if matches!(self.prog.ty(e.ty), Type::Int { .. } | Type::Float { size: 4 }) {
                        self.set_exact(from, e.ty, Xq::leaf(Leaf::Plain));
                    } else {
                        self.ex = None;
                    }
                    if self.prog.is_vector(e.ty) {
                        return err(loc, format!("vector operator {p} is not modelled"));
                    }
                    if !self.prog.is_arith(e.ty) {
                        return err(loc, "arithmetic operand required");
                    }
                    let ty = self.promote(e.ty);
                    let e = self.conv(e, ty);
                    return Ok(match p {
                        // (The promoted value of a bit-field is not one that keeps the
                        // bit-field's type: `field_of`.)
                        "+" if self.field_of(&e).is_some() => Expr {
                            kind: EK::Cast(bx(e)),
                            ty,
                            loc,
                        },
                        "+" => e,
                        "-" => Expr {
                            kind: EK::Neg(bx(e)),
                            ty,
                            loc,
                        },
                        _ => Expr {
                            kind: EK::BitNot(bx(e)),
                            ty,
                            loc,
                        },
                    });
                }
                "!" => {
                    self.pos += 1;
                    let e = self.cast()?;
                    let e = self.rval(e);
                    if self.prog.is_vector(e.ty) {
                        return err(loc, "logical negation of a vector is not modelled");
                    }
                    return Ok(Expr {
                        kind: EK::LogNot(bx(e)),
                        ty: INT,
                        loc,
                    });
                }
                "&" => {
                    let from = self.pos;
                    self.pos += 1;
                    self.ex = None;
                    let e = self.cast()?;
                    if !Self::is_lvalue(&e) || matches!(e.kind, EK::BitField(..)) {
                        return err(loc, "cannot take the address of an rvalue or bit-field");
                    }
                    let ty = self.prog.ptr_to(e.ty);
                    let x = self.exact_of(from + 1, &e).pointer_to();
                    self.set_exact(from, ty, x);
                    return Ok(Expr {
                        kind: EK::Addr(bx(e)),
                        ty,
                        loc,
                    });
                }
                "*" => {
                    let from = self.pos;
                    self.pos += 1;
                    self.ex = None;
                    let e = self.cast()?;
                    let x = self.exact_of(from + 1, &e).value().pointee();
                    let e = self.rval(e);
                    let Some(ty) = self.prog.pointee(e.ty) else {
                        return err(loc, "dereference of non-pointer");
                    };
                    self.set_exact(from, ty, x);
                    self.told(e.ty, "dereference", loc)?;
                    return Ok(Expr {
                        kind: EK::Deref(bx(e)),
                        ty,
                        loc,
                    });
                }
                "++" | "--" => {
                    let from = self.pos;
                    self.pos += 1;
                    let e = self.unary()?;
                    // (As an assignment: the type of the operand, without its qualifiers.)
                    let x = self.exact_of(from + 1, &e).value();
                    let e = self.incdec(e, p == "++", false, loc)?;
                    self.set_exact(from, e.ty, x);
                    return Ok(e);
                }
                _ => {}
            }
        }
        if self.is_kw("sizeof") || self.is_kw("_Alignof") {
            let align = self.is_kw("_Alignof");
            self.pos += 1;
            let ty = if self.is("(") && self.is_typename_at(1) {
                self.pos += 1;
                // `sizeof(T[n])` with a variable bound: the bound is evaluated (C11 6.5.3.4p2)
                // and the result is `n * sizeof(T)`.  Nothing is assumed about `n`: a bound
                // that is not positive is undefined, but the model does not lean on that.
                let saved = (self.vla_ok, self.vla_dim.take());
                self.vla_ok = !align && self.scopes.len() > 1;
                let t = self.type_name();
                let dim = self.vla_dim.take();
                (self.vla_ok, self.vla_dim) = saved;
                let t = t?;
                self.expect(")")?;
                if let Some(n) = dim {
                    let Type::Array(elem, None) = self.prog.ty(t).clone() else {
                        return err(
                            loc,
                            "sizeof a pointer to (or function returning) a variable-length array type is not modelled",
                        );
                    };
                    let es = self.prog.size_of(elem).unwrap_or(0);
                    let k = self.konst(es as u64, UINT, loc);
                    return Ok(Expr {
                        kind: EK::Bin(BinOp::Mul, Box::new(n), Box::new(k)),
                        ty: UINT,
                        loc,
                    });
                }
                t
            } else {
                let e = self.unary()?;
                let ety = match self.field_type(&e, if align { "_Alignof" } else { "sizeof" }, loc)? {
                    Asked::Plain => e.ty,
                    Asked::Declared(t) | Asked::Standard(t) => t,
                    Asked::Own(size) if !align => return Ok(self.konst(size as u64, UINT, loc)),
                    Asked::Own(_) => {
                        return err(
                            loc,
                            "_Alignof of a bit-field whose width is that of no standard type: GCC gives it a type \
                             of that width (not modelled)",
                        );
                    }
                };
                // The size of a variable-length array is what its declaration computed.
                if !align && let Some(size) = self.row_size(e.ty, loc) {
                    // Unlike a constant-size operand, this expression is evaluated.
                    return Ok(Expr {
                        kind: EK::Comma(Box::new(self.rval(e)), Box::new(size)),
                        ty: UINT,
                        loc,
                    });
                }
                if !align
                    && let EK::Deref(p) = &e.kind
                    && let EK::Load(l) = &p.kind
                    && let EK::Local(i) = l.kind
                    && let Some(&size) = self.vla_sizes.get(&i)
                    && matches!(self.prog.ty(e.ty), Type::Array(_, None))
                {
                    let lv = Expr {
                        kind: EK::Local(size),
                        ty: UINT,
                        loc,
                    };
                    return Ok(Expr {
                        kind: EK::Load(Box::new(lv)),
                        ty: UINT,
                        loc,
                    });
                }
                ety
            };
            let v = if align {
                self.prog.align_of(ty)
            } else {
                match self.prog.size_of(ty) {
                    Some(s) => s,
                    None => return err(loc, "sizeof incomplete type"),
                }
            };
            return Ok(self.konst(v as u64, UINT, loc));
        }
        self.postfix()
    }

    fn incdec(&mut self, lv: Expr, inc: bool, post: bool, loc: Loc) -> Res<Expr> {
        if !Self::is_lvalue(&lv) {
            return err(loc, "increment of non-lvalue");
        }
        let ty = self.prog.unqual(lv.ty);
        let prev = Expr {
            kind: EK::Prev,
            ty,
            loc,
        };
        let one = self.konst(1, INT, loc);
        let v = self.binop(if inc { "+" } else { "-" }, prev, one, loc)?;
        let v = self.conv(v, ty);
        Ok(Expr {
            kind: EK::AssignOp(Box::new(lv), Box::new(v), post),
            ty,
            loc,
        })
    }

    fn postfix(&mut self) -> Res<Expr> {
        let e = self.primary()?;
        self.postfix_ops(e)
    }

    fn postfix_ops(&mut self, mut e: Expr) -> Res<Expr> {
        let bx = Box::new;
        // What is followed of the type of `e` (`exact`), and where `e` starts.
        let (from, mut x) = match &self.ex {
            Some((from, end, ty, x)) if (*end, *ty) == (self.pos, e.ty) => (*from, x.clone()),
            _ => (self.pos, Xq::default()),
        };
        loop {
            let loc = self.loc();
            self.set_exact(from, e.ty, x.clone());
            if self.eat("[") {
                // (`a[i]` is `*(a + i)`: followed where `a` is the pointer.)
                x = match self.prog.ty(self.prog.unqual(e.ty)) {
                    Type::Ptr(_) | Type::Array(..) => x.value().pointee(),
                    _ => Xq::default(),
                };
                let idx = self.expr()?;
                self.expect("]")?;
                if self.prog.is_vector(idx.ty) {
                    return err(loc, "subscript with a vector as the index is not modelled");
                }
                // A subscript on a GNU vector designates one lane (an lvalue).
                if self.prog.is_vector(e.ty) {
                    e = self.vector_lanes(e, loc);
                }
                let sum = self.binop("+", e, idx, loc)?;
                let Some(ty) = self.prog.pointee(sum.ty) else {
                    return err(loc, "subscript of non-pointer");
                };
                e = Expr {
                    kind: EK::Deref(bx(sum)),
                    ty,
                    loc,
                };
            } else if self.eat("(") {
                x = x.result();
                let callee = self.rval(e);
                // (A conditional expression of two pointers that read alike and may be of
                // two types, `long` being read as `int`: no compiler calls through the
                // `void *` it is where they are, so they are of one type, the one read.)
                let callee = match self.prog.untold_read(callee.ty) {
                    Some(read) => self.conv(callee, read),
                    None => callee,
                };
                self.told(callee.ty, "call", loc)?;
                let fty = match self.prog.pointee(callee.ty).map(|p| self.prog.ty(p).clone()) {
                    Some(Type::Func(f)) => f,
                    _ => return err(loc, "called object is not a function"),
                };
                let mut args = Vec::new();
                while !self.eat(")") {
                    let a = self.assign()?;
                    let a = match fty.params.get(args.len()) {
                        Some(&pt) => self.conv(a, pt),
                        None => {
                            let a = self.operand(a, loc)?;
                            let pt = if a.ty == FLOAT { DOUBLE } else { self.promote(a.ty) };
                            self.conv(a, pt)
                        }
                    };
                    args.push(a);
                    if !self.eat(",") {
                        self.expect(")")?;
                        break;
                    }
                }
                e = Expr {
                    kind: EK::Call(bx(callee), args),
                    ty: fty.ret,
                    loc,
                };
            } else if self.is(".") || self.is("->") {
                let arrow = self.is("->");
                self.pos += 1;
                let name = self.ident()?;
                if arrow {
                    x = x.value().pointee();
                }
                let base = if arrow {
                    let p = self.rval(e);
                    let Some(ty) = self.prog.pointee(p.ty) else {
                        return err(loc, "-> on non-pointer");
                    };
                    self.told(p.ty, "member access", loc)?;
                    Expr {
                        kind: EK::Deref(bx(p)),
                        ty,
                        loc,
                    }
                } else {
                    // A structure rvalue (the result of a call, say) is designated by its address
                    // just like an lvalue.
                    e
                };
                let Type::Record(r) = *self.prog.ty(base.ty) else {
                    return err(loc, "member access on non-struct");
                };
                let Some(f) = self.prog.records[r as usize]
                    .fields
                    .iter()
                    .find(|f| f.name == name)
                    .cloned()
                else {
                    return err(loc, format!("no member named {name}"));
                };
                // (A member has the qualifiers of the object it is in, C11 6.5.2.3p3.)
                x = match self.field_x.get(&(r, name.clone())) {
                    Some(member) => member.clone().within(x.quals),
                    None => Xq::default(),
                };
                let fty = if self.prog.is_volatile(base.ty) {
                    self.prog.volatile_of(f.ty)
                } else {
                    f.ty
                };
                // A member of an atomic structure: accessing it is undefined (C11
                // 6.5.2.3p5), and so refused as an access to an atomic object is.
                let fty = if self.prog.is_atomic(base.ty) {
                    self.prog.atomic_of(fty)
                } else {
                    fty
                };
                e = Expr {
                    kind: match f.bits {
                        Some((bit, w)) => EK::BitField(bx(base), f.offset, bit, w),
                        None => EK::Member(bx(base), f.offset),
                    },
                    ty: fty,
                    loc,
                };
            } else if self.is("++") || self.is("--") {
                let inc = self.is("++");
                self.pos += 1;
                e = self.incdec(e, inc, true, loc)?;
                x = x.value();
            } else {
                return Ok(e);
            }
        }
    }

    fn string_literal(&mut self) -> Vec<u8> {
        let mut s = Vec::new();
        while let Tok::Str(b) | Tok::U8Str(b) = &self.tok().tok {
            s.extend_from_slice(b);
            self.pos += 1;
        }
        s
    }

    /// Record string literal `id`, read from the tokens `from..self.pos`, as one whose text a
    /// not_sure answer may change where one of those tokens depends on one (see
    /// `Program::not_sure_strings`).
    fn note_not_sure_string(&mut self, id: u32, from: usize) {
        if self.toks[from..self.pos].iter().any(|t| t.dep() != 0) {
            self.prog.not_sure_strings.insert(id);
        }
    }

    fn primary(&mut self) -> Res<Expr> {
        let loc = self.loc();
        let t = self.tok().clone();
        // (Where the expression starts, for what is followed of its type: `exact_of`.)
        let from = self.pos;
        self.ex = None;
        match &t.tok {
            Tok::Punct("(") => {
                self.pos += 1;
                if self.is("{") {
                    // GNU statement expression.  Declarations and expression statements
                    // become a comma chain; with control flow inside, see `StmtExpr`.
                    self.pos += 1;
                    self.enter();
                    let vla_total = self.vla_total;
                    let mut stmts = Vec::new();
                    // (A block of its own for the attribute `cleanup`, and no part of the
                    // declaration it may be read in.)
                    let outer = std::mem::take(&mut self.cleanup);
                    while !self.eat("}") {
                        if matches!(self.tok().tok, Tok::Eof) {
                            return err(loc, "unexpected end of file in statement expression");
                        }
                        self.block_item(&mut stmts)?;
                    }
                    let own = std::mem::replace(&mut self.cleanup, outer).scope;
                    self.leave();
                    self.expect(")")?;
                    // (One that ends in the value of a bit-field is read with a local for its
                    // value too: see `stmt_expr` for the type of that.)
                    let field =
                        matches!(stmts.last(), Some(Stmt { kind: SK::Expr(e), .. }) if self.field_of(e).is_some());
                    if !own.is_empty()
                        || field
                        || !stmts
                            .iter()
                            .all(|s| matches!(s.kind, SK::Expr(_) | SK::Empty | SK::Init { .. }))
                    {
                        if self.vla_total != vla_total {
                            return err(
                                loc,
                                "a variable-length array declared in a statement expression with control flow is not modelled",
                            );
                        }
                        // (The value is computed, then the cleanup functions are called.)
                        let t = self.locals.len() as u32;
                        let e = self.stmt_expr(stmts, loc)?;
                        if let Some(se) = self.prog.stmt_exprs.get_mut(&t) {
                            scope_cleanups(&mut se.stmts, own);
                        }
                        return Ok(e);
                    }
                    let mut acc: Option<Expr> = None;
                    for st in stmts {
                        let e = match st.kind {
                            SK::Expr(e) => e,
                            SK::Empty => continue,
                            SK::Init { var, zero, items } => {
                                let ty = self.locals[var as usize].ty;
                                let lv = Expr {
                                    kind: EK::Compound { var, zero, items },
                                    ty,
                                    loc: st.loc,
                                };
                                let pty = self.prog.ptr_to(ty);
                                Expr {
                                    kind: EK::Addr(Box::new(lv)),
                                    ty: pty,
                                    loc: st.loc,
                                }
                            }
                            _ => return err(st.loc, "unexpected statement in a statement expression"),
                        };
                        acc = Some(match acc {
                            None => e,
                            Some(a) => {
                                let (ty, loc) = (e.ty, e.loc);
                                Expr {
                                    kind: EK::Comma(Box::new(a), Box::new(e)),
                                    ty,
                                    loc,
                                }
                            }
                        });
                    }
                    return Ok(acc.unwrap_or_else(|| self.konst(0, VOID, loc)));
                }
                let e = self.expr()?;
                let x = self.exact_of(from + 1, &e);
                self.expect(")")?;
                self.set_exact(from, e.ty, x);
                Ok(e)
            }
            Tok::Num(s) => {
                self.pos += 1;
                if let Some((v, unsigned, longs)) = parse_int(s) {
                    let decimal = !s.starts_with('0') || s.len() == 1;
                    let ty = self.int_constant_type(v, unsigned, longs, decimal, loc)?;
                    return Ok(self.konst(v, ty, loc));
                }
                // A floating constant; `f` is a suffix only where it cannot be a hexadecimal digit.
                let hex = s.starts_with("0x") || s.starts_with("0X");
                let single = s.ends_with(['f', 'F']) && (!hex || s.contains(['p', 'P']));
                let txt = if single {
                    &s[..s.len() - 1]
                } else {
                    s.trim_end_matches(['l', 'L'])
                };
                let (ty, fmt) = if single {
                    (FLOAT, crate::fp::F32)
                } else {
                    (DOUBLE, crate::fp::F64)
                };
                // (With the suffix `l` it is a `long double`, which the model reads as a
                // `double`: the type is another, see `exact`.)
                let long = !single && txt.len() != s.len();
                self.set_exact(from, ty, Xq::leaf(if long { Leaf::LongDouble } else { Leaf::Plain }));
                match crate::fp::parse_literal(fmt, txt) {
                    // Kept as a double; a single-precision value widens exactly.
                    Some(bits) => Ok(Expr {
                        kind: EK::FConst(if single {
                            f32::from_bits(bits as u32) as f64
                        } else {
                            f64::from_bits(bits)
                        }),
                        ty,
                        loc,
                    }),
                    None => err(loc, format!("bad number {s}")),
                }
            }
            Tok::Char(c) => {
                self.pos += 1;
                Ok(self.konst(*c as u64, INT, loc))
            }
            Tok::PlainChar(c) => {
                // (The char's value, converted to int: C11 6.4.4.4p10.)
                self.pos += 1;
                let v = if self.prog.signed_char {
                    *c as i8 as i32 as u32
                } else {
                    *c as u32
                };
                Ok(self.konst(v as u64, INT, loc))
            }
            Tok::WChar(c, prefix) => {
                let (c, prefix) = (*c, *prefix);
                self.pos += 1;
                let ty = self.wide_type(prefix, loc)?;
                if self.prog.size_of(ty) == Some(2) && c > 0xffff {
                    return err(loc, "a character constant whose value its 16-bit type does not hold");
                }
                // (No plain `char` and no enumerated type: the type the model has.)
                self.set_exact(from, ty, Xq::leaf(Leaf::Plain));
                Ok(self.konst(c as u64, ty, loc))
            }
            Tok::WStr(..) | Tok::UStr(_) => {
                // The element type: `char16_t`, `wchar_t`, or for the prefix `U`
                // `char32_t`, which is the compiler's choice (`wide_type`).
                let (unit, elem) = match &t.tok {
                    Tok::WStr(_, 2) => (2, USHORT),
                    Tok::WStr(..) => (4, UINT),
                    _ => (4, self.wide_type(b'U', loc)?),
                };
                let char32 = matches!(t.tok, Tok::UStr(_));
                // (The lexer reads `L"..."` with units of 4 bytes: under -fshort-wchar
                // they are 2, `sizeof(L"ab")` is 6.)
                if unit == 4 && !char32 && self.prog.short_wchar {
                    return err(loc, "an `L` string literal under -fshort-wchar is not modelled");
                }
                let first = from;
                let from = self.pos;
                let mut s = Vec::new();
                loop {
                    let b = match &self.tok().tok {
                        Tok::WStr(b, u) if !char32 && *u == unit => b,
                        Tok::UStr(b) if char32 => b,
                        Tok::WStr(..) | Tok::UStr(_) => {
                            return err(loc, "concatenation of different kinds of wide string");
                        }
                        _ => break,
                    };
                    s.extend_from_slice(b);
                    self.pos += 1;
                }
                s.resize(s.len() + unit as usize, 0);
                let n = s.len() as u32 / unit as u32;
                let id = self.prog.strings.len() as u32;
                self.prog.strings.push(s.into());
                self.note_not_sure_string(id, from);
                let ty = self.prog.intern(Type::Array(elem, Some(n)));
                self.set_exact(first, ty, Xq::of(Exact::Array(0, Rc::new(Exact::Leaf(Leaf::Plain)))));
                Ok(Expr {
                    kind: EK::Str(id),
                    ty,
                    loc,
                })
            }
            Tok::Str(_) | Tok::U8Str(_) => {
                let from = self.pos;
                let mut s = self.string_literal();
                s.push(0);
                let n = s.len() as u32;
                let id = self.prog.strings.len() as u32;
                self.prog.strings.push(s.into());
                self.note_not_sure_string(id, from);
                // A literal with a `u8` part is an array of `char` before C23 and of
                // `unsigned char` from C23 on (measured, GCC and clang: `u8"a" "b"` and
                // `"a" u8"b"` as well), and the standard of the unit is not known here: the
                // two are one type in the model unless plain `char` is signed, and which
                // of them it is is not followed.
                let utf8 = self.toks[from..self.pos].iter().any(|t| matches!(t.tok, Tok::U8Str(_)));
                if utf8 && self.prog.signed_char {
                    return err(
                        loc,
                        "a `u8` string literal under -fsigned-char is an array of `char` before C23 and of `unsigned char` \
                         from C23 on: not modelled",
                    );
                }
                let ty = self.prog.intern(Type::Array(self.prog.plain_char(), Some(n)));
                // (An array of plain `char`, not `const`: C11 6.4.5p6.)
                let elem = if utf8 { Exact::Unknown } else { Exact::Leaf(Leaf::Char) };
                self.set_exact(from, ty, Xq::of(Exact::Array(0, Rc::new(elem))));
                Ok(Expr {
                    kind: EK::Str(id),
                    ty,
                    loc,
                })
            }
            Tok::Ident(name) => {
                self.pos += 1;
                match &**name {
                    "__builtin_offsetof" => {
                        self.expect("(")?;
                        let ty = self.type_name()?;
                        self.expect(",")?;
                        let mut off = 0u32;
                        let mut cur = ty;
                        loop {
                            let m = self.ident()?;
                            let Type::Record(r) = *self.prog.ty(cur) else {
                                return err(loc, "offsetof on non-struct");
                            };
                            let Some(f) = self.prog.records[r as usize]
                                .fields
                                .iter()
                                .find(|f| f.name == m)
                                .cloned()
                            else {
                                return err(loc, format!("no member named {m}"));
                            };
                            off += f.offset;
                            cur = f.ty;
                            while self.eat("[") {
                                let i = self.const_expr()? as u32;
                                self.expect("]")?;
                                let Type::Array(el, _) = *self.prog.ty(cur) else {
                                    return err(loc, "offsetof: subscript of a non-array member");
                                };
                                off += i * self.prog.size_of(el).unwrap_or(0);
                                cur = el;
                            }
                            if !self.eat(".") {
                                break;
                            }
                        }
                        self.expect(")")?;
                        return Ok(self.konst(off as u64, UINT, loc));
                    }
                    // The value of the first argument; the others are hints (and evaluated
                    // by no compiler when they have no side effects, which hints have not).
                    // It is converted as an argument of the built-in's prototype is, and has
                    // its result type: `long __builtin_expect(long, long)` (of an `unsigned`
                    // it may be negative, and of a `long long` it is the low half), `void
                    // *__builtin_assume_aligned(const void *, ...)`.
                    "__builtin_expect" | "__builtin_expect_with_probability" | "__builtin_assume_aligned" => {
                        let ty = if &**name == "__builtin_assume_aligned" {
                            self.prog.ptr_to(VOID)
                        } else if self.prog.distinct_long {
                            LONG
                        } else {
                            INT
                        };
                        self.expect("(")?;
                        let e = self.assign()?;
                        while self.eat(",") {
                            self.assign()?;
                        }
                        self.expect(")")?;
                        let e = self.rval(e);
                        if !self.prog.is_scalar(e.ty) {
                            return err(loc, "the first argument of this built-in is not a scalar");
                        }
                        return Ok(self.conv(e, ty));
                    }
                    "__builtin_prefetch" => {
                        self.expect("(")?;
                        self.assign()?;
                        while self.eat(",") {
                            self.assign()?;
                        }
                        self.expect(")")?;
                        return Ok(self.konst(0, VOID, loc));
                    }
                    "__builtin_va_start" | "__builtin_va_end" | "__builtin_va_arg" | "__builtin_va_copy" => {
                        // (What is followed of the type `va_arg` names: `exact`.)
                        let mut va_x = Xq::default();
                        self.expect("(")?;
                        let ap = self.assign()?;
                        if !Self::is_lvalue(&ap) || self.prog.unqual(ap.ty) != self.va_list_type() {
                            return err(loc, "va_list object expected");
                        }
                        let e = match &**name {
                            "__builtin_va_start" => {
                                if self.eat(",") {
                                    self.assign()?;
                                }
                                Expr {
                                    kind: EK::VaStart(Box::new(ap)),
                                    ty: VOID,
                                    loc,
                                }
                            }
                            "__builtin_va_end" => self.konst(0, VOID, loc),
                            "__builtin_va_copy" => {
                                self.expect(",")?;
                                let src = self.assign()?;
                                let src = self.rval(src);
                                let ty = ap.ty;
                                Expr {
                                    kind: EK::Assign(Box::new(ap), Box::new(src)),
                                    ty,
                                    loc,
                                }
                            }
                            _ => {
                                self.expect(",")?;
                                let ty = self.type_name()?;
                                if !self.prog.is_scalar(ty) && !matches!(self.prog.ty(ty), Type::Record(_)) {
                                    return err(loc, "va_arg of a non-scalar type");
                                }
                                va_x = Xq::of(std::mem::take(&mut self.type_x).x);
                                Expr {
                                    kind: EK::VaArg(Box::new(ap)),
                                    ty,
                                    loc,
                                }
                            }
                        };
                        self.expect(")")?;
                        self.set_exact(from, e.ty, va_x);
                        return Ok(e);
                    }
                    "__builtin_types_compatible_p" => {
                        self.expect("(")?;
                        let a = self.type_name()?;
                        let ax = std::mem::take(&mut self.type_x);
                        self.expect(",")?;
                        let b = self.type_name()?;
                        let bx = std::mem::take(&mut self.type_x);
                        self.expect(")")?;
                        let (a, b) = (self.prog.without_may_alias(a), self.prog.without_may_alias(b));
                        self.told(a, "__builtin_types_compatible_p", loc)?;
                        self.told(b, "__builtin_types_compatible_p", loc)?;
                        // The qualifiers of the two types themselves are ignored (GCC's
                        // manual; of an array they are its elements').
                        let (ua, ub) = (self.prog.unqual(a), self.prog.unqual(b));
                        let same = match exact::compatible(self.prog, ua, &ax.x, ub, &bx.x, true) {
                            Tri::Yes => true,
                            Tri::No => false,
                            Tri::Maybe => {
                                return err(loc, format!("__builtin_types_compatible_p: {EXACT_NOT_KEPT}"));
                            }
                        };
                        // (Two types read as one because `long` is read as `int` may be two.)
                        if same && self.prog.long_not_told(a) {
                            return err(loc, format!("__builtin_types_compatible_p: {LONG_NOT_TOLD}"));
                        }
                        // `_Atomic` is one of the qualifiers ignored to GCC and makes
                        // another type to clang (`_Atomic int` and `int`: 1 and 0).
                        let same = if same && self.prog.is_atomic(a) != self.prog.is_atomic(b) {
                            match self.built_by_gcc() {
                                Some(gcc) => gcc,
                                None => {
                                    return err(
                                        loc,
                                        "__builtin_types_compatible_p of an atomic type and the type it is made of: 1 \
                                         to GCC and 0 to clang, and the compiler that built the unit is not known: name \
                                         it with --compiler",
                                    );
                                }
                            }
                        } else {
                            same
                        };
                        return Ok(self.konst(same as u64, INT, loc));
                    }
                    "__builtin_choose_expr" => {
                        self.expect("(")?;
                        let c = self.const_expr()?;
                        self.expect(",")?;
                        let a = self.assign()?;
                        self.expect(",")?;
                        let b = self.assign()?;
                        self.expect(")")?;
                        return Ok(if c != 0 { a } else { b });
                    }
                    "__builtin_alloca" | "alloca" | "__builtin_alloca_with_align"
                        if self.is("(") && matches!(self.lookup(name), None | Some(Sym::Func(_))) =>
                    {
                        self.expect("(")?;
                        let n = self.assign()?;
                        let n = self.rval(n);
                        if !self.prog.is_integer(n.ty) {
                            return err(loc, "alloca: the size is not an integer");
                        }
                        let n = self.conv(n, UINT);
                        if &**name == "__builtin_alloca_with_align" {
                            // The alignment is in bits; what the model promises (8 bytes) covers
                            // every request up to that.
                            self.expect(",")?;
                            let a = self.const_expr()?;
                            if a > 64 {
                                return err(loc, "alloca: an alignment above 8 bytes is not modelled");
                            }
                        }
                        self.expect(")")?;
                        let ty = self.prog.ptr_to(VOID);
                        return Ok(Expr {
                            kind: EK::Alloca(Box::new(n), 1, None),
                            ty,
                            loc,
                        });
                    }
                    "_Generic" => {
                        self.expect("(")?;
                        let first = self.pos;
                        self.ex = None;
                        let ctrl = self.assign()?;
                        // The type of the controlling expression is that of its value (C17
                        // 6.5.1.1p2: an array is a pointer, qualifiers are dropped), with
                        // what the model does not keep of it where that was followed.
                        let mut cx = self.exact_of(first, &ctrl).value();
                        let asked = self.field_type(&ctrl, "_Generic", loc)?;
                        let ctrl = self.rval(ctrl);
                        let (cty, own) = match asked {
                            Asked::Plain => (ctrl.ty, false),
                            Asked::Declared(t) => (t, false),
                            Asked::Standard(t) => {
                                cx = Xq::leaf(Leaf::Plain);
                                (t, false)
                            }
                            Asked::Own(_) => (ctrl.ty, true),
                        };
                        let cty = self.prog.without_may_alias(cty);
                        let cty = self.prog.unqual(cty);
                        self.told(cty, "_Generic", loc)?;
                        let (mut chosen, mut fallback, mut unsure) = (None, None, None);
                        let (mut matching, mut unsure_count) = (0, 0);
                        while self.eat(",") {
                            if self.eat_kw("default") {
                                self.expect(":")?;
                                fallback = Some(self.assign()?);
                            } else {
                                let t = self.type_name()?;
                                let tx = std::mem::take(&mut self.type_x);
                                let t = self.prog.without_may_alias(t);
                                self.told(t, "_Generic", loc)?;
                                self.expect(":")?;
                                let e = self.assign()?;
                                // (The type of a bit-field to GCC: no type that is named.)
                                if own {
                                    continue;
                                }
                                let plain = self.prog.unqual(t);
                                let same = exact::compatible(self.prog, cty, &cx.x, plain, &tx.x, true);
                                // A qualified type is the type of no value: the association
                                // is never selected, since the controlling expression is
                                // converted to its value.  A compiler from before that was
                                // settled (DR 481) selects it for an lvalue so qualified.
                                let qualified =
                                    self.prog.is_volatile(t) || self.prog.is_atomic(t) || tx.quals != Some(0);
                                if qualified && same != Tri::No {
                                    return err(
                                        loc,
                                        "_Generic: an association whose type is qualified, or may be, and is otherwise \
                                         the controlling expression's: whether it is selected depends on the compiler's \
                                         version (not modelled)",
                                    );
                                }
                                match same {
                                    Tri::Yes => {
                                        matching += 1;
                                        if chosen.is_none() {
                                            chosen = Some(e);
                                        }
                                    }
                                    Tri::Maybe => {
                                        matching += 1;
                                        unsure_count += 1;
                                        unsure.get_or_insert(e);
                                    }
                                    Tri::No => {}
                                }
                            }
                        }
                        self.expect(")")?;
                        // An association that may be compatible, by what was not followed
                        // (`exact`): it is the one selected where no other can be and
                        // nothing is selected by default, since the compiler accepted the
                        // source; and it is not where another is known to be compatible,
                        // since two compatible associations are a constraint violation.
                        if chosen.is_none() && unsure_count > 0 {
                            if unsure_count > 1 || fallback.is_some() {
                                return err(loc, format!("_Generic: {EXACT_NOT_KEPT}"));
                            }
                            chosen = unsure;
                        }
                        // Read with `long` as `int`, the controlling type may be the other of
                        // the two, and so may the type of an association.  The one C selects
                        // is then known only where a single association can be it and nothing
                        // is selected by default: the compiler, which accepted the source,
                        // selected one.
                        if matching > 0 && (matching > 1 || fallback.is_some()) && self.prog.long_not_told(cty) {
                            return err(loc, format!("_Generic: {LONG_NOT_TOLD}"));
                        }
                        return match chosen.or(fallback) {
                            Some(e) => Ok(e),
                            None => err(loc, "_Generic: no association matches the controlling type"),
                        };
                    }
                    // What the compiler knows about the size of the object: "unknown" is
                    // always a valid answer (it is what an unoptimised build gives).
                    "__builtin_object_size" | "__builtin_dynamic_object_size" => {
                        self.expect("(")?;
                        self.assign()?;
                        self.expect(",")?;
                        let kind = self.const_expr()?;
                        self.expect(")")?;
                        return Ok(self.konst(if kind & 2 == 0 { 0xffff_ffff } else { 0 }, UINT, loc));
                    }
                    // Fortified library calls: the plain function, given the size of the
                    // destination object as a last argument.  The function may refuse to
                    // run where the plain one would overflow the object, which is undefined
                    // in the first place: it is the plain call.
                    n if self.is("(") && fortified(n).is_some() => {
                        let Some((plain, drop)) = fortified(n) else {
                            unreachable!()
                        };
                        // Token positions of the commas between the arguments, then of the `)`.
                        let (mut depth, mut i, mut ends) = (0usize, self.pos, Vec::new());
                        loop {
                            match &self.toks[i].tok {
                                Tok::Punct("(" | "[" | "{") => depth += 1,
                                Tok::Punct(")" | "]" | "}") => {
                                    depth -= 1;
                                    if depth == 0 {
                                        ends.push(i);
                                        break;
                                    }
                                }
                                Tok::Punct(",") if depth == 1 => ends.push(i),
                                Tok::Eof => return err(loc, "unterminated call"),
                                _ => {}
                            }
                            i += 1;
                        }
                        if drop.start == 0 || ends.len() < drop.end {
                            return err(loc, format!("{n}: too few arguments"));
                        }
                        // The flag of a fortified `printf` function changes what it does (with
                        // a flag above zero it refuses `%n` in a format that can be written
                        // to): the binary must pass the one the source passes.
                        if drop.len() == 2 {
                            let save = self.pos;
                            self.pos = ends[drop.start - 1] + 1;
                            let flag = self.const_expr().ok().filter(|_| self.pos == ends[drop.start]);
                            self.pos = save;
                            self.prog.fortify_flags.insert((plain.into(), flag.map(|f| f as u32)));
                        }
                        // From the comma before the first dropped argument up to the end of the last.
                        self.toks.drain(ends[drop.start - 1]..ends[drop.end - 1]);
                        self.pos -= 1;
                        // (The plain call is the built-in's too, `__builtin_memcpy` for
                        // `__builtin___memcpy_chk`, not a call of the program's function of
                        // that name; of a function the unit does not declare, the call of
                        // an undeclared function it was before.)
                        let known = matches!(plain, "memcpy" | "memmove" | "memset")
                            || matches!(self.lookup(plain), Some(Sym::Func(_)));
                        // (The result of the built-in has the type of its own prototype,
                        // `char *` or `void *`, whatever the unit declares: an undeclared
                        // function returns that, not the `int` of one called undeclared.)
                        if !known && self.lookup(plain).is_none() && drop.len() == 1 {
                            let pointee = if plain.starts_with("mem") {
                                VOID
                            } else {
                                self.prog.plain_char()
                            };
                            let ft = Rc::new(FuncType {
                                ret: self.prog.ptr_to(pointee),
                                params: Vec::new(),
                                variadic: false,
                                proto: false,
                                nonsecure: false,
                            });
                            let id = self.declare_func(&plain.into(), None, ft, &Spec::default(), loc);
                            self.declared_under_pragma(id);
                        }
                        self.toks[self.pos].tok = Tok::Ident(if known {
                            format!("__builtin_{plain}").into()
                        } else {
                            plain.into()
                        });
                        return self.primary();
                    }
                    // GCC's `__atomic_*` and `__sync_*` built-ins and clang's `__c11_atomic_*`:
                    // the C text of what each does (see `atomic_text`), in place of the call.
                    n if self.is("(") && self.lookup(n).is_none() && atomic_text(n).is_some() => {
                        let Some((nargs, text)) = atomic_text(n) else {
                            unreachable!()
                        };
                        // Token positions of the commas between the arguments, then of the `)`.
                        let (mut depth, mut i, mut ends) = (0usize, self.pos, Vec::new());
                        loop {
                            match &self.toks[i].tok {
                                Tok::Punct("(" | "[" | "{") => depth += 1,
                                Tok::Punct(")" | "]" | "}") => {
                                    depth -= 1;
                                    if depth == 0 {
                                        ends.push(i);
                                        break;
                                    }
                                }
                                Tok::Punct(",") if depth == 1 => ends.push(i),
                                Tok::Eof => return err(loc, "unterminated call"),
                                _ => {}
                            }
                            i += 1;
                        }
                        if ends.len() != nargs {
                            return err(loc, format!("{n}: {nargs} arguments expected"));
                        }
                        let mut args: Vec<Vec<Token>> = Vec::new();
                        let mut from = self.pos + 1;
                        for &e in &ends {
                            args.push(self.toks[from..e].to_vec());
                            from = e + 1;
                        }
                        let mut out = Vec::new();
                        for mut t in crate::c::lex::tokenize(&text, loc.file)? {
                            if matches!(t.tok, Tok::Eof) {
                                continue;
                            }
                            if let Tok::Ident(id) = &t.tok
                                && let Some(k) = id.strip_prefix("__cv_arg").and_then(|k| k.parse::<usize>().ok())
                            {
                                let mut open = t.clone();
                                open.tok = Tok::Punct("(");
                                open.loc = loc;
                                out.push(open);
                                out.extend(args[k].iter().cloned());
                                let mut close = t;
                                close.tok = Tok::Punct(")");
                                close.loc = loc;
                                out.push(close);
                                continue;
                            }
                            t.loc = loc;
                            out.push(t);
                        }
                        // (The name and its argument list, replaced by the text.)
                        let end = ends[nargs - 1];
                        self.pos -= 1;
                        self.toks.splice(self.pos..=end, out);
                        return self.primary();
                    }
                    // Infinity and the quiet NaN, as constants (newlib's `INFINITY`, `HUGE_VAL`
                    // and `NAN`): IEEE 754's +inf, and the NaN with a clear sign, the quiet
                    // bit set and no other payload, which is what GCC and clang give
                    // `__builtin_nan("")` (only the empty payload string is read).
                    "__builtin_inf"
                    | "__builtin_inff"
                    | "__builtin_infl"
                    | "__builtin_huge_val"
                    | "__builtin_huge_valf"
                    | "__builtin_huge_vall"
                    | "__builtin_nan"
                    | "__builtin_nanf"
                    | "__builtin_nanl"
                        if self.is("(") && matches!(self.lookup(name), None | Some(Sym::Func(_))) =>
                    {
                        self.expect("(")?;
                        let nan = name.starts_with("__builtin_nan");
                        if nan {
                            let s = self.assign()?;
                            let empty = matches!(s.kind, EK::Str(id) if self.prog.strings[id as usize].len() == 1);
                            if !empty {
                                return err(loc, format!("{name}: only an empty payload string is supported"));
                            }
                        }
                        self.expect(")")?;
                        // (`__builtin_inf` is the `double` one: its last letter is no suffix.)
                        let single = matches!(&**name, "__builtin_inff" | "__builtin_huge_valf" | "__builtin_nanf");
                        let ty = if single { FLOAT } else { DOUBLE };
                        let long = matches!(&**name, "__builtin_infl" | "__builtin_huge_vall" | "__builtin_nanl");
                        self.set_exact(from, ty, Xq::leaf(if long { Leaf::LongDouble } else { Leaf::Plain }));
                        return Ok(Expr {
                            kind: EK::FConst(if nan { f64::NAN } else { f64::INFINITY }),
                            ty,
                            loc,
                        });
                    }
                    // The type-generic classification built-ins: the one of `BUILTINS` for
                    // the argument's type (no conversion: a float stays a float).
                    "__builtin_isinf_sign"
                    | "__builtin_isinf"
                    | "__builtin_isnan"
                    | "__builtin_isfinite"
                    | "__builtin_signbit"
                    | "__builtin_signbitl"
                        if self.is("(") && matches!(self.lookup(name), None | Some(Sym::Func(_))) =>
                    {
                        self.expect("(")?;
                        let a = self.assign()?;
                        let a = self.rval(a);
                        self.expect(")")?;
                        if !self.prog.is_float(a.ty) {
                            return err(loc, format!("{name}: the argument is not a floating-point value"));
                        }
                        let stem = name.strip_suffix('l').unwrap_or(name);
                        let single = self.prog.size_of(a.ty) == Some(4);
                        let typed: Rc<str> = if single { format!("{stem}f").into() } else { stem.into() };
                        let Some(&(bn, ret, params)) = BUILTINS.iter().find(|b| *b.0 == *typed) else {
                            unreachable!("{typed} is in BUILTINS")
                        };
                        let ft = Rc::new(FuncType {
                            ret,
                            params: params.to_vec(),
                            variadic: false,
                            proto: true,
                            nonsecure: false,
                        });
                        let a = self.conv(a, params[0]);
                        let id = match self.lookup(bn) {
                            Some(Sym::Func(id)) if *self.prog.funcs[*id as usize].name == *bn => *id,
                            _ => self.declare_func(&bn.into(), None, ft.clone(), &Spec::default(), loc),
                        };
                        let fty = self.prog.intern(Type::Func(ft));
                        let callee = self.rval(Expr {
                            kind: EK::Func(id),
                            ty: fty,
                            loc,
                        });
                        return Ok(Expr {
                            kind: EK::Call(Box::new(callee), vec![a]),
                            ty: ret,
                            loc,
                        });
                    }
                    "__builtin_constant_p" => {
                        self.expect("(")?;
                        let e = self.assign()?;
                        self.expect(")")?;
                        let known = self.fold(&e).is_some();
                        return Ok(self.konst(known as u64, INT, loc));
                    }
                    "__func__" | "__FUNCTION__" | "__PRETTY_FUNCTION__" => {
                        let mut s = self.cur_fn_name.as_bytes().to_vec();
                        s.push(0);
                        let n = s.len() as u32;
                        let id = self.prog.strings.len() as u32;
                        self.prog.strings.push(s.into());
                        let ty = self.prog.intern(Type::Array(self.prog.plain_char(), Some(n)));
                        // (`static const char __func__[]`, C11 6.4.2.2p1.)
                        let x = Exact::Array(exact::CONST, Rc::new(Exact::Leaf(Leaf::Char)));
                        self.set_exact(from, ty, Xq::of(x));
                        return Ok(Expr {
                            kind: EK::Str(id),
                            ty,
                            loc,
                        });
                    }
                    _ => {}
                }
                if self.in_params > 0 && self.param_scope.iter().any(|p| p.name.as_ref() == Some(name)) {
                    return err(loc, "array bound depends on an earlier parameter");
                }
                let sym = match self.lookup(name) {
                    Some(s) => s.clone(),
                    None => {
                        let builtin = BUILTINS.iter().find(|b| b.0 == &**name).copied().or_else(|| {
                            (&**name == "__builtin_return_address")
                                .then(|| ("__builtin_return_address", self.prog.ptr_to(VOID), &[UINT][..]))
                        });
                        if let Some((bn, ret, params)) = builtin {
                            let (ret, params) = self.builtin_types(bn, ret, params, loc)?;
                            // (What the model does not keep of the type of a built-in of
                            // the table: its arithmetic types are the ones named, the
                            // `long double` of the `l` variants aside, and `void *` has no
                            // qualifier.  Anything else is not followed.)
                            let long = bn == "__builtin_fabsl";
                            let leaf = |p: &Program, t: TypeId| match p.ty(t) {
                                Type::Float { size: 8 } if long => Exact::Leaf(Leaf::LongDouble),
                                Type::Ptr(v) if *v == VOID => Exact::Ptr(0, Rc::new(Exact::Leaf(Leaf::Plain))),
                                Type::Ptr(_) => Exact::Unknown,
                                _ => Exact::Leaf(Leaf::Plain),
                            };
                            let x = Xq::of(leaf(self.prog, ret))
                                .returned_by(params.iter().map(|&t| leaf(self.prog, t)).collect());
                            let ft = Rc::new(FuncType {
                                ret,
                                params,
                                variadic: false,
                                proto: true,
                                nonsecure: false,
                            });
                            let id = self.declare_func(&bn.into(), None, ft, &Spec::default(), loc);
                            Self::declared_exact(&mut self.func_x, id, &x);
                            Sym::Func(id)
                        } else if let Some(plain @ ("memcpy" | "memmove" | "memset")) = name.strip_prefix("__builtin_")
                        {
                            return Ok(self.memory_builtin(plain, loc));
                        } else if let Some(plain) = name.strip_prefix("__builtin_")
                            && let Some(s) = self.lookup(plain).cloned()
                        {
                            // The built-in of a function the unit declares, with the type
                            // declared here: the library's function, never the one the
                            // program defines under that name (see `builtin_function`).
                            if let Sym::Func(id) = s {
                                let ft = (self.decl_ty.get(&id).cloned())
                                    .unwrap_or_else(|| self.prog.funcs[id as usize].ty.clone());
                                return Ok(self.builtin_function(plain, ft, loc));
                            }
                            s
                        } else if self.is("(")
                            && !["__builtin_", "__atomic_", "__sync_", "__c11_atomic_"]
                                .iter()
                                .any(|p| name.starts_with(p))
                        {
                            // A call of a function never declared: `int name()`, as the
                            // compilers that accept it read it.  (Not a built-in this
                            // front end does not know: that one has a meaning of its own,
                            // and a type of its own: `__atomic_is_lock_free` is a `_Bool`.)
                            let ft = Rc::new(FuncType {
                                ret: INT,
                                params: Vec::new(),
                                variadic: false,
                                proto: false,
                                nonsecure: false,
                            });
                            let id = self.declare_func(name, None, ft, &Spec::default(), loc);
                            self.declared_under_pragma(id);
                            Sym::Func(id)
                        } else {
                            return err(loc, format!("undeclared identifier {name}"));
                        }
                    }
                };
                let x = match &sym {
                    Sym::Local(i) => self.local_x.get(i).cloned(),
                    Sym::Global(i) => self.global_x.get(i).cloned(),
                    Sym::Func(i) => self.func_x.get(i).cloned(),
                    // (An enumeration constant of type `int` is an `int`, C11 6.7.2.2p3; one
                    // given the type of its enumeration is not followed.)
                    Sym::EnumConst(_, INT) => Some(Xq::leaf(Leaf::Plain)),
                    _ => None,
                };
                let e = match sym {
                    Sym::Local(i) => Expr {
                        kind: EK::Local(i),
                        ty: self.locals[i as usize].ty,
                        loc,
                    },
                    Sym::Vla(ptr, ty) => {
                        let pty = self.locals[ptr as usize].ty;
                        let lv = Expr {
                            kind: EK::Local(ptr),
                            ty: pty,
                            loc,
                        };
                        let p = Expr {
                            kind: EK::Load(Box::new(lv)),
                            ty: pty,
                            loc,
                        };
                        Expr {
                            kind: EK::Deref(Box::new(p)),
                            ty,
                            loc,
                        }
                    }
                    Sym::Register(reg, ty) => {
                        let Some(r) = reg else {
                            return err(loc, "expected a 32-bit integer in a callee-saved file-scope register");
                        };
                        self.uses_entry_reg = true;
                        Expr {
                            kind: EK::EntryReg(r),
                            ty,
                            loc,
                        }
                    }
                    Sym::Global(i) => Expr {
                        kind: EK::Global(i),
                        ty: (self.gdecl_ty.get(&i).copied()).unwrap_or(self.prog.globals[i as usize].ty),
                        loc,
                    },
                    Sym::Func(i) => {
                        let ft =
                            (self.decl_ty.get(&i).cloned()).unwrap_or_else(|| self.prog.funcs[i as usize].ty.clone());
                        let ty = self.prog.intern(Type::Func(ft));
                        Expr {
                            kind: EK::Func(i),
                            ty,
                            loc,
                        }
                    }
                    Sym::EnumConst(v, ty) => {
                        let bits = self.prog.size_of(ty).unwrap_or(4) * 8;
                        let mask = if bits >= 64 { u64::MAX } else { (1u64 << bits) - 1 };
                        self.konst(v as u64 & mask, ty, loc)
                    }
                    Sym::Typedef(..) => return err(loc, format!("unexpected type name {name}")),
                    Sym::Nested(k) => return self.nested_call(k, loc),
                };
                if let Some(x) = x {
                    self.set_exact(from, e.ty, x);
                }
                Ok(e)
            }
            _ => err(loc, format!("expression expected, found '{}'", t.text())),
        }
    }

    // ----- constant folding ---------------------------------------------------

    fn trunc_to(&self, v: u64, ty: TypeId) -> u64 {
        match self.prog.ty(ty) {
            Type::Bool => (v != 0) as u64,
            Type::Int { size, signed, .. } => {
                let bits = *size as u32 * 8;
                if bits >= 64 {
                    v
                } else if *signed {
                    (((v << (64 - bits)) as i64) >> (64 - bits)) as u64
                } else {
                    v & ((1u64 << bits) - 1)
                }
            }
            Type::Ptr(_) => v & 0xffff_ffff,
            _ => v,
        }
    }

    /// Evaluate an integer constant expression.  Values are kept sign- or zero-extended
    /// to 64 bits according to the expression type.
    /// Floating-point values are folded to their IEEE bit patterns.
    fn fold(&self, e: &Expr) -> Option<u64> {
        use crate::fp::{self, Fmt, FpOp};
        let p = &self.prog;
        let fmt = |t: TypeId| Fmt::of(p.bits(t));
        // The truth value of a folded scalar.
        let truth = |v: u64, t: TypeId| {
            if p.is_float(t) {
                v & !fmt(t).sign_bit() != 0
            } else {
                v != 0
            }
        };
        let v = match &e.kind {
            EK::Const(v) => *v,
            EK::FConst(f) => {
                if e.ty == FLOAT {
                    (*f as f32).to_bits() as u64
                } else {
                    f.to_bits()
                }
            }
            EK::Cast(x) => {
                let v = self.fold(x)?;
                match (p.is_float(x.ty), p.is_float(e.ty)) {
                    (false, false) => v,
                    (true, true) => fmt(e.ty).convert(fmt(x.ty), v),
                    (false, true) => {
                        if !p.is_integer(x.ty) && x.ty != BOOL {
                            return None;
                        }
                        let op = if p.is_signed(x.ty) { FpOp::SToF } else { FpOp::UToF };
                        fp::apply(op, p.bits(e.ty), 64, v, v)
                    }
                    (true, false) => {
                        if e.ty == BOOL {
                            truth(v, x.ty) as u64
                        } else if p.is_integer(e.ty) {
                            // Out of range is undefined: not a constant.
                            let (signed, w) = (p.is_signed(e.ty), p.bits(e.ty));
                            if !fp::int_in_range(fmt(x.ty), v, signed, w) {
                                return None;
                            }
                            let op = if signed { FpOp::FToS } else { FpOp::FToU };
                            fp::apply(op, w, p.bits(x.ty), v, v)
                        } else {
                            return None;
                        }
                    }
                }
            }
            EK::Neg(x) if p.is_float(x.ty) => self.fold(x)? ^ fmt(x.ty).sign_bit(),
            EK::Neg(x) => self.fold(x)?.wrapping_neg(),
            EK::BitNot(x) => !self.fold(x)?,
            EK::LogNot(x) => !truth(self.fold(x)?, x.ty) as u64,
            EK::Bin(op, a, b) if p.is_float(a.ty) => {
                let f = fmt(a.ty);
                let (x, y) = (self.fold(a)?, self.fold(b)?);
                let ord = fp::compare(f, x, y);
                match op {
                    BinOp::Add => f.add(x, y),
                    BinOp::Sub => f.add(x, y ^ f.sign_bit()),
                    BinOp::Mul => f.mul(x, y),
                    BinOp::Div => f.div(x, y),
                    BinOp::Eq => (ord == Some(std::cmp::Ordering::Equal)) as u64,
                    BinOp::Ne => (ord != Some(std::cmp::Ordering::Equal)) as u64,
                    BinOp::Lt => (ord == Some(std::cmp::Ordering::Less)) as u64,
                    BinOp::Le => ord.is_some_and(|o| o != std::cmp::Ordering::Greater) as u64,
                    _ => return None,
                }
            }
            EK::Bin(op, a, b) => {
                let signed = p.is_signed(a.ty);
                let (x, y) = (self.fold(a)?, self.fold(b)?);
                match op {
                    BinOp::Add => x.wrapping_add(y),
                    BinOp::Sub => x.wrapping_sub(y),
                    BinOp::Mul => x.wrapping_mul(y),
                    BinOp::Div | BinOp::Rem => {
                        if y == 0 {
                            return None;
                        }
                        match (op, signed) {
                            (BinOp::Div, true) => (x as i64).wrapping_div(y as i64) as u64,
                            (BinOp::Div, false) => x / y,
                            (_, true) => (x as i64).wrapping_rem(y as i64) as u64,
                            (_, false) => x % y,
                        }
                    }
                    BinOp::CheckedIndex { .. } => return None,
                    BinOp::And => x & y,
                    BinOp::Or => x | y,
                    BinOp::Xor => x ^ y,
                    BinOp::Shl => x.checked_shl(y as u32).unwrap_or(0),
                    BinOp::Shr => {
                        if signed {
                            ((x as i64) >> y.min(63)) as u64
                        } else {
                            x.checked_shr(y as u32).unwrap_or(0)
                        }
                    }
                    BinOp::Eq => (x == y) as u64,
                    BinOp::Ne => (x != y) as u64,
                    BinOp::Lt => {
                        if signed {
                            ((x as i64) < (y as i64)) as u64
                        } else {
                            (x < y) as u64
                        }
                    }
                    BinOp::Le => {
                        if signed {
                            ((x as i64) <= (y as i64)) as u64
                        } else {
                            (x <= y) as u64
                        }
                    }
                }
            }
            EK::LogAnd(a, b) => (truth(self.fold(a)?, a.ty) && truth(self.fold(b)?, b.ty)) as u64,
            EK::LogOr(a, b) => (truth(self.fold(a)?, a.ty) || truth(self.fold(b)?, b.ty)) as u64,
            EK::Cond(c, a, b) => {
                if truth(self.fold(c)?, c.ty) {
                    self.fold(a)?
                } else {
                    self.fold(b)?
                }
            }
            EK::Comma(_, b) => self.fold(b)?,
            EK::Load(lv) if self.init_fold => self.fold_const_object(lv)?,
            // An address computed from an integer constant cast to a pointer, the CMSIS
            // `&PERIPH->REG` idiom (`&((R *) 0x40021000)->b`, `&P->arr[2]`, `P->arr + 1`, and
            // `&((T *) 0)->m`, offsetof's): GCC folds it to the integer plus the member's offset
            // (and the index times the element size) wherever it accepts a constant: in the
            // initializer of a static object (C11 6.6p9 leaves such an address constant to the
            // implementation, 6.6p10), in `__builtin_constant_p`, in case labels and array
            // sizes.  The value is the one the expression has when evaluated at run time (the
            // same additions, with the same wrap-around at 32 bits), so a static pointer
            // initialized with it holds exactly what the code would compute: the integer
            // address, as one initialized with the cast itself (`.regs = I2C1`).  A pointer
            // that is not such an integer (an object's address) does not fold here and is left
            // to `fold_addr`.
            EK::Addr(lv) => self.fold_int_lvalue(lv)?,
            EK::PtrAdd(b, i, es) => {
                let (x, i) = (self.fold(b)?, self.fold(i)? as i64);
                x.wrapping_add(i.wrapping_mul(*es as i64) as u64)
            }
            _ => return None,
        };
        Some(self.trunc_to(v, e.ty))
    }

    /// The address of lvalue `lv` when it is reached through a pointer that folds to an
    /// integer (see `fold`'s `EK::Addr`): `*p` at `p`, a member at its offset from its object.
    fn fold_int_lvalue(&self, lv: &Expr) -> Option<u64> {
        match &lv.kind {
            EK::Deref(p) => self.fold(p),
            EK::Member(b, off) => Some(self.fold_int_lvalue(b)?.wrapping_add(*off as u64)),
            _ => None,
        }
    }

    /// The value of a scalar read from an object whose contents are known when the program is
    /// compiled, as GCC folds it in the initializer of a static object (`.end_x =
    /// params.hres - 1` with `static const struct lcd params = {...}`, `"ab"[0]`): a string
    /// literal, or a `const` (not volatile) object defined with an initializer earlier in the
    /// unit, at bytes no address is stored in.  Such an object cannot change: writing it is
    /// undefined.  (GCC folds the initializer of a weak one too, though another unit's
    /// definition may take its place: the binary's data holds that value, as the source's.)
    fn fold_const_object(&self, lv: &Expr) -> Option<u64> {
        let p = &self.prog;
        if !p.is_scalar(lv.ty) || p.is_volatile(lv.ty) {
            return None;
        }
        let size = p.size_of(lv.ty)? as usize;
        let (sym, off) = self.fold_lvalue(lv)?;
        let off = usize::try_from(off).ok()?;
        let bytes: &[u8] = match sym {
            SymRef::Str(s) => p.strings.get(s as usize)?,
            SymRef::Global(g) => {
                let gl = p.globals.get(g as usize)?;
                let init = gl.init.as_ref()?;
                if !gl.is_const || gl.is_volatile {
                    return None;
                }
                if init
                    .relocs
                    .iter()
                    .any(|r| (r.0 as usize) < off + size && off < r.0 as usize + 4)
                {
                    return None;
                }
                &init.bytes
            }
            _ => return None,
        };
        let b = bytes.get(off..off.checked_add(size)?)?;
        Some(b.iter().rev().fold(0u64, |v, &x| v << 8 | x as u64))
    }

    /// Evaluate an address constant: symbol + offset.
    fn fold_addr(&self, e: &Expr) -> Option<(SymRef, i64)> {
        match &e.kind {
            EK::Cast(x) => self.fold_addr(x),
            EK::LabelAddr(l) if self.label_init => Some((SymRef::Label(self.cur_fn, l.clone()), 0)),
            EK::Addr(lv) => self.fold_lvalue(lv),
            EK::PtrAdd(p, i, es) => {
                let (s, a) = self.fold_addr(p)?;
                let i = self.fold(i)? as i64;
                Some((s, a + i * *es as i64))
            }
            _ => None,
        }
    }

    fn fold_lvalue(&self, e: &Expr) -> Option<(SymRef, i64)> {
        match &e.kind {
            EK::Global(g) => Some((SymRef::Global(*g), 0)),
            EK::Func(f) => Some((SymRef::Func(*f), 0)),
            EK::Str(s) => Some((SymRef::Str(*s), 0)),
            EK::Member(b, off) => {
                let (s, a) = self.fold_lvalue(b)?;
                Some((s, a + *off as i64))
            }
            EK::Deref(p) => self.fold_addr(p),
            _ => None,
        }
    }
}

/// Recognize a direct copy from a callee-saved register. Check the template
/// before substitution: a literal destination such as r0 might just happen
/// to be the register chosen for an otherwise unused output.
fn entry_register_move(p: &Program, a: &Asm, loc: Loc) -> Option<Expr> {
    let [out] = a.outputs.as_slice() else { return None };
    let ty = out.expr.ty;
    if !a.inputs.is_empty()
        || !a.clobbers.is_empty()
        || out.reg.is_some()
        || !matches!(out.constraint.as_str(), "=r" | "=l" | "=h")
        || !matches!(out.expr.kind, EK::Local(_))
        || !matches!(p.ty(ty), Type::Int { size: 4, .. })
        || p.unqual(ty) != ty
    {
        return None;
    }
    let (op, args) = a.template.trim().split_once(char::is_whitespace)?;
    let (dst, src) = args.split_once(',')?;
    let dst = dst.trim();
    let named = dst.strip_prefix("%[").and_then(|s| s.strip_suffix(']'));
    if !op.eq_ignore_ascii_case("mov") || (dst != "%0" && (named.is_none() || named != out.name.as_deref())) {
        return None;
    }
    let r = crate::thumb::assembler::reg_of(&src.trim().to_ascii_lowercase())?;
    if !(4..=11).contains(&r) {
        return None;
    }
    let value = Expr {
        kind: EK::EntryReg(r),
        ty,
        loc,
    };
    Some(Expr {
        kind: EK::Assign(Box::new(out.expr.clone()), Box::new(value)),
        ty,
        loc,
    })
}

/// The template of an inline assembly statement with `reg` in place of its operand
/// (`%0`, `%[name]`).
pub fn asm_operand(text: &str, reg: &str) -> String {
    let b = text.as_bytes();
    let (mut out, mut i) = (String::new(), 0);
    while i < b.len() {
        if b[i] == b'%' && b.get(i + 1) == Some(&b'%') {
            out.push('%');
            i += 2;
        } else if b[i] == b'%' && b.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
            out.push_str(reg);
            i += 2;
        } else if b[i] == b'%' && b.get(i + 1) == Some(&b'[') {
            out.push_str(reg);
            while i < b.len() && b[i] != b']' {
                i += 1;
            }
            i += 1;
        } else {
            out.push(b[i] as char);
            i += 1;
        }
    }
    out
}

/// The statements `stmts` of a block in which the variables of `own` are declared with the
/// attribute `cleanup` (where the scope of each starts in `stmts`, and the call of its
/// function, in the order of the declarations): what follows each declaration becomes the
/// body of an `SK::Cleanup`, a later variable's inside an earlier one's, so that the
/// functions are called in the reverse order of the declarations.
fn scope_cleanups(stmts: &mut Vec<Stmt>, own: Vec<(usize, Expr)>) {
    for (start, call) in own.into_iter().rev() {
        let body = stmts.split_off(start.min(stmts.len()));
        let loc = call.loc;
        stmts.push(Stmt {
            kind: SK::Cleanup { call, body },
            loc,
        });
    }
}

/// Whether statement `s` (with the statements inside it) names local `var`.
fn stmt_mentions_local(s: &Stmt, var: u32) -> bool {
    fn mentions(e: &Expr, var: u32) -> bool {
        match &e.kind {
            EK::Local(k) | EK::Compound { var: k, .. } if *k == var => true,
            EK::Alloca(_, _, Some(k)) if *k == var => true,
            _ => e.children().into_iter().any(|c| mentions(c, var)),
        }
    }
    let e = |x: &Expr| mentions(x, var);
    match &s.kind {
        SK::Expr(x) => e(x),
        SK::Init { var: k, items, .. } => *k == var || items.iter().any(|i| e(&i.1)),
        SK::Block(v) => v.iter().any(|t| stmt_mentions_local(t, var)),
        SK::If(c, a, b) => {
            e(c) || stmt_mentions_local(a, var) || b.as_ref().is_some_and(|b| stmt_mentions_local(b, var))
        }
        SK::While(c, b) | SK::DoWhile(b, c) | SK::Switch(c, b) => e(c) || stmt_mentions_local(b, var),
        SK::For(i, c, n, b) => {
            i.as_ref().is_some_and(|i| stmt_mentions_local(i, var))
                || c.iter().chain(n).any(e)
                || stmt_mentions_local(b, var)
        }
        SK::Return(Some(x)) => e(x),
        SK::Cleanup { call, body } => e(call) || body.iter().any(|t| stmt_mentions_local(t, var)),
        SK::Case(..)
        | SK::Default
        | SK::Break
        | SK::Continue
        | SK::Return(None)
        | SK::Goto(_)
        | SK::Label(_)
        | SK::Empty => false,
    }
}

/// The locals numbered `from` on whose address `s` takes (also by array decay).
fn addressed_locals_stmt(s: &Stmt, from: u32, out: &mut Vec<u32>) {
    let e = |x: &Expr, out: &mut Vec<u32>| addressed_locals(x, from, false, out);
    match &s.kind {
        SK::Expr(x) => e(x, out),
        SK::Init { items, .. } => items.iter().for_each(|i| e(&i.1, out)),
        SK::Block(v) => v.iter().for_each(|t| addressed_locals_stmt(t, from, out)),
        SK::If(c, a, b) => {
            e(c, out);
            addressed_locals_stmt(a, from, out);
            if let Some(b) = b {
                addressed_locals_stmt(b, from, out);
            }
        }
        SK::While(c, b) | SK::DoWhile(b, c) | SK::Switch(c, b) => {
            e(c, out);
            addressed_locals_stmt(b, from, out);
        }
        SK::For(i, c, n, b) => {
            if let Some(i) = i {
                addressed_locals_stmt(i, from, out);
            }
            c.iter().chain(n).for_each(|x| e(x, out));
            addressed_locals_stmt(b, from, out);
        }
        SK::Return(Some(x)) => e(x, out),
        SK::Cleanup { call, body } => {
            e(call, out);
            body.iter().for_each(|t| addressed_locals_stmt(t, from, out));
        }
        SK::Case(..)
        | SK::Default
        | SK::Break
        | SK::Continue
        | SK::Return(None)
        | SK::Goto(_)
        | SK::Label(_)
        | SK::Empty => {}
    }
}

/// A use of local `var` in `e`, an item of its own initializer that initializes the bytes
/// at `off`, which would make the result depend on how the initialization is ordered; None
/// if every use is one of these two:
///
/// - The address of (a constant part of) the object, not accessed through (`struct node n =
///   { &n }`): the object exists, with its address, from the start of its block (C11
///   6.2.4p6), so the value is that address whenever it is computed, and nothing reads or
///   writes the object.
/// - The item is `t[k] = v` (or a member), where `t[k]` is exactly the bytes the item
///   initializes, with the item's (scalar) type, and `v` uses the object only by address
///   (Trezor's `mp_obj_t tuple[8] = { tuple[0] = mp_obj_new_int(..), ... }`).  The
///   evaluations of the items are indeterminately sequenced (6.7.9p23), but each item's
///   assignment writes only its own element, which no other item reads, and the
///   initialization of that element writes it with the same value, the value of the
///   assignment (6.5.16p3), so every order leaves the same contents.  (`c::exec` evaluates
///   the items, assignments included, then writes the object: one of those orders.)
///
/// Any other use (a read, another write, the address passed to a call) is reported.
fn self_use<'a>(p: &Program, var: u32, off: u32, e: &'a Expr) -> Option<&'a Expr> {
    if let EK::Assign(lhs, rhs) = &e.kind
        && p.is_scalar(e.ty)
        && !matches!(lhs.kind, EK::BitField(..))
        && self_offset(lhs, var) == Some(off)
        && p.size_of(lhs.ty) == p.size_of(e.ty)
    {
        return self_use_addr(rhs, var, false);
    }
    self_use_addr(e, var, false)
}

/// The byte offset in local `var` of the lvalue `lv`, if it designates part of `var` at a
/// constant offset.
fn self_offset(lv: &Expr, var: u32) -> Option<u32> {
    match &lv.kind {
        EK::Local(v) if *v == var => Some(0),
        EK::Member(x, o) => self_offset(x, var)?.checked_add(*o),
        EK::Deref(ptr) => self_ptr_offset(ptr, var),
        _ => None,
    }
}

fn self_ptr_offset(ptr: &Expr, var: u32) -> Option<u32> {
    match &ptr.kind {
        EK::Addr(lv) => self_offset(lv, var),
        EK::Cast(x) => self_ptr_offset(x, var),
        EK::PtrAdd(base, idx, size) => {
            let EK::Const(i) = idx.kind else { return None };
            let i = u32::try_from(i as u32 as i32).ok()?;
            self_ptr_offset(base, var)?.checked_add(i.checked_mul(*size)?)
        }
        _ => None,
    }
}

/// A use of local `var` in `e` other than computing its address (see `self_use`); `access`:
/// a value computed here may be accessed through (or passed on) by an enclosing expression.
fn self_use_addr(e: &Expr, var: u32, access: bool) -> Option<&Expr> {
    match &e.kind {
        EK::Addr(x) if self_offset(x, var).is_some() => access.then_some(e),
        EK::Local(v) if *v == var => Some(e),
        // A pointer value passes through these unchanged.
        EK::Cast(x) => self_use_addr(x, var, access),
        EK::PtrAdd(a, b, _) => self_use_addr(a, var, access).or_else(|| self_use_addr(b, var, false)),
        EK::Comma(a, b) => self_use_addr(a, var, false).or_else(|| self_use_addr(b, var, access)),
        EK::Cond(c, a, b) => (self_use_addr(c, var, false))
            .or_else(|| self_use_addr(a, var, access))
            .or_else(|| self_use_addr(b, var, access)),
        // A value used as a number.
        EK::Bin(..)
        | EK::PtrDiff(..)
        | EK::LogAnd(..)
        | EK::LogOr(..)
        | EK::LogNot(_)
        | EK::Neg(_)
        | EK::BitNot(_)
        | EK::Bits(..) => e.children().into_iter().find_map(|c| self_use_addr(c, var, false)),
        // Assignments: the right operand is the value; the left one is accessed.
        EK::Assign(l, r) | EK::AssignOp(l, r, _) => {
            self_use_addr(l, var, true).or_else(|| self_use_addr(r, var, access))
        }
        // Everything else accesses what its operands point to, or may.
        _ => e.children().into_iter().find_map(|c| self_use_addr(c, var, true)),
    }
}

fn addressed_locals(e: &Expr, from: u32, under_addr: bool, out: &mut Vec<u32>) {
    match &e.kind {
        EK::Local(l) if under_addr && *l >= from => out.push(*l),
        EK::Addr(x) => addressed_locals(x, from, true, out),
        _ => e
            .children()
            .into_iter()
            .for_each(|c| addressed_locals(c, from, under_addr, out)),
    }
}

/// A `break` or `continue` of `s` outside a loop (or `switch`, for `break`) of `s`, or the
/// address of a label: where it is.
fn stray_jump(s: &Stmt, in_loop: bool, in_switch: bool) -> Option<Loc> {
    fn label_addr(e: &Expr) -> bool {
        matches!(e.kind, EK::LabelAddr(_)) || e.children().into_iter().any(label_addr)
    }
    let e = |x: &Expr| label_addr(x).then_some(x.loc);
    match &s.kind {
        SK::Break if !in_loop && !in_switch => Some(s.loc),
        SK::Continue if !in_loop => Some(s.loc),
        SK::Expr(x) | SK::Return(Some(x)) => e(x),
        SK::Init { items, .. } => items.iter().find_map(|i| e(&i.1)),
        SK::Block(v) => v.iter().find_map(|t| stray_jump(t, in_loop, in_switch)),
        SK::If(c, a, b) => e(c)
            .or_else(|| stray_jump(a, in_loop, in_switch))
            .or_else(|| b.as_ref().and_then(|b| stray_jump(b, in_loop, in_switch))),
        SK::While(c, b) | SK::DoWhile(b, c) => e(c).or_else(|| stray_jump(b, true, in_switch)),
        SK::Switch(c, b) => e(c).or_else(|| stray_jump(b, in_loop, true)),
        SK::For(i, c, n, b) => (i.as_ref())
            .and_then(|i| stray_jump(i, in_loop, in_switch))
            .or_else(|| c.iter().chain(n).find_map(e))
            .or_else(|| stray_jump(b, true, in_switch)),
        SK::Cleanup { call, body } => e(call).or_else(|| body.iter().find_map(|t| stray_jump(t, in_loop, in_switch))),
        SK::Break
        | SK::Continue
        | SK::Case(..)
        | SK::Default
        | SK::Return(None)
        | SK::Goto(_)
        | SK::Label(_)
        | SK::Empty => None,
    }
}

/// The statements of a nested function as one call runs them (see `Parser::nested_call`):
/// the statement expressions inside renamed by `map`, labels given `suffix`, and `return`
/// an assignment of the value to `ret` (if the function has one) and a jump to `end`.
struct Rewrite<'a> {
    map: &'a HashMap<u32, u32>,
    suffix: &'a str,
    end: &'a Rc<str>,
    ret: Option<(u32, TypeId)>,
}

impl Rewrite<'_> {
    fn stmt(&self, s: &Stmt) -> Stmt {
        let b = |x: &Stmt| Box::new(self.stmt(x));
        let kind = match &s.kind {
            SK::Expr(x) => SK::Expr(self.expr(x)),
            SK::Init { var, zero, items } => SK::Init {
                var: *var,
                zero: *zero,
                items: items.iter().map(|(o, x)| (*o, self.expr(x))).collect(),
            },
            SK::Block(v) => SK::Block(v.iter().map(|t| self.stmt(t)).collect()),
            SK::If(c, x, y) => SK::If(self.expr(c), b(x), y.as_ref().map(|y| b(y))),
            SK::While(c, x) => SK::While(self.expr(c), b(x)),
            SK::DoWhile(x, c) => SK::DoWhile(b(x), self.expr(c)),
            SK::Switch(c, x) => SK::Switch(self.expr(c), b(x)),
            SK::For(i, c, n, x) => SK::For(
                i.as_ref().map(|i| b(i)),
                c.as_ref().map(|c| self.expr(c)),
                n.as_ref().map(|n| self.expr(n)),
                b(x),
            ),
            SK::Goto(l) => SK::Goto(format!("{l}{}", self.suffix).into()),
            SK::Label(l) => SK::Label(format!("{l}{}", self.suffix).into()),
            SK::Return(v) => {
                let jump = Stmt {
                    kind: SK::Goto(self.end.clone()),
                    loc: s.loc,
                };
                let mut out = Vec::new();
                match (v, self.ret) {
                    (Some(x), Some((t, ty))) => {
                        let x = self.expr(x);
                        let loc = x.loc;
                        out.push(Stmt {
                            kind: SK::Expr(Expr {
                                kind: EK::Assign(
                                    Box::new(Expr {
                                        kind: EK::Local(t),
                                        ty,
                                        loc,
                                    }),
                                    Box::new(x),
                                ),
                                ty,
                                loc,
                            }),
                            loc: s.loc,
                        });
                    }
                    (Some(x), None) => out.push(Stmt {
                        kind: SK::Expr(self.expr(x)),
                        loc: s.loc,
                    }),
                    (None, _) => {}
                }
                out.push(jump);
                SK::Block(out)
            }
            // (Its `return` leaves the scope by the jump it becomes.)
            SK::Cleanup { call, body } => SK::Cleanup {
                call: self.expr(call),
                body: body.iter().map(|t| self.stmt(t)).collect(),
            },
            k @ (SK::Case(..) | SK::Default | SK::Break | SK::Continue | SK::Empty) => k.clone(),
        };
        Stmt { kind, loc: s.loc }
    }

    fn expr(&self, e: &Expr) -> Expr {
        let mut e = e.clone();
        remap_locals(&mut e, self.map);
        e
    }
}

/// Rename the locals of `e` that `map` lists.
fn remap_locals(e: &mut Expr, map: &HashMap<u32, u32>) {
    if map.is_empty() {
        return;
    }
    let r = |x: &mut Expr| remap_locals(x, map);
    match &mut e.kind {
        EK::Local(v) => {
            if let Some(n) = map.get(v) {
                *v = *n;
            }
        }
        EK::Const(_)
        | EK::FConst(_)
        | EK::EntryReg(_)
        | EK::LabelAddr(_)
        | EK::Str(_)
        | EK::Global(_)
        | EK::Func(_)
        | EK::Prev
        | EK::VlaLive(_)
        | EK::ScopeEnd(_)
        | EK::RoundEnd(_) => {}
        EK::Asm(a) => {
            let mut a2 = (**a).clone();
            a2.outputs
                .iter_mut()
                .chain(a2.inputs.iter_mut())
                .for_each(|o| remap_locals(&mut o.expr, map));
            *a = Rc::new(a2);
        }
        EK::AsmBlock(a) => {
            if let Some(x) = a.input.as_mut() {
                r(x);
            }
        }
        EK::Alloca(a, ..)
        | EK::Deref(a)
        | EK::Member(a, _)
        | EK::BitField(a, ..)
        | EK::Bits(a, ..)
        | EK::Addr(a)
        | EK::Load(a)
        | EK::Cast(a)
        | EK::Neg(a)
        | EK::BitNot(a)
        | EK::LogNot(a)
        | EK::VaStart(a)
        | EK::VaArg(a) => r(a),
        EK::Bin(_, a, b)
        | EK::PtrAdd(a, b, _)
        | EK::PtrDiff(a, b, _)
        | EK::LogAnd(a, b)
        | EK::LogOr(a, b)
        | EK::Comma(a, b)
        | EK::Assign(a, b)
        | EK::AssignOp(a, b, _) => {
            r(a);
            r(b);
        }
        EK::Cond(a, b, c) => {
            r(a);
            r(b);
            r(c);
        }
        EK::Compound { items, .. } => items.iter_mut().for_each(|x| r(&mut x.1)),
        EK::Call(f, args) => {
            r(f);
            args.iter_mut().for_each(r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The program of `src`, read through the token-level entry: the preprocessor's tokens
    /// given to [`parse_unit`], with nothing else said of the unit.
    fn through_tokens(src: &str) -> Program {
        let mut pp = super::super::lex::Preprocessor::new(Vec::new(), "armv7m", &[]).unwrap();
        let toks = pp.preprocess_text(std::path::Path::new("unit.c"), src).unwrap();
        let mut prog = Program::new();
        prog.files.push("unit.c".into());
        parse_unit(&mut prog, &mut Externs::default(), toks).unwrap();
        prog
    }

    #[test]
    fn token_level_entry_accepts_units_without_an_end_marker() {
        for text in ["", "unsigned n;"] {
            let toks = super::super::lex::tokenize(text, 0).unwrap();
            let mut prog = Program::new();
            prog.files.push("unit.c".into());
            parse_unit(&mut prog, &mut Externs::default(), toks).unwrap();
            assert_eq!(prog.globals.len(), usize::from(!text.is_empty()));
        }
    }

    #[test]
    fn file_arrays_keep_visible_bounds_before_initialization() {
        let prog = through_tokens(
            r#"
            typedef const unsigned char Bytes[];
            extern const unsigned char alpha[4];
            extern const unsigned char alpha[];
            Bytes alpha = { [1] = sizeof(alpha) }, beta = { 7, 8 };
            extern const char fixed[3];
            const char fixed[] = "abc";
            extern unsigned short rows[3][2];
            unsigned short rows[][2] = { { 1, 2 } };
            static unsigned char local[4];
            static unsigned char local[] = { 9 };
            void f(void) { extern unsigned char outside[4]; }
            unsigned char outside[] = { 1, 2, 3 };
            "#,
        );
        let check = |name: &str, bytes: &[u8]| {
            let g = prog.globals.iter().find(|g| &*g.name == name).unwrap();
            assert_eq!(prog.size_of(g.ty), Some(bytes.len() as u32), "{name}");
            assert_eq!(g.init.as_ref().unwrap().bytes, bytes, "{name}");
        };
        check("alpha", &[0, 4, 0, 0]);
        check("beta", &[7, 8]);
        check("fixed", b"abc");
        check("rows", &[1, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        check("local", &[9, 0, 0, 0]);
        check("outside", &[1, 2, 3]);
    }

    #[test]
    fn another_unit_cannot_supply_an_initializer_bound() {
        let mut prog = Program::new();
        let mut externs = Externs::default();
        for (file, source) in [
            ("user.c", "extern const unsigned char table[8];"),
            (
                "data.c",
                "extern const unsigned char table[]; const unsigned char table[] = {1, 2};",
            ),
        ] {
            let toks = super::super::lex::tokenize(source, prog.files.len() as u16).unwrap();
            prog.files.push(file.into());
            parse_unit(&mut prog, &mut externs, toks).unwrap();
        }
        let g = &prog.globals[0];
        assert_eq!(prog.size_of(g.ty), Some(2));
        assert_eq!(g.init.as_ref().unwrap().bytes, [1, 2]);
    }

    /// A program that no front end filled says of no symbol that it is not weak: nothing
    /// told it which are.
    #[test]
    fn a_program_not_read_knows_no_symbol_to_be_strong() {
        assert!(Program::new().may_be_weak("anything"));
        assert!(Program::default().may_be_weak("anything"));
    }

    /// The token-level entry is given the unit's `#pragma weak`s with its tokens: the
    /// symbols they name may be weak, in each form the pragma takes, and the others not.
    #[test]
    fn weak_pragmas_reach_the_token_level_entry() {
        let prog = through_tokens(
            "#pragma weak by_pragma\n\
             extern int by_pragma;\n\
             extern int declared_first;\n\
             #pragma weak declared_first\n\
             _Pragma(\"weak by_operator\")\n\
             extern int by_operator;\n\
             #define DO_PRAGMA(x) _Pragma(#x)\n\
             DO_PRAGMA(weak by_macro_made_operator)\n\
             extern int by_macro_made_operator;\n\
             int target;\n\
             #pragma weak other_name = target\n\
             #pragma weak first second\n\
             int in_a_function(void) {\n\
             #pragma weak named_inside\n\
                 return 0;\n\
             }\n\
             extern int by_attribute __attribute__((weak));\n\
             extern int ordinary;\n\
             int defined;\n\
             int function(void);\n",
        );
        for weak in [
            "by_pragma",
            "declared_first",
            "by_operator",
            "by_macro_made_operator",
            "other_name",
            "first",
            "second",
            "named_inside",
            "by_attribute",
        ] {
            assert!(prog.may_be_weak(weak), "{weak}");
        }
        for strong in ["ordinary", "defined", "function", "in_a_function"] {
            assert!(!prog.may_be_weak(strong), "{strong}");
        }
        // (No token of a pragma is left for the declarations.)
        assert!(prog.globals.iter().all(|g| !g.name.contains('#')));
    }

    /// clang makes weak what a macro named by the pragma expands to, GCC the name itself:
    /// which symbol is weak is not known then, and any may be.
    #[test]
    fn a_weak_pragma_that_names_a_macro_may_name_any_symbol() {
        for src in [
            "#define ALIAS real\n#pragma weak ALIAS\nextern int real, other;\n",
            "#define NAME(x) x##_sym\n#pragma weak NAME(real)\nextern int real_sym, other;\n",
            "#define ALIAS real\n_Pragma(\"weak ALIAS\")\nextern int real, other;\n",
        ] {
            let prog = through_tokens(src);
            assert!(prog.may_be_weak("real") && prog.may_be_weak("other"), "{src}");
        }
        // (A macro defined after the pragma is none where the pragma is read.)
        let prog = through_tokens("#pragma weak later\n#define later now\nextern int now, other;\n");
        assert!(prog.may_be_weak("later") && !prog.may_be_weak("other"));
    }

    /// Text that kept a `#pragma weak` as written (not read by the preprocessor, which
    /// makes the token of it) is no unit the parser reads: the pragma cannot be lost so.
    #[test]
    fn a_pragma_the_preprocessor_did_not_read_is_refused() {
        let toks = super::super::lex::tokenize("#pragma weak sym\nextern int sym;\n", 0).unwrap();
        let mut prog = Program::new();
        prog.files.push("unit.c".into());
        assert!(parse_unit(&mut prog, &mut Externs::default(), toks).is_err());
    }
}
