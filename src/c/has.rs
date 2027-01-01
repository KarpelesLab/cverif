//! The preprocessor's feature queries: `__has_builtin(x)`, `__has_attribute(x)`,
//! `__has_c_attribute(x)`, `__has_cpp_attribute(x)`, `__has_feature(x)`,
//! `__has_extension(x)`, `__has_include(<x.h>)`, `__has_include_next(<x.h>)`,
//! `__has_embed(...)`, and whether `defined(__has_builtin)` and the like hold.
//!
//! Code chooses between a built-in and a fallback with them (`#if
//! __has_builtin(__builtin_popcount)` ... `#else` a hand-written version `#endif`).  What the
//! compiler that built the image answers is not something the image shows: cverif verifies
//! bytes, and a table of what GCC or clang answer is a belief about them (one that drifts:
//! clang releases disagree with each other on their own predefined macros).  By default a
//! query is *not_sure*, 0 or some nonzero value, and so is whether the compiler has the
//! operator at all (`defined(__has_builtin)`).  Where the compiler or standard establishes
//! the presence of an operator, `Target::has_defined` says so.  This says nothing about
//! individual headers.  The unit is read under each answer an `#if` depends on, and
//! a function is proved only if it is proved under every reading of its source (see
//! `c::readings`).  `Target::has_builtin` answers the three generic integer overflow
//! queries where the compiler version settles them.  A C unit's
//! `__has_extension(cxx_static_assert)` is false on GCC
//! and clang.  `__has_include` is true for a header found in the
//! directories cverif was given (or the including file's own): it is there, so the
//! compiler, which read the unit from them, found it too (1).  One not found is not_sure:
//! the compiler may have had directories cverif was not told of.  And two facts about the
//! sanitizer features (`__has_feature(memory_sanitizer)`), from the build's records: none is
//! on in a unit whose recorded options name no `-fsanitize`, and one GCC does not have is on
//! in no unit GCC is known to have built, by the unit's own record or `--compiler` (see
//! `lex::Preprocessor::query_opaque`).
//!
//! No built-in is given a meaning by its name either: a function that uses one cverif does
//! not model is UNSUPPORTED.

use super::target::{Compiler, Target};

/// The answer to one query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Value(i64),
    /// Some nonzero value.
    NonZero,
    /// cverif does not know what the compiler answers: why.
    Unknown(String),
}

/// Formerly the queries cverif's tables answered, for tests that asked the compilers.
#[doc(hidden)]
#[deprecated(since = "0.1.11", note = "cverif no longer uses a table of compiler feature queries")]
pub fn table() -> Vec<(&'static str, &'static str)> {
    Vec::new()
}

/// The query operators the preprocessor knows of.  (What it knows of them is that they are
/// operators, which an `#if` must parse as such: clang's own `<stddef.h>` asks
/// `__building_module(_Builtin_stddef)`.  Most answers stay not_sure.)
pub fn is_query(name: &str) -> bool {
    matches!(
        name,
        "__building_module"
            | "__has_builtin"
            | "__has_attribute"
            | "__has_c_attribute"
            | "__has_cpp_attribute"
            | "__has_feature"
            | "__has_extension"
            | "__has_include"
            | "__has_include_next"
            | "__has_embed"
            | "__has_warning"
    )
}

impl Target {
    /// Whether the unit's compiler predefines the query operator `op`.  None leaves both
    /// answers open.  The source and command line can still define or undefine the name.
    pub fn has_defined(&self, op: &str) -> Option<bool> {
        match op {
            "__has_builtin" => match self.compiler {
                Compiler::Gcc(major, ..) => Some(major >= 10),
                Compiler::Clang(3.., ..) => Some(true),
                _ => None,
            },
            "__has_include" if self.stdc_version >= Some(202311) => Some(true),
            "__has_include" | "__has_include_next" => match self.compiler {
                Compiler::Gcc(5.., ..) | Compiler::Clang(3.., ..) => Some(true),
                _ => None,
            },
            "__has_feature" | "__has_extension" => match self.compiler {
                Compiler::Gcc(major, ..) => Some(major >= 14),
                Compiler::Clang(3.., ..) => Some(true),
                _ => None,
            },
            _ => None,
        }
    }

    /// GCC has the generic overflow built-ins since 5, but the query
    /// operator only since 10. Clang added all three in 3.8. These are
    /// front-end built-ins, independent of the target and library options.
    /// Without the operator a header may supply a fallback of its own.
    pub(crate) fn has_builtin(&self, name: &str) -> Option<bool> {
        if !matches!(
            name,
            "__builtin_add_overflow" | "__builtin_sub_overflow" | "__builtin_mul_overflow"
        ) || self.has_defined("__has_builtin") != Some(true)
        {
            return None;
        }
        Some(!matches!(self.compiler, Compiler::Clang(3, ..=7, _)))
    }

    /// The deprecated table interface always returns `Answer::Unknown`.
    /// The preprocessor decides queries in the context of the unit.
    #[deprecated(
        since = "0.1.11",
        note = "feature queries are not_sure: the preprocessor reads both answers"
    )]
    pub fn has_query(&self, op: &str, arg: Option<&str>) -> Answer {
        Answer::Unknown(format!(
            "{op}({}): not_sure: only the compiler knows, and cverif does not guess it",
            arg.unwrap_or("...")
        ))
    }
}
