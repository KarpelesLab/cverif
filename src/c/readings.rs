//! Reading the source under every answer only the compiler knows.
//!
//! cverif verifies bytes: what the compiler that built the image would have answered to a
//! feature query (`__has_builtin(x)`, `__has_attribute(x)`, `__has_include(<x.h>)` of a
//! header cverif was not given, `defined(__has_builtin)`), or what value it gives a
//! predefined macro that only its own tables decide (`__ARM_FEATURE_LDREX`), is a belief
//! about the compiler, not something the image shows.  Such an answer is *not_sure*: an
//! atom of its unit (see `lex::Atoms`), and the unit is read under each of its values.  A
//! function is proved only if it is proved under every reading of the source it depends on.
//!
//! Reading every unit under every combination of its atoms would not end (newlib's
//! `<sys/cdefs.h>` alone asks some twenty), so the readings are chosen per function:
//!
//! - The preprocessor gives every token the atoms that could change it or whether it is
//!   there at all (`lex::Token::dep`): those of the `#if`s around it whose truth depends on
//!   them (exactly: an atom counts where some values of the others make its own value decide
//!   the `#if`), of the macros it was expanded from whose definition depends on them, of a
//!   group skipped here but read by another reading next to it, and so on (see
//!   `lex::Preprocessor`).
//! - The parser says which external declaration declares which name at file scope, and
//!   where a function definition's body starts (`parse::UnitDecls`).  A name depends on the
//!   atoms of its declarations' tokens (a function: of its prototype, not of its body) and on
//!   those of every name they mention, transitively; a function's source on those of its
//!   declarations, body included, and of every name its body mentions.  So a function that
//!   only calls `memcpy` does not depend on an atom that changes `strlen`'s prototype, nor
//!   one that calls `f` on an atom that changes `f`'s body only.
//! - Each function is read under every combination of its own atoms (the others as in the
//!   first reading): at most `MAX_ATOMS` of them, otherwise it is UNSUPPORTED.  A reading
//!   that meets atoms of the function the first did not (a macro defined only there) adds
//!   them, and the function is read again under the larger set; so a function's source is
//!   the same in every reading that gives its atoms the same values (the taint is sound: an
//!   atom that is not among them changes none of its tokens nor any declaration it reads).
//! - A reading that stops at `#error` is one no compiler made (the binary exists): it is
//!   not verified.  One cverif cannot read otherwise leaves every function it was made for
//!   UNSUPPORTED.
//! - What a reading changes is found by comparing its declarations with the first
//!   reading's, name by name: a name whose declarations read otherwise (a type, an object,
//!   a prototype: everything that mentions it is changed too, transitively), and a function
//!   whose body alone reads otherwise.  A reading that changes nothing is dropped; so two
//!   answers whose branches read alike cost no verification.
//! - The functions a reading changes are verified under it, with those of their unit with
//!   internal linkage they call (what their callers pass them is read off the callers'
//!   source, see `c::callers`) and the functions of the unit that name one of the unit's
//!   own objects a changed declaration names (whether anything stores to it is read off the
//!   whole unit).  At most `MAX_READINGS` readings of a function (the first included);
//!   more, and it is UNSUPPORTED.
//! - A function that calls one of them, directly or not, in any unit, may have been
//!   verified following that callee's code (or reading what its source says of it, its
//!   result's range...).  Where the callee is proved under every reading, its readings all
//!   mean what its binary does, so the caller's proof holds under each.  Where it is not (or
//!   it has no code of its own in the binary: it was inlined), the caller is verified again
//!   under each reading that changes the callee (see `verify::readings`).
//! - A reading the image's bytes refute is not verified (see `missing_call` and `finish`):
//!   one where a function whose code the image has would call, first thing, a function the
//!   image neither defines nor refers to (the link would have failed).  The same compiler
//!   with the same options (recorded, or the command line cverif was told the unit was
//!   built with) answers the queries alike in every unit it builds, so the answers a
//!   refuted reading gives are refuted in each of them.  Nothing else refutes a reading:
//!   what a compiler would accept or reject is compiler knowledge.

use super::ast::{Program, Reading, ReadingCaller};
use super::lex::{Atoms, DEP_MANY, Dep, Tok};
use super::parse::UnitDecls;
use super::{Fail, ImageNames, Pre};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc as Rc;

/// At most this many not_sure answers decide one function's source: it is read under
/// every combination of theirs.
const MAX_ATOMS: u32 = 6;

/// At most this many readings of one function are verified, the first one included; a
/// function with more is UNSUPPORTED.
const MAX_READINGS: usize = 16;

/// At most this many readings of one unit are made.
const MAX_UNIT_READINGS: usize = 256;

/// The external declarations of one reading of a unit.  Each declaration is in two parts:
/// what it declares (all of it, but for a function definition's body), and a function
/// definition's body.
pub(super) struct View {
    /// Each part's tokens, as text.  (Not where they are: a group read in one reading only
    /// moves the lines of nothing else, and what the source means does not depend on lines;
    /// `__LINE__` and `__FILE__` are tokens of their own.)
    texts: Vec<[String; 2]>,
    /// The atoms each part's own tokens depend on.
    own: Vec<[Dep; 2]>,
    /// The identifiers each part mentions.
    mentions: Vec<[Vec<Rc<str>>; 2]>,
    /// The names each declaration declares at file scope.
    declares: Vec<Vec<Rc<str>>>,
    /// The declarations of each name.
    decls_of: HashMap<Rc<str>, Vec<u32>>,
    /// The declarations whose first part, and those whose body, mention each identifier.
    mentioned_by: [HashMap<Rc<str>, Vec<u32>>; 2],
    /// What the preprocessor says of names beyond their tokens, and of the whole unit.
    name_dep: HashMap<Rc<str>, Dep>,
    unit_dep: Dep,
    /// What the file-scope `asm` statements depend on (they may define any function, or
    /// anything else): every name does.
    anon_dep: Dep,
}

/// Whether the declaration `text` (see `View::texts`), which declares no name, may change
/// anything: a file-scope `asm` may (it may define any symbol).  Any other (a static
/// assertion, `;`, `struct s;` of a tag declared before) declares nothing and generates
/// nothing: it does, or stops the compiler.
fn global_asm(text: &str) -> bool {
    text.split_whitespace()
        .any(|w| matches!(w, "asm" | "__asm__" | "__asm"))
}

/// The parser records consecutive spans in token order. The first
/// reading can therefore borrow the shared runs directly, without
/// rebuilding a whole unit's token buffer for each reader.
fn view<'a>(pre: &Pre, decls: &UnitDecls, len: usize, mut tokens: impl Iterator<Item = (&'a Tok, Dep)>) -> View {
    let n = decls.spans.len();
    let mut v = View {
        texts: Vec::with_capacity(n),
        own: Vec::with_capacity(n),
        mentions: Vec::with_capacity(n),
        declares: vec![Vec::new(); n],
        decls_of: HashMap::new(),
        mentioned_by: [HashMap::new(), HashMap::new()],
        name_dep: pre.name_dep.clone(),
        unit_dep: pre.unit_dep,
        anon_dep: 0,
    };
    let packed: HashMap<usize, u32> = decls.packed.iter().copied().collect();
    let mut consumed = 0;
    for (k, &(a, b)) in decls.spans.iter().enumerate() {
        let b = b.min(len);
        assert_eq!(a.min(b), consumed, "nonconsecutive declaration spans");
        consumed = b;
        let body = decls.bodies.get(k).copied().flatten().unwrap_or(b).clamp(a.min(b), b);
        let mut texts = [String::new(), String::new()];
        let mut own = [0, 0];
        let mut mentions = [Vec::new(), Vec::new()];
        // (Nor is a `#pragma GCC optimize` that decides the stack protector of the functions
        // declared after it.)
        let at = decls.optimized.partition_point(|m| m.0 <= a.min(b));
        if let Some(&(_, asked, untyped)) = at.checked_sub(1).map(|k| &decls.optimized[k]) {
            if let Some(asked) = asked {
                texts[0].push_str(&format!(" #optimize({asked:?})"));
            }
            // (Nor one that has the functions declared after it built without strict
            // aliasing.)
            if untyped {
                texts[0].push_str(" #optimize(untyped)");
            }
        }
        for (part, range) in [(0, a.min(b)..body), (1, body..b)] {
            let mut seen: HashSet<&Rc<str>> = HashSet::new();
            for (i, (tok, dep)) in tokens.by_ref().take(range.len()).enumerate() {
                own[part] |= dep;
                let text = &mut texts[part];
                text.push(' ');
                // (A structure laid out under a `#pragma pack` is another one than the
                // same tokens without it: the pragma is no token of the declaration.)
                if let Some(n) = packed.get(&(range.start + i)) {
                    text.push_str(&format!("#pack({n}) "));
                }
                // (Every literal in full: `Token::text` abridges wide strings.)
                match tok {
                    Tok::Ident(x) | Tok::Num(x) => text.push_str(x),
                    Tok::Punct(p) => text.push_str(p),
                    other => text.push_str(&format!("{other:?}")),
                }
                if let Tok::Ident(s) = tok
                    && seen.insert(s)
                {
                    mentions[part].push(s.clone());
                }
            }
            for m in &mentions[part] {
                v.mentioned_by[part].entry(m.clone()).or_default().push(k as u32);
            }
        }
        v.texts.push(texts);
        v.own.push(own);
        v.mentions.push(mentions);
    }
    for (name, d) in &decls.declares {
        if let Some(list) = v.declares.get_mut(*d as usize)
            && !list.contains(name)
        {
            list.push(name.clone());
            v.decls_of.entry(name.clone()).or_default().push(*d);
        }
    }
    for k in 0..n {
        if v.declares[k].is_empty() && global_asm(&v.texts[k][0]) {
            v.anon_dep |= v.own[k][0] | v.own[k][1];
        }
    }
    v
}

/// Per name, the atoms what it declares depends on: its declarations but for function
/// bodies, with everything they mention.
fn name_deps(v: &View) -> HashMap<Rc<str>, Dep> {
    let mut dep: HashMap<Rc<str>, Dep> = v.name_dep.clone();
    for (n, ds) in &v.decls_of {
        let d = ds
            .iter()
            .fold(v.unit_dep | v.anon_dep, |d, &k| d | v.own[k as usize][0]);
        *dep.entry(n.clone()).or_default() |= d;
    }
    // (A fixpoint: unions only grow, and there are finitely many bits.)
    loop {
        let mut changed = false;
        for (k, names) in v.declares.iter().enumerate() {
            if names.is_empty() {
                continue;
            }
            let acc = (v.mentions[k][0].iter()).fold(v.own[k][0], |d, m| d | dep.get(m).copied().unwrap_or(0));
            for n in names {
                let e = dep.entry(n.clone()).or_default();
                if *e | acc != *e {
                    *e |= acc;
                    changed = true;
                }
            }
        }
        if !changed {
            return dep;
        }
    }
}

impl View {
    /// What the source of `name` (a function or object of the unit) depends on: what it
    /// declares, and its body with what the body mentions.  A name no declaration declares
    /// (a nested function's) depends on everything.
    fn dep_of(&self, deps: &HashMap<Rc<str>, Dep>, name: &str) -> Dep {
        match (deps.get(name), self.decls_of.get(name)) {
            (Some(d), Some(ds)) => ds.iter().fold(*d | self.unit_dep | self.anon_dep, |d, &k| {
                let k = k as usize;
                (self.mentions[k][1].iter()).fold(d | self.own[k][1], |d, m| d | deps.get(m).copied().unwrap_or(0))
            }),
            _ => {
                let all = self.own.iter().fold(self.unit_dep, |d, o| d | o[0] | o[1]);
                self.name_dep.values().fold(all, |d, o| d | o)
            }
        }
    }

    /// The texts of the declarations of `name` (`part` 0: what they declare; 1: function
    /// bodies), in order.
    fn texts_of(&self, name: &str, part: usize) -> Vec<&str> {
        let mut t: Vec<&str> = (self.decls_of.get(name).into_iter().flatten())
            .map(|&k| self.texts[k as usize][part].as_str())
            .collect();
        t.sort_unstable();
        t
    }

    /// The texts of the file-scope `asm` statements (see `global_asm`), in order.
    fn anonymous(&self) -> Vec<&str> {
        let mut t: Vec<&str> = (self.declares.iter().enumerate())
            .filter(|(k, n)| n.is_empty() && global_asm(&self.texts[*k][0]))
            .map(|(k, _)| self.texts[k][0].as_str())
            .collect();
        t.sort_unstable();
        t
    }
}

/// What reading `b` reads otherwise than `a`: the names whose declarations differ, but for
/// function bodies, and every name declared by a declaration that mentions one of them (in
/// either, transitively); the functions whose body differs, or mentions one of them; and
/// whether everything may differ (a file-scope `asm` differs).
fn affected(a: &View, b: &View) -> (BTreeSet<Rc<str>>, bool) {
    let mut decl: BTreeSet<Rc<str>> = BTreeSet::new();
    let mut changed: BTreeSet<Rc<str>> = BTreeSet::new();
    for n in a.decls_of.keys().chain(b.decls_of.keys()) {
        if !decl.contains(n) && a.texts_of(n, 0) != b.texts_of(n, 0) {
            decl.insert(n.clone());
        }
        if a.texts_of(n, 1) != b.texts_of(n, 1) {
            changed.insert(n.clone());
        }
    }
    let all = a.anonymous() != b.anonymous();
    let mut work: Vec<Rc<str>> = decl.iter().cloned().collect();
    // A declaration may mention every name it declares (all the
    // enumerators of an enum). Propagate through each part only once.
    let mut visited = [vec![[false; 2]; a.declares.len()], vec![[false; 2]; b.declares.len()]];
    while let Some(n) = work.pop() {
        for (v, seen) in [a, b].into_iter().zip(&mut visited) {
            // (What mentions it in what it declares declares otherwise; a body that
            // mentions it means otherwise.)
            for &k in v.mentioned_by[0].get(&n).into_iter().flatten() {
                if std::mem::replace(&mut seen[k as usize][0], true) {
                    continue;
                }
                for m in &v.declares[k as usize] {
                    if decl.insert(m.clone()) {
                        work.push(m.clone());
                    }
                }
            }
            for &k in v.mentioned_by[1].get(&n).into_iter().flatten() {
                if !std::mem::replace(&mut seen[k as usize][1], true) {
                    changed.extend(v.declares[k as usize].iter().cloned());
                }
            }
        }
    }
    changed.extend(decl);
    (changed, all)
}

/// Declarations in order, with a newline between each pair. A large
/// initializer can be part of hundreds of functions' signatures. Store
/// its text once and share it with the whole unit and all those functions.
struct Text {
    parts: Vec<Rc<str>>,
    len: u64,
}

impl Text {
    fn new(parts: Vec<Rc<str>>) -> Self {
        debug_assert!(!parts.is_empty());
        let len = parts.iter().map(|s| s.len() as u64 + 1).sum::<u64>() - 1;
        Self { parts, len }
    }
}

/// A reading of a unit that reads something otherwise than the first.
pub(super) struct Other {
    /// The atoms whose value differs from the first reading's.
    pub flips: Dep,
    /// Every reading that reads so (`flips` is the first of them not refuted), with its
    /// answers.
    pub masks: Vec<(Dep, Native)>,
    pub pre: Rc<Pre>,
    /// The names it reads otherwise (see `affected`), and every one where everything may
    /// differ.
    pub changed: BTreeSet<Rc<str>>,
    pub all: bool,
    /// The functions of the unit that name one of its objects with internal linkage that
    /// a changed declaration names (in either reading).
    pub users: BTreeSet<Rc<str>>,
    /// What it reads otherwise, as text: readings that read the same are the same.
    diff: Text,
    /// Per function it reads otherwise, what that function reads in it (its declarations and those
    /// of the names it mentions that it reads otherwise, transitively): a function whose
    /// verification reads nothing else reads the same in two readings where this is the
    /// same.
    sigs: BTreeMap<Rc<str>, Text>,
}

/// One unit, read under the readings its functions need.
pub(super) struct Explored {
    /// The atoms of the first reading whose value is not the default one (see
    /// `Atoms::first`): where the default reading stops at `#error`.
    pub base: Dep,
    pub atoms: Atoms,
    pub others: Vec<Other>,
    /// Functions or objects of the unit (by name) not verified, and why.
    pub unsupported: Vec<(Rc<str>, String)>,
    /// Readings cverif could not read: what they were made for, why, what they answer.
    pub failures: Vec<(Vec<Rc<str>>, String, Native)>,
    /// The answers of the readings the image refutes (see `missing_call`), where they are
    /// portable (see `native_of`), with why.
    pub refuted: Vec<(Option<BTreeMap<String, bool>>, String)>,
    /// Per function or object of the unit, the atoms its source depends on (as far as the
    /// readings made found).
    pub deps: BTreeMap<Rc<str>, Dep>,
    /// What would decide some of the atoms, from every reading made (see `hint_of`).
    pub hints: Vec<(String, Dep)>,
}

/// What would decide the not_sure answers `dep`, of those `hints` names (see
/// `lex::Preprocessor::hints`), as words to add to a message: empty where nothing does.
pub(super) fn hint_of(hints: &[(String, Dep)], dep: Dep) -> String {
    let words: Vec<&str> = (hints.iter())
        .filter(|(_, d)| d & dep != 0)
        .map(|(h, _)| h.as_str())
        .collect();
    if words.is_empty() {
        String::new()
    } else {
        format!(" ({})", words.join("; "))
    }
}

/// Add the hints `more` to `hints`.
fn merge_hints(hints: &mut Vec<(String, Dep)>, more: &[(String, Dep)]) {
    for (h, d) in more {
        match hints.iter_mut().find(|(x, _)| x == h) {
            Some((_, e)) => *e |= d,
            None => hints.push((h.clone(), *d)),
        }
    }
}

/// Every reading of unit `unit` that its `funcs` and `objects` need (see
/// the module's comment), from its first reading `base` (made with the atoms `base_flips`
/// flipped).  `statics`: its objects with internal linkage.  `preprocess` reads the unit
/// with other atoms flipped, `parse` parses a reading alone.
#[allow(clippy::too_many_arguments)]
pub(super) fn explore(
    unit: usize,
    base: &Pre,
    base_flips: Dep,
    base_decls: super::Decls,
    funcs: &[Rc<str>],
    objects: &[Rc<str>],
    statics: &[Rc<str>],
    preprocess: &(dyn Fn(usize, &Atoms, Dep) -> Result<Pre, Fail> + Sync),
    parse: &ParseAlone,
    names_of_image: Option<&ImageNames>,
    shared: &Refutations,
    group: Option<&String>,
) -> Explored {
    let bv = view(base, &base_decls.0, base_decls.1.len(), base_decls.1.contents());
    drop(base_decls);
    let bd = name_deps(&bv);
    let mut atoms = base.atoms.clone();
    let mut hints = base.hints.clone();
    let mut explored: BTreeMap<Rc<str>, Dep> = BTreeMap::new();
    let mut unsupported: Vec<(Rc<str>, String)> = Vec::new();
    let mut pending: BTreeSet<Dep> = BTreeSet::new();
    let mut done: HashSet<Dep> = HashSet::new();
    let add = |name: &Rc<str>,
               d: Dep,
               atoms: &Atoms,
               pending: &mut BTreeSet<Dep>,
               done: &HashSet<Dep>,
               unsupported: &mut Vec<(Rc<str>, String)>| {
        if d & DEP_MANY != 0 {
            unsupported.push((
                name.clone(),
                "not_sure: its source depends on not_sure answers past the 127th of its unit".to_string(),
            ));
            return;
        }
        let k = d.count_ones();
        if k > MAX_ATOMS {
            unsupported.push((
                name.clone(),
                format!(
                    "not_sure: its source depends on {k} not_sure answers ({}): cverif reads a function under every combination of at most {MAX_ATOMS}",
                    atoms.keys_of(d)
                ),
            ));
            return;
        }
        // Every nonempty subset of `d`.
        let mut s = d;
        while s != 0 {
            if !done.contains(&s) {
                pending.insert(s);
            }
            s = (s - 1) & d;
        }
    };
    for name in funcs.iter().chain(objects) {
        let d = bv.dep_of(&bd, name);
        explored.insert(name.clone(), d);
        add(name, d, &atoms, &mut pending, &done, &mut unsupported);
    }
    drop(bd);
    let debug = std::env::var_os("CVERIF_DEBUG_READINGS").is_some();
    let mut others: Vec<Other> = Vec::new();
    let mut failures: Vec<(Dep, String, Native)> = Vec::new();
    let mut refuted: Vec<(Option<BTreeMap<String, bool>>, String)> = Vec::new();
    // Readings refuted before they are made: what is known of their answers without reading
    // them (the atoms that stand for a query's value keep the query of the first reading
    // where what decides that is unchanged) already holds the answers of a refuted one.
    let mut local: Vec<(Dep, Dep)> = Vec::new();
    let predicted = |atoms: &Atoms, mask: Dep| -> Native {
        let flips = base_flips ^ mask;
        let mut n = Native::new();
        for i in 0..atoms.keys.len().min(127) {
            let v = atoms.value(i, flips);
            match base.derived.get(&i) {
                Some((q, decided)) if decided & mask == 0 => {
                    n.entry(q.clone()).or_default().insert(v);
                }
                Some(_) => {}
                None if !atoms.keys[i].contains('@') => {
                    n.entry(atoms.keys[i].clone()).or_default().insert(v);
                }
                None => {}
            }
        }
        n
    };
    while let Some(mask) = pending.pop_first() {
        if (local.iter()).any(|&(d, f)| (base_flips ^ mask) & d == f) || shared.matches(group, &predicted(&atoms, mask))
        {
            done.insert(mask);
            continue;
        }
        if done.len() >= MAX_UNIT_READINGS {
            failures.push((
                mask,
                format!("cverif makes at most {MAX_UNIT_READINGS} readings of a unit"),
                Native::new(),
            ));
            continue;
        }
        done.insert(mask);
        let pre = match preprocess(unit, &atoms, base_flips ^ mask) {
            // (No compiler read the unit so: the binary would not exist.)
            Err(f) if f.infeasible.is_some() => continue,
            Err(f) => {
                failures.push((mask, f.msg, Native::new()));
                continue;
            }
            Ok(pre) => pre,
        };
        atoms = pre.atoms.clone();
        merge_hints(&mut hints, &pre.hints);
        let flips = base_flips ^ mask;
        let (decls, rprog) = match parse(unit, &pre) {
            Ok(d) => d,
            Err(e) => {
                failures.push((mask, e, native_view(&atoms, &pre, flips)));
                continue;
            }
        };
        let v = view(
            &pre,
            &decls,
            decls.toks.len(),
            decls.toks.iter().map(|t| (&t.tok, t.dep())),
        );
        drop(decls);
        let deps = name_deps(&v);
        // A reading the image's bytes refute: no build of it was linked into the image.
        if let Some(names_of_image) = names_of_image
            && let Some((f, g)) = missing_call(&rprog, &v, &pre, names_of_image)
        {
            let why = format!("{f} would call {g}, which the image does not define nor refer to");
            if debug {
                eprintln!(
                    "readings: unit {unit}: refuted where {}: {why}",
                    atoms.describe(mask, flips)
                );
            }
            let d = v.dep_of(&deps, &f) & !DEP_MANY;
            // (Any reading that agrees with this one on what the function depends on reads it
            // alike: refuted too.)
            local.push((d, flips & d));
            let p = native_of(&atoms, &pre, d, flips);
            if let Some(p) = &p {
                shared.add(group, p.clone());
            }
            refuted.push((p, why));
            continue;
        }
        drop(rprog);
        for name in funcs.iter().chain(objects) {
            // (A name the reading does not declare, that the first reading did: it is gone
            // because of the answers it depended on there, and those the text that names it
            // depends on.)
            let d = if v.decls_of.contains_key(name) || !bv.decls_of.contains_key(name) {
                v.dep_of(&deps, name)
            } else {
                deps.get(name).copied().unwrap_or(0) | v.unit_dep | v.anon_dep
            };
            let e = explored[name];
            if d & !e != 0 && !unsupported.iter().any(|u| &u.0 == name) {
                if debug {
                    eprintln!(
                        "readings: unit {unit}: {name} also depends on {} (where {})",
                        atoms.keys_of(d & !e),
                        atoms.describe(mask, flips)
                    );
                }
                explored.insert(name.clone(), e | d);
                add(name, e | d, &atoms, &mut pending, &done, &mut unsupported);
            }
        }
        drop(deps);
        let (changed, all) = affected(&bv, &v);
        if !all && changed.is_empty() {
            continue;
        }
        // Even without file-scope asm, the unit text starts with a
        // newline before the first declaration.
        let mut parts = vec![Rc::from(if all { v.anonymous().join("\n") } else { String::new() })];
        // All names declared together have the same text after the
        // "#name" line. Keep it once per list of declaration indices.
        // In particular a changed enum used to take its full length
        // once per enumerator, quadratic in generated headers.
        let mut texts = HashMap::<&[u32], Rc<str>>::new();
        let mut declarations = HashMap::new();
        for n in &changed {
            let indices = v.decls_of.get(n).map_or(&[][..], Vec::as_slice);
            let text = texts.entry(indices).or_insert_with(|| {
                Rc::from(format!(
                    "{}\n{}",
                    v.texts_of(n, 0).join("\n"),
                    v.texts_of(n, 1).join("\n")
                ))
            });
            declarations.insert(n, parts.len());
            parts.push(Rc::from(format!("#{n}")));
            parts.push(text.clone());
        }
        drop(texts);
        let diff = Text::new(parts);
        // (A reading that reads as another does stands for it.)
        let nat = native_view(&atoms, &pre, flips);
        if let Some(o) = others
            .iter_mut()
            .find(|o| o.diff.len == diff.len && same_reading(&[&o.diff], &[&diff]))
        {
            o.masks.push((mask, nat));
            continue;
        }
        // The functions that name an object of the unit a changed declaration names.
        let mut users = BTreeSet::new();
        for s in statics {
            let named = |w: &View| {
                (0..2).any(|p| {
                    (w.mentioned_by[p].get(s).into_iter().flatten())
                        .any(|&k| w.declares[k as usize].iter().any(|n| changed.contains(n)))
                })
            };
            if named(&bv) || named(&v) {
                for w in [&bv, &v] {
                    for p in 0..2 {
                        for &k in w.mentioned_by[p].get(s).into_iter().flatten() {
                            users.extend(w.declares[k as usize].iter().cloned());
                        }
                    }
                }
            }
        }
        // Only functions defined in this unit are ever looked up in sigs
        // (see plan). Still follow all changed declarations they mention,
        // including types and objects. A file-scope asm change makes every
        // function use the whole diff.
        let mut sigs = BTreeMap::new();
        for n in funcs.iter().filter(|n| !all && changed.contains(*n)) {
            let mut seen: BTreeSet<&Rc<str>> = BTreeSet::from([n]);
            let mut work = vec![n];
            let mut visited = HashSet::new();
            while let Some(m) = work.pop() {
                for &k in v.decls_of.get(m).into_iter().flatten() {
                    if !visited.insert(k) {
                        continue;
                    }
                    for x in v.mentions[k as usize].iter().flatten() {
                        if changed.contains(x) && seen.insert(x) {
                            work.push(x);
                        }
                    }
                }
            }
            let parts = seen
                .into_iter()
                .flat_map(|m| {
                    let at = declarations[m];
                    diff.parts[at..at + 2].iter().cloned()
                })
                .collect();
            sigs.insert(n.clone(), Text::new(parts));
        }
        others.push(Other {
            flips: mask,
            masks: vec![(mask, nat)],
            pre: Rc::new(pre),
            changed,
            all,
            users,
            diff,
            sigs,
        });
    }
    // (Readings cverif could not read leave unsupported what they were made for, unless the
    // image refutes them: see `finish`.)
    let failures = (failures.into_iter())
        .map(|(mask, why, nat)| {
            let names: Vec<Rc<str>> = (explored.iter())
                .filter(|(_, d)| mask & !**d == 0)
                .map(|(n, _)| n.clone())
                .collect();
            let why = format!(
                "not_sure: where {}, cverif cannot read the source: {why}{}",
                atoms.describe(mask, base_flips ^ mask),
                hint_of(&hints, mask)
            );
            (names, why, nat)
        })
        .collect();
    if debug {
        eprintln!(
            "readings: unit {unit}: {} atoms, {} readings made, {} that differ, {} not verified",
            atoms.keys.len(),
            done.len(),
            others.len(),
            unsupported.len(),
        );
        for o in &others {
            eprintln!(
                "readings: unit {unit}: where {}: {} names{}: {}",
                atoms.describe(o.flips, base_flips ^ o.flips),
                o.changed.len(),
                if o.all { " (all)" } else { "" },
                o.changed
                    .iter()
                    .take(12)
                    .map(|n| n.to_string())
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        for (n, why) in &unsupported {
            eprintln!("readings: unit {unit}: {n}: {why}");
        }
        for (n, d) in &explored {
            if d.count_ones() >= 3 {
                eprintln!("readings: unit {unit}: {n} depends on {}", atoms.keys_of(*d));
            }
        }
    }
    // (What would decide the answers a function not verified for them depends on.)
    for (name, why) in &mut unsupported {
        if why.starts_with("not_sure: its source depends on") {
            let d = explored.get(name).copied().unwrap_or(0);
            why.push_str(&hint_of(&hints, if d & DEP_MANY != 0 { !0 } else { d }));
        }
    }
    Explored {
        base: base_flips,
        atoms,
        others,
        unsupported,
        failures,
        refuted,
        deps: explored,
        hints,
    }
}

/// What a reading says of the compiler, in terms the compiler answers alike in every unit
/// it builds with the same options: per feature query (or `defined(__has_builtin)`, or the
/// truth of an `#if` on predefined macros), the answers the reading gives it.  An atom that
/// stands for a value several answers decide together (`Preprocessor::derived`) gives the
/// answer of the query that decides it in the reading.
pub(super) type Native = BTreeMap<String, BTreeSet<bool>>;

/// The answers of a reading the image refutes, in the terms of [`Native`].
pub(super) type Answers = BTreeMap<String, bool>;

/// How a reading of a unit is parsed alone: its declarations, and the program.
pub(super) type ParseAlone = dyn Fn(usize, &Pre) -> Result<(UnitDecls, Program), String> + Sync;

fn native_view(atoms: &Atoms, pre: &Pre, flips: Dep) -> Native {
    let mut n = Native::new();
    // (Atoms not portable are left out: a reading matches a refuted one only by these.)
    for i in 0..atoms.keys.len().min(127) {
        let v = atoms.value(i, flips);
        match pre.derived.get(&i) {
            Some((q, _)) => n.entry(q.clone()).or_default().insert(v),
            None if !atoms.keys[i].contains('@') => n.entry(atoms.keys[i].clone()).or_default().insert(v),
            None => continue,
        };
    }
    n
}

/// The answers of the reading made with `flips` to the atoms of `dep`, in the terms of
/// `Native`: None where one of them is not portable (an atom that stands for a value its
/// macros decide, where the reading does not say which query's it is).
fn native_of(atoms: &Atoms, pre: &Pre, dep: Dep, flips: Dep) -> Option<BTreeMap<String, bool>> {
    let mut out = BTreeMap::new();
    let mut work: Vec<usize> = (0..atoms.keys.len().min(127)).filter(|&i| dep >> i & 1 == 1).collect();
    let mut seen: BTreeSet<usize> = work.iter().copied().collect();
    while let Some(i) = work.pop() {
        let v = atoms.value(i, flips);
        let key = match pre.derived.get(&i) {
            Some((q, decided)) => {
                // (Its value is the query's where what decides that has its value here.)
                for j in 0..atoms.keys.len().min(127) {
                    if decided >> j & 1 == 1 && seen.insert(j) {
                        work.push(j);
                    }
                }
                if decided & DEP_MANY != 0 {
                    return None;
                }
                q.clone()
            }
            None if atoms.keys[i].contains('@') => return None,
            None => atoms.keys[i].clone(),
        };
        if out.insert(key, v).is_some_and(|w| w != v) {
            return None;
        }
    }
    Some(out)
}

/// A function the image has the code of, which in this reading calls a function the image
/// neither defines nor refers to: (the function, the callee).  No build of the reading was
/// linked into the image then: the call would have referred to the callee, and the link
/// would have failed (the reading's declaration of the callee, an implicit one, is not
/// weak).
///
/// Only where the compiler must have emitted the call, conservatively:
/// - the function has external linkage, is not weak, and the image has a global function
///   of its name: its code is there, as compiled;
/// - the call is the first thing its body does on entry (before any branch, any other call,
///   anything that could keep the call from being reached), with operands that are
///   constants evaluating without undefined behaviour: it is reached whenever the function
///   is entered, and nothing lets the compiler take it away;
/// - the callee has no declaration of its own in the unit (only the implicit one of the
///   call: no attribute says it is pure, weak or anything else), is not named by a
///   `#pragma weak`, and is no name the compiler may know a meaning of, which it could
///   expand in place: the unit's own records (its debug information), or where they do not
///   say, the command line cverif was told it was built with (`--options`, its compilation
///   database entry: a fact about the build, as the records are), say it was built in a
///   strict ISO mode (`-std=c99`, not `-std=gnu99`) of a standard before C23, and the name is not one that standard reserves or gives a
///   meaning (`reserved_by_standard`: its library's names and their future directions,
///   names that begin with an underscore).  No table of what a compiler knows is consulted.
///
/// What remains is an argument from the standard, not a belief about a compiler: in a
/// strict ISO mode the compiler implements that standard, under which an identifier the
/// standard does not reserve is the program's to define with any meaning (another unit, or
/// the link, could supply a function of that name doing anything); a call to it, with
/// operands that are constants, must be made as a call to that external name, which the
/// link then needs.  (The call's implicit declaration is C90's, an extension in C99 and
/// later that gives the name no other meaning; GCC and clang document that their built-in
/// forms of names outside the ISO standard are off in the strict modes, which is what the
/// standard asks.)  A unit of a GNU mode, or of a mode neither recorded nor given, refutes
/// nothing.
fn missing_call(prog: &Program, v: &View, pre: &Pre, image: &ImageNames) -> Option<(Rc<str>, String)> {
    use super::ast::{BinOp, EK, Expr, OpKind, Term};
    fn constant(e: &Expr) -> Option<i128> {
        match &e.kind {
            EK::Const(c) => Some(*c as i64 as i128),
            EK::Cast(x) => constant(x),
            _ => None,
        }
    }
    // Operands that evaluate without undefined behaviour, whatever they are.
    fn safe(e: &Expr) -> bool {
        match &e.kind {
            EK::Const(_) | EK::FConst(_) | EK::Str(_) => true,
            EK::Addr(x) => matches!(x.kind, EK::Str(_)),
            EK::Cast(x) | EK::LogNot(x) | EK::BitNot(x) => safe(x),
            EK::LogAnd(a, b) | EK::LogOr(a, b) => safe(a) && safe(b),
            EK::Bin(op, a, b) => {
                if !safe(a) || !safe(b) {
                    return false;
                }
                match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mul => {
                        let (Some(x), Some(y)) = (constant(a), constant(b)) else {
                            return false;
                        };
                        let r = match op {
                            BinOp::Add => x + y,
                            BinOp::Sub => x - y,
                            _ => x * y,
                        };
                        (i32::MIN as i128..=i32::MAX as i128).contains(&r)
                            && (i32::MIN as i128..=i32::MAX as i128).contains(&x)
                            && (i32::MIN as i128..=i32::MAX as i128).contains(&y)
                    }
                    BinOp::Div | BinOp::Rem | BinOp::Shl | BinOp::Shr | BinOp::CheckedIndex { .. } => false,
                    _ => true,
                }
            }
            _ => false,
        }
    }
    // Only in a unit the image records, or cverif was told, was built in a strict ISO mode
    // of a standard before C23 (see the comment above).
    let (stdc, _) = pre.iso.filter(|&(v, _)| v < 202311)?;
    let known = |g: &str| {
        image.defined.contains(g)
            || image.referenced.contains(g)
            || pre.weak_names.contains(g)
            || reserved_by_standard(g, stdc)
    };
    for (fi, f) in prog.funcs.iter().enumerate() {
        let Some(body) = &f.body else { continue };
        if f.is_static || prog.weak_defs.contains(&(fi as u32)) || !image.global_funcs.contains(&*f.name) {
            continue;
        }
        let mut b = 0usize;
        let mut seen = BTreeSet::new();
        'walk: while seen.insert(b) {
            let Some(block) = body.blocks.get(b) else { break };
            for op in &block.ops {
                match &op.kind {
                    OpKind::Init { items, .. } if items.iter().all(|(_, e)| safe(e)) => continue,
                    OpKind::Eval(e) => {
                        let mut e = e;
                        while let EK::Cast(x) = &e.kind {
                            e = x;
                        }
                        let EK::Call(callee, args) = &e.kind else { break 'walk };
                        let callee = match &callee.kind {
                            EK::Addr(x) => x,
                            _ => callee,
                        };
                        let EK::Func(g) = callee.kind else { break 'walk };
                        let Some(gf) = prog.funcs.get(g as usize) else {
                            break 'walk;
                        };
                        let name = &*gf.name;
                        // (Declared by something other than the call's own implicit
                        // declaration: what it says is not known here.)
                        let declared = (v.decls_of.get(name).into_iter().flatten())
                            .any(|&k| v.mentions[k as usize][0].iter().any(|m| &**m == name));
                        if gf.body.is_none() && !declared && args.iter().all(safe) && !known(name) {
                            return Some((f.name.clone(), name.to_string()));
                        }
                        break 'walk;
                    }
                    _ => break 'walk,
                }
            }
            match block.term {
                Term::Jump(n) => b = n,
                _ => break,
            }
        }
    }
    None
}

/// Whether the C standard `stdc` (a `__STDC_VERSION__` value, 0 for C90; C95's amendment is
/// read with it) reserves `name` as an identifier with external linkage, or gives it a
/// meaning of its own: a function or macro of its library (C11 7.1.3: every external
/// identifier of the library's clauses, including its future directions, is reserved for
/// use as an identifier with external linkage; a macro name, once its header is included),
/// or an identifier beginning with an underscore.  These are the names an implementation
/// of that standard may know a meaning of (expand a call to in place, or take it away).
/// What it is, is the standards' text: C90 7, its Amendment 1, C99 7 and 7.26, C11 7, 7.31
/// and Annex K (C17 adds none); a unit of C23 or later is never given here (see
/// `missing_call`).  Conservative where a pattern of the future directions covers more
/// names than one header would add.
fn reserved_by_standard(name: &str, stdc: u32) -> bool {
    let b = name.as_bytes();
    let lower_after = |p: &str| {
        name.strip_prefix(p)
            .and_then(|r| r.bytes().next())
            .is_some_and(|c| c.is_ascii_lowercase())
    };
    let upper_after = |p: &str| {
        name.strip_prefix(p)
            .and_then(|r| r.bytes().next())
            .is_some_and(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    };
    if b.first() == Some(&b'_') {
        return true;
    }
    // Future library directions (C90 7.13, Amendment 1 7.16.6, C99 7.26, C11 7.31).
    if ["is", "to", "str", "mem", "wcs"].iter().any(|p| lower_after(p))
        || ["E", "SIG", "SIG_", "LC_"].iter().any(|p| upper_after(p))
    {
        return true;
    }
    if stdc >= 199901
        && (["PRI", "SCN"]
            .iter()
            .any(|p| lower_after(p) || name.strip_prefix(p).is_some_and(|r| r.starts_with('X')))
            || ["INT", "UINT", "FE_"].iter().any(|p| upper_after(p))
            || ((name.starts_with("int") || name.starts_with("uint")) && name.ends_with("_t")))
    {
        return true;
    }
    if stdc >= 201112
        && ([
            "cnd_",
            "mtx_",
            "thrd_",
            "tss_",
            "atomic_",
            "memory_order_",
            "ATOMIC_",
            "TIME_",
        ]
        .iter()
        .any(|p| lower_after(p) || upper_after(p))
            || name.ends_with("_s"))
    {
        return true;
    }
    // The mathematical functions, each also with the `f` and `l` suffixes (C90 7.13.4
    // reserves those of its own; C99 names them).
    let base = |n: &str| STD_MATH.iter().any(|m| m.0 <= stdc && m.1.contains(&n));
    if base(name) || name.strip_suffix(['f', 'l']).is_some_and(base) {
        return true;
    }
    STD_NAMES
        .iter()
        .any(|(since, names)| *since <= stdc && names.contains(&name))
}

/// The functions of the standard library's mathematical headers (`<math.h>`,
/// `<complex.h>`; C99's future directions for `<complex.h>`), by the standard that adds
/// them: each is reserved with the `f` and `l` suffixes too.
const STD_MATH: &[(u32, &[&str])] = &[
    (
        0,
        &[
            "acos", "asin", "atan", "atan2", "cos", "sin", "tan", "cosh", "sinh", "tanh", "exp", "frexp", "ldexp",
            "log", "log10", "modf", "pow", "sqrt", "ceil", "fabs", "floor", "fmod",
        ],
    ),
    (
        199901,
        &[
            "acosh",
            "asinh",
            "atanh",
            "exp2",
            "expm1",
            "ilogb",
            "log1p",
            "log2",
            "logb",
            "scalbn",
            "scalbln",
            "cbrt",
            "hypot",
            "erf",
            "erfc",
            "lgamma",
            "tgamma",
            "nearbyint",
            "rint",
            "lrint",
            "llrint",
            "round",
            "lround",
            "llround",
            "trunc",
            "remainder",
            "remquo",
            "copysign",
            "nan",
            "nextafter",
            "nexttoward",
            "fdim",
            "fmax",
            "fmin",
            "fma",
            "fpclassify",
            "isfinite",
            "isinf",
            "isnan",
            "isnormal",
            "signbit",
            "isgreater",
            "isgreaterequal",
            "isless",
            "islessequal",
            "islessgreater",
            "isunordered",
            "cabs",
            "cacos",
            "cacosh",
            "carg",
            "casin",
            "casinh",
            "catan",
            "catanh",
            "ccos",
            "ccosh",
            "cexp",
            "cimag",
            "clog",
            "conj",
            "cpow",
            "cproj",
            "creal",
            "csin",
            "csinh",
            "csqrt",
            "ctan",
            "ctanh",
            "cerf",
            "cerfc",
            "cexp2",
            "cexpm1",
            "clog10",
            "clog1p",
            "clog2",
            "clgamma",
            "ctgamma",
        ],
    ),
];

/// The other names of the standard library (functions, and macros a call could name), by
/// the standard that adds them (0: C90 and its Amendment 1), but for those the patterns of
/// `reserved_by_standard` cover (`is*`, `to*`, `str*`, `mem*`, `wcs*`, ...).
const STD_NAMES: &[(u32, &[&str])] = &[
    (
        0,
        &[
            "assert",
            "setlocale",
            "localeconv",
            "setjmp",
            "longjmp",
            "signal",
            "raise",
            "va_start",
            "va_arg",
            "va_end",
            "offsetof",
            "remove",
            "rename",
            "tmpfile",
            "tmpnam",
            "fclose",
            "fflush",
            "fopen",
            "freopen",
            "setbuf",
            "setvbuf",
            "fprintf",
            "fscanf",
            "printf",
            "scanf",
            "sprintf",
            "sscanf",
            "vfprintf",
            "vprintf",
            "vsprintf",
            "fgetc",
            "fgets",
            "fputc",
            "fputs",
            "getc",
            "getchar",
            "gets",
            "putc",
            "putchar",
            "puts",
            "ungetc",
            "fread",
            "fwrite",
            "fgetpos",
            "fseek",
            "fsetpos",
            "ftell",
            "rewind",
            "clearerr",
            "feof",
            "ferror",
            "perror",
            "atof",
            "atoi",
            "atol",
            "rand",
            "srand",
            "calloc",
            "free",
            "malloc",
            "realloc",
            "abort",
            "atexit",
            "exit",
            "getenv",
            "system",
            "bsearch",
            "qsort",
            "abs",
            "div",
            "labs",
            "ldiv",
            "mblen",
            "mbtowc",
            "wctomb",
            "mbstowcs",
            "clock",
            "difftime",
            "mktime",
            "time",
            "asctime",
            "ctime",
            "gmtime",
            "localtime",
            "btowc",
            "fgetwc",
            "fgetws",
            "fputwc",
            "fputws",
            "fwide",
            "fwprintf",
            "fwscanf",
            "getwc",
            "getwchar",
            "mbrlen",
            "mbrtowc",
            "mbsinit",
            "mbsrtowcs",
            "putwc",
            "putwchar",
            "swprintf",
            "swscanf",
            "ungetwc",
            "vfwprintf",
            "vswprintf",
            "vwprintf",
            "wcrtomb",
            "wctob",
            "wmemchr",
            "wmemcmp",
            "wmemcpy",
            "wmemmove",
            "wmemset",
            "wprintf",
            "wscanf",
            "wctrans",
            "wctype",
            "NULL",
            "BUFSIZ",
            "EOF",
            "FILENAME_MAX",
            "FOPEN_MAX",
            "L_tmpnam",
            "SEEK_CUR",
            "SEEK_END",
            "SEEK_SET",
            "TMP_MAX",
            "stderr",
            "stdin",
            "stdout",
            "errno",
            "CLOCKS_PER_SEC",
            "HUGE_VAL",
            "MB_CUR_MAX",
            "RAND_MAX",
            "EXIT_FAILURE",
            "EXIT_SUCCESS",
            "WEOF",
            "WCHAR_MAX",
            "WCHAR_MIN",
        ],
    ),
    (
        199901,
        &[
            "feclearexcept",
            "fegetexceptflag",
            "feraiseexcept",
            "fesetexceptflag",
            "fetestexcept",
            "fegetround",
            "fesetround",
            "fegetenv",
            "feholdexcept",
            "fesetenv",
            "feupdateenv",
            "imaxabs",
            "imaxdiv",
            "atoll",
            "llabs",
            "lldiv",
            "_Exit",
            "snprintf",
            "vsnprintf",
            "vfscanf",
            "vscanf",
            "vsscanf",
            "vfwscanf",
            "vswscanf",
            "vwscanf",
            "va_copy",
            "bool",
            "true",
            "false",
            "complex",
            "imaginary",
            "I",
            "HUGE_VALF",
            "HUGE_VALL",
            "INFINITY",
            "NAN",
            "MATH_ERRNO",
            "MATH_ERREXCEPT",
            "math_errhandling",
            "FP_INFINITE",
            "FP_NAN",
            "FP_NORMAL",
            "FP_SUBNORMAL",
            "FP_ZERO",
            "FP_FAST_FMA",
            "FP_FAST_FMAF",
            "FP_FAST_FMAL",
            "FP_ILOGB0",
            "FP_ILOGBNAN",
            "DECIMAL_DIG",
            "PTRDIFF_MIN",
            "PTRDIFF_MAX",
            "SIZE_MAX",
            "SIG_ATOMIC_MIN",
            "SIG_ATOMIC_MAX",
            "WINT_MIN",
            "WINT_MAX",
            "fenv_t",
            "fexcept_t",
        ],
    ),
    (
        201112,
        &[
            "aligned_alloc",
            "at_quick_exit",
            "quick_exit",
            "c16rtomb",
            "c32rtomb",
            "mbrtoc16",
            "mbrtoc32",
            "call_once",
            "kill_dependency",
            "timespec_get",
            "static_assert",
            "alignas",
            "alignof",
            "noreturn",
            "thread_local",
            "CMPLX",
            "CMPLXF",
            "CMPLXL",
            "ONCE_FLAG_INIT",
            "TSS_DTOR_ITERATIONS",
            "RSIZE_MAX",
        ],
    ),
];

/// The answers of the readings the image refutes, as they are found, per group of units
/// (see `finish`): readings of other units that give the same are not made.
#[derive(Default)]
pub(super) struct Refutations(std::sync::Mutex<Vec<(Option<String>, Answers)>>);

impl Refutations {
    fn add(&self, group: Option<&String>, p: BTreeMap<String, bool>) {
        if let Some(g) = group {
            self.0.lock().unwrap().push((Some(g.clone()), p));
        }
    }

    fn matches(&self, group: Option<&String>, n: &Native) -> bool {
        group.is_some_and(|g| {
            (self.0.lock().unwrap().iter())
                .any(|(h, p)| h.as_ref() == Some(g) && p.iter().all(|(k, v)| n.get(k).is_some_and(|s| s.contains(v))))
        })
    }
}

/// Drop from every unit the readings the image refutes (see `missing_call`): those of the
/// unit itself, and those of every unit its compiler built with the same options (`groups`:
/// per unit, its producer where it records its options, else its producer with the command
/// line cverif was told it was built with), which answers the queries alike; and, of what no reading left could not be read, the failures.
pub(super) fn finish(explored: &mut [Explored], groups: &[Option<String>]) {
    // (The answers of refuted readings, per group; a unit without a group only its own.)
    let mut refuted: Vec<(Option<String>, usize, Answers, String)> = Vec::new();
    for (u, e) in explored.iter().enumerate() {
        for (p, why) in &e.refuted {
            if let Some(p) = p {
                refuted.push((groups.get(u).cloned().flatten(), u, p.clone(), why.clone()));
            }
        }
    }
    let matches = |u: usize, n: &Native| {
        (refuted.iter())
            .filter(|(g, from, ..)| *from == u || (g.is_some() && g.as_ref() == groups.get(u).and_then(Option::as_ref)))
            .find(|(_, _, p, _)| p.iter().all(|(k, v)| n.get(k).is_some_and(|s| s.contains(v))))
            .map(|r| r.3.clone())
    };
    let debug = std::env::var_os("CVERIF_DEBUG_READINGS").is_some();
    for (u, e) in explored.iter_mut().enumerate() {
        let mut kept = Vec::new();
        for mut o in std::mem::take(&mut e.others) {
            o.masks.retain(|(mask, n)| match matches(u, n) {
                Some(why) => {
                    if debug {
                        eprintln!(
                            "readings: unit {u}: refuted where {}: {why}",
                            e.atoms.describe(*mask, e.base ^ mask)
                        );
                    }
                    false
                }
                None => true,
            });
            if let Some(&(mask, _)) = o.masks.first() {
                o.flips = mask;
                kept.push(o);
            }
        }
        e.others = kept;
        for (names, why, n) in std::mem::take(&mut e.failures) {
            if matches(u, &n).is_some() {
                continue;
            }
            for name in names {
                if !e.unsupported.iter().any(|x| x.0 == name) {
                    e.unsupported.push((name, why.clone()));
                }
            }
        }
    }
}

/// Makes the program with some units read otherwise: (unit, its reading).
pub(super) type Assembler = dyn Fn(&[(usize, Rc<Pre>)]) -> Result<Program, String>
    + Send
    + Sync
    + std::panic::RefUnwindSafe
    + std::panic::UnwindSafe;

/// What one program verifies: the units read otherwise (unit, reading), and those that may
/// not be read so (the function verified there needs another reading of theirs).
#[derive(Default)]
struct Plan {
    read: BTreeMap<u16, usize>,
    first: BTreeSet<u16>,
    forbid: BTreeSet<(u16, usize)>,
    funcs: Vec<u32>,
    callers: Vec<(u32, Vec<u32>, (u16, usize))>,
}

/// One function to verify under a reading: the reading of its unit (`read`), the units
/// that must be read first, and the readings of other units that must not be there.
struct Job {
    read: (u16, usize),
    first: Vec<u16>,
    forbid: Vec<(u16, usize)>,
    what: Kind,
}

enum Kind {
    Func(u32),
    /// A caller of the functions (whose code it may follow) the reading changes.
    Caller(u32, Vec<u32>, (u16, usize)),
    Data,
}

/// Exactly the comparison of the two texts joined with newlines, including
/// the case where declaration or callee boundaries fall in different places.
fn same_reading(a: &[&Text], b: &[&Text]) -> bool {
    fn parts<'a>(texts: &'a [&Text]) -> impl Iterator<Item = &'a Rc<str>> + 'a {
        texts.iter().flat_map(|t| &t.parts)
    }
    if parts(a).map(|p| p.len()).eq(parts(b).map(|p| p.len())) {
        return parts(a).zip(parts(b)).all(|(x, y)| Rc::ptr_eq(x, y) || x == y);
    }
    fn bytes<'a>(texts: &'a [&Text]) -> impl Iterator<Item = u8> + 'a {
        parts(texts)
            .enumerate()
            .flat_map(|(i, s)| (i > 0).then_some(b'\n').into_iter().chain(s.bytes()))
    }
    bytes(a).eq(bytes(b))
}

/// The readings to verify, from every unit's `explored` readings (see the module's
/// comment), and the functions of `prog` (the first reading) not verified, with why.
pub(super) fn plan<'a>(
    prog: &Program,
    explored: &'a [Explored],
    assemble: Rc<Assembler>,
) -> (Vec<Reading>, Vec<(u32, String)>) {
    let mut not_sure: Vec<(u32, String)> = Vec::new();
    if explored.iter().all(|e| e.others.is_empty() && e.unsupported.is_empty()) {
        return (Vec::new(), not_sure);
    }
    let callers = super::callers::callers(prog).callers;
    let mut callees: Vec<Vec<u32>> = vec![Vec::new(); prog.funcs.len()];
    for (g, cs) in callers.iter().enumerate() {
        for &c in cs {
            if let Some(l) = callees.get_mut(c as usize) {
                l.push(g as u32);
            }
        }
    }
    let def_unit = |f: u32| prog.func_def_unit.get(f as usize).copied().flatten();
    // The functions of each unit, by name.
    let mut by_name: HashMap<(u16, &str), u32> = HashMap::new();
    for (f, func) in prog.funcs.iter().enumerate() {
        if func.body.is_some()
            && let Some(u) = def_unit(f as u32)
        {
            by_name.insert((u, &*func.name), f as u32);
        }
    }
    let up = |start: &BTreeSet<u32>| -> BTreeSet<u32> {
        let mut set = start.clone();
        let mut work: Vec<u32> = start.iter().copied().collect();
        while let Some(x) = work.pop() {
            for &c in callers.get(x as usize).into_iter().flatten() {
                if set.insert(c) {
                    work.push(c);
                }
            }
        }
        set
    };
    // Not verified: and so neither is what may follow its code (its callers).
    let mut dropped: BTreeMap<u32, String> = BTreeMap::new();
    for (u, e) in explored.iter().enumerate() {
        for (name, why) in &e.unsupported {
            if let Some(&f) = by_name.get(&(u as u16, &**name)) {
                dropped.entry(f).or_insert_with(|| why.clone());
            }
        }
    }
    let first_dropped: BTreeSet<u32> = dropped.keys().copied().collect();
    for f in up(&first_dropped) {
        if !dropped.contains_key(&f) {
            let why = format!(
                "not_sure: it calls a function whose source depends on not_sure answers it is not verified under ({})",
                dropped.values().next().cloned().unwrap_or_default()
            );
            dropped.insert(f, why);
        }
    }
    // Per reading: the functions it changes (with what they read of the unit), and their
    // callers, with the changed functions each may follow.
    let mut changes: BTreeMap<(u16, usize), BTreeSet<u32>> = BTreeMap::new();
    let mut follows: BTreeMap<(u16, usize), BTreeMap<u32, Vec<u32>>> = BTreeMap::new();
    let mut data_only: Vec<(u16, usize)> = Vec::new();
    for (u, e) in explored.iter().enumerate() {
        let u = u as u16;
        for (k, o) in e.others.iter().enumerate() {
            let mut set: BTreeSet<u32> = (by_name.iter())
                .filter(|((fu, n), _)| *fu == u && (o.all || o.changed.contains(*n) || o.users.contains(*n)))
                .map(|(_, &f)| f)
                .collect();
            // The unit's functions with internal linkage they call.
            let mut work: Vec<u32> = set.iter().copied().collect();
            while let Some(x) = work.pop() {
                for &g in callees.get(x as usize).into_iter().flatten() {
                    if prog.funcs[g as usize].is_static && def_unit(g) == Some(u) && set.insert(g) {
                        work.push(g);
                    }
                }
            }
            if set.is_empty() {
                data_only.push((u, k));
                continue;
            }
            let mut of: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
            for &g in &set {
                for c in up(&BTreeSet::from([g])) {
                    if !set.contains(&c) {
                        of.entry(c).or_default().push(g);
                    }
                }
            }
            follows.insert((u, k), of);
            changes.insert((u, k), set);
        }
    }
    // Per function: the readings that change it, told apart by what they read otherwise.
    // What a function with external linkage whose own source the reading changes reads is
    // its source and what that mentions (`Other::sigs`); of any other (one with internal
    // linkage reads what its callers pass, one that names a changed object of the unit
    // what the others do with it), all of what the reading changes.
    let what_it_reads = |f: u32, o: &'a Other| -> &'a Text {
        let name = &prog.funcs[f as usize].name;
        match o.sigs.get(name) {
            Some(sig) if !o.all && !prog.funcs[f as usize].is_static && !o.users.contains(name) => sig,
            _ => &o.diff,
        }
    };
    let mut per: BTreeMap<u32, Vec<(u16, usize)>> = BTreeMap::new();
    let mut seen: HashMap<(u32, u64), Vec<&Text>> = HashMap::new();
    let mut func_keys = 0u64;
    for (&(u, k), set) in &changes {
        let e = &explored[u as usize];
        for &f in set {
            let text = what_it_reads(f, &e.others[k]);
            let keys = seen.entry((f, text.len)).or_default();
            if !keys.iter().any(|&key| same_reading(&[key], &[text])) {
                keys.push(text);
                func_keys += text.len;
                per.entry(f).or_default().push((u, k));
            }
        }
    }
    let mut caller_keys = 0u64;
    drop(seen);
    crate::timing::mark("readings: find callers");
    // Per function: the other units' readings that change a function it may follow.
    let mut followed: BTreeMap<u32, Vec<(u16, usize)>> = BTreeMap::new();
    for (&r, of) in &follows {
        for &c in of.keys() {
            followed.entry(c).or_default().push(r);
        }
    }
    // The programs: as few as the jobs allow.
    let mut plans: Vec<Plan> = Vec::new();
    let mut place = |job: Job| {
        let (u, k) = job.read;
        let fits = |p: &Plan| {
            p.read.get(&u).is_none_or(|x| *x == k)
                && !p.first.contains(&u)
                && !p.forbid.contains(&(u, k))
                && job.first.iter().all(|b| !p.read.contains_key(b))
                && job.forbid.iter().all(|(x, kx)| p.read.get(x) != Some(kx))
        };
        let at = match plans.iter().position(fits) {
            Some(i) => i,
            None => {
                plans.push(Plan::default());
                plans.len() - 1
            }
        };
        let p = &mut plans[at];
        p.read.insert(u, k);
        p.first.extend(job.first.iter().copied());
        p.forbid.extend(job.forbid.iter().copied());
        match job.what {
            Kind::Func(f) => p.funcs.push(f),
            Kind::Caller(c, gs, r) => p.callers.push((c, gs, r)),
            Kind::Data => {}
        }
    };
    for (u, k) in data_only {
        place(Job {
            read: (u, k),
            first: Vec::new(),
            forbid: Vec::new(),
            what: Kind::Data,
        });
    }
    for (&f, rs) in &per {
        if dropped.contains_key(&f) {
            continue;
        }
        if rs.len() + 1 > MAX_READINGS {
            let (u, _) = rs[0];
            let e = &explored[u as usize];
            let d = rs.iter().fold(0, |d, &(_, k)| d | e.others[k].flips);
            dropped.insert(
                f,
                format!(
                    "not_sure: its source reads in {} ways under the not_sure answers it depends on ({}): cverif verifies a function under at most {MAX_READINGS}",
                    rs.len() + 1,
                    e.atoms.keys_of(d)
                ),
            );
            continue;
        }
        // (Verified where what it may follow is read first.)
        let forbid: Vec<(u16, usize)> = followed.get(&f).cloned().unwrap_or_default();
        for &r in rs {
            place(Job {
                read: r,
                first: Vec::new(),
                forbid: forbid.clone(),
                what: Kind::Func(f),
            });
        }
    }
    // (A caller whose changed callees read alike in two readings of their unit is verified
    // under one.)
    // The comparison key used to concatenate the entire text of each callee
    // for every caller. A single large unit can have thousands of both. Keep
    // slices of the texts instead, and forget them at the next unit: only
    // readings of the same unit were ever compared.
    let mut seen: HashMap<(u32, u64), Vec<Vec<&Text>>> = HashMap::new();
    let mut unit = None;
    for (&r, of) in &follows {
        if unit != Some(r.0) {
            seen.clear();
            unit = Some(r.0);
        }
        for (&c, gs) in of {
            if dropped.contains_key(&c) {
                continue;
            }
            let o = &explored[r.0 as usize].others[r.1];
            // (What it may follow of them is their source and what that mentions.)
            let reads: Vec<&Text> = (gs.iter())
                .map(|&g| match o.sigs.get(&prog.funcs[g as usize].name) {
                    Some(sig) if !o.all => sig,
                    _ => &o.diff,
                })
                .collect();
            let len = reads.iter().map(|s| s.len + 1).sum::<u64>().saturating_sub(1);
            let keys = seen.entry((c, len)).or_default();
            if keys.iter().any(|key| same_reading(key, &reads)) {
                continue;
            }
            caller_keys += len;
            keys.push(reads);
            // (Verified where its own unit is read first, and so is what else it may follow.)
            let forbid: Vec<(u16, usize)> = (followed.get(&c).into_iter().flatten())
                .copied()
                .filter(|x| *x != r)
                .collect();
            let first = def_unit(c).filter(|u| *u != r.0).into_iter().collect();
            place(Job {
                read: r,
                first,
                forbid,
                what: Kind::Caller(c, gs.clone(), r),
            });
        }
    }
    drop(seen);
    drop(followed);
    if std::env::var_os("CVERIF_DEBUG_READINGS").is_some() {
        eprintln!("readings: logical text bytes {func_keys} for functions, {caller_keys} for callers");
    }
    crate::timing::mark("readings: schedule callers");
    // A function's readings, in words: those of its unit it is verified under.
    let describe = |key: &(u16, usize), first: bool| -> String {
        let e = &explored[key.0 as usize];
        let o = &e.others[key.1];
        let flips = if first { e.base } else { e.base ^ o.flips };
        e.atoms.describe(o.flips, flips)
    };
    if std::env::var_os("CVERIF_DEBUG_READINGS").is_some() {
        eprintln!("readings: {} programs", plans.len());
        for p in &plans {
            eprintln!(
                "readings: {} units read otherwise: {} functions, {} callers",
                p.read.len(),
                p.funcs.len(),
                p.callers.len()
            );
        }
    }
    let mut readings = Vec::new();
    for p in plans {
        let key: Vec<(usize, Rc<Pre>)> = (p.read.iter())
            .map(|(&u, &k)| (u as usize, explored[u as usize].others[k].pre.clone()))
            .collect();
        let several = p.read.len() > 1;
        let what: Vec<String> = (p.read.iter())
            .map(|(&u, &k)| {
                let at = if several {
                    format!("in {}: ", prog.units.get(u as usize).map_or("?", |s| s.as_str()))
                } else {
                    String::new()
                };
                format!("{at}{}", describe(&(u, k), false))
            })
            .collect();
        let entry = |f: u32| {
            let u = def_unit(f).unwrap_or(0);
            (prog.funcs[f as usize].name.clone(), u)
        };
        let words = |f: u32| -> (String, String) {
            // (The reading of the unit that changes it, or of the one that changes what it
            // may follow.)
            let u = def_unit(f).unwrap_or(0);
            match p.read.get(&u) {
                Some(&k) => (describe(&(u, k), false), describe(&(u, k), true)),
                None => (what.join("; "), String::from("as first read")),
            }
        };
        let funcs = (p.funcs.iter())
            .map(|&f| {
                let (n, u) = entry(f);
                let (w, first) = words(f);
                (n, u, w, first)
            })
            .collect();
        let callers = (p.callers.iter())
            .map(|(c, gs, r)| {
                let (name, unit) = entry(*c);
                // (What it calls of what the reading changes, or of their callers.)
                let within = |g: &u32| {
                    changes.get(r).is_some_and(|s| s.contains(g)) || follows.get(r).is_some_and(|f| f.contains_key(g))
                };
                let direct = (callees.get(*c as usize).into_iter().flatten())
                    .filter(|g| within(g))
                    .map(|&g| entry(g))
                    .collect();
                // (The readings of the callees' units.)
                let (mut w, mut first) = (Vec::new(), Vec::new());
                for g in gs {
                    let u = def_unit(*g).unwrap_or(0);
                    if let Some(&k) = p.read.get(&u) {
                        let (a, b) = (describe(&(u, k), false), describe(&(u, k), true));
                        if !w.contains(&a) {
                            w.push(a);
                            first.push(b);
                        }
                    }
                }
                ReadingCaller {
                    name,
                    unit,
                    what: w.join("; "),
                    first: first.join("; "),
                    direct,
                    // (Its own unit's readings are verified apart from another unit's.)
                    combined: unit != r.0 && per.contains_key(c),
                }
            })
            .collect();
        let changed = (p.read.iter())
            .flat_map(|(&u, &k)| changes.get(&(u, k)).into_iter().flatten())
            .map(|&f| entry(f))
            .collect();
        // Check each object once per program, even if many functions
        // require the same reading of its unit.
        let data = prog
            .globals
            .iter()
            .enumerate()
            .filter_map(|(g, glob)| {
                let u = *prog.global_unit.get(g)?;
                let &k = p.read.get(&u)?;
                let o = &explored[u as usize].others[k];
                (glob.defined && (o.all || o.changed.contains(&glob.name))).then_some(g)
            })
            .collect();
        let assemble = assemble.clone();
        readings.push(Reading {
            prog: Rc::new(move || assemble(&key)),
            what: what.join("; "),
            funcs,
            callers,
            data,
            changed,
        });
    }
    not_sure.extend(dropped);
    (readings, not_sure)
}

#[cfg(test)]
mod tests {
    use crate::c::target::Compiler;
    use crate::c::{Options, parse_text};

    fn gcc() -> Options {
        let mut o = Options::default();
        o.target.compiler = Compiler::Gcc(16, 1, 0);
        o
    }

    /// The functions verified under each other reading, by name.
    fn verified(src: &str, o: &Options) -> Vec<Vec<String>> {
        let p = parse_text("t.c", src, o).expect("read");
        (p.readings.iter())
            .map(|r| {
                let mut v: Vec<String> = r.funcs.iter().map(|f| f.0.to_string()).collect();
                v.sort();
                v
            })
            .collect()
    }

    /// The callers verified again under each other reading where a function they may
    /// follow is not proved under every reading.
    fn callers(src: &str, o: &Options) -> Vec<Vec<String>> {
        let p = parse_text("t.c", src, o).expect("read");
        (p.readings.iter())
            .map(|r| {
                let mut v: Vec<String> = r.callers.iter().map(|c| c.name.to_string()).collect();
                v.sort();
                v
            })
            .collect()
    }

    fn not_sure(src: &str, o: &Options) -> Vec<String> {
        let p = parse_text("t.c", src, o).expect("read");
        (p.not_sure.iter())
            .map(|(f, why)| format!("{}: {why}", p.funcs[*f as usize].name))
            .collect()
    }

    #[test]
    fn caller_readings_compare_exactly_as_joined() {
        let texts: &[&[&str]] = &[
            &[],
            &[""],
            &["a", "b", "c"],
            &["a\nb", "c"],
            &["a", "b\nc"],
            &["b", "a", "c"],
            &["a", "", "c"],
            &["a\n", "c"],
            &["a", "c"],
            &["a", "cc"],
        ];
        for a in texts {
            for b in texts {
                // One function per part on the left, several declarations
                // in one function on the right.
                let left: Vec<_> = a.iter().map(|s| super::Text::new(vec![(*s).into()])).collect();
                let right = (!b.is_empty()).then(|| super::Text::new(b.iter().map(|s| (*s).into()).collect()));
                assert_eq!(
                    super::same_reading(&left.iter().collect::<Vec<_>>(), &right.iter().collect::<Vec<_>>()),
                    a.join("\n") == b.join("\n"),
                    "{a:?} vs {b:?}"
                );
            }
        }
    }

    /// A function whose source does not depend on a query is verified once; one that does is
    /// verified again under the other answer, and so is its caller where the function is
    /// not proved under both (its verification may follow its code), but not an unrelated
    /// function, even one that names the same type.
    #[test]
    fn only_the_functions_a_query_changes_are_read_again() {
        let src = "typedef int T;\n\
                   static T k(T x) {\n#if __has_builtin(__builtin_x)\n  return x;\n#else\n  return -x;\n#endif\n}\n\
                   T caller(T x) { return k(x) + 1; }\n\
                   T other(T x) { return x * 2; }\n";
        assert_eq!(verified(src, &gcc()), vec![vec!["k".to_string()]]);
        assert_eq!(callers(src, &gcc()), vec![vec!["caller".to_string()]]);
        // Whatever the compiler, identified or not.
        assert_eq!(verified(src, &Options::default()), vec![vec!["k".to_string()]]);
        // A prototype that differs: its callers read otherwise.
        let src = "#if __has_attribute(x)\nint k(int);\n#else\nint k(long);\n#endif\n\
                   int caller(int x) { return k(x) + 1; }\nint other(int x) { return x; }\n";
        assert_eq!(verified(src, &gcc()), vec![vec!["caller".to_string()]]);
        // Branches that read alike: nothing is read again.
        let same = "int f(int x) {\n#if __has_builtin(__builtin_x)\n  return x;\n#else\n  return x;\n#endif\n}\n";
        assert!(verified(same, &gcc()).is_empty());
    }

    /// The usual guard (`#ifndef __has_builtin` / `#define __has_builtin(x) 0`): the guard
    /// is not_sure too, and the source is read under the fallback, the compiler's 0 and its
    /// nonzero answer: two readings that differ, one verification more.
    #[test]
    fn guarded_queries() {
        let src = "#ifndef __has_builtin\n#define __has_builtin(x) (0)\n#endif\n\
                   int f(int x) {\n#if __has_builtin(__builtin_popcount)\n  return __builtin_popcount(x);\n#else\n  return x & 1;\n#endif\n}\n\
                   int g(int x) { return x; }\n";
        assert_eq!(verified(src, &gcc()), vec![vec!["f".to_string()]]);
    }

    /// A declaration that differs (a type, a prototype) is read again with every function
    /// that names it.
    #[test]
    fn declarations_that_differ() {
        let src = "#if __has_attribute(packed)\ntypedef short T;\n#else\ntypedef int T;\n#endif\n\
                   T f(T x) { return x; }\nint g(int x) { return x; }\n";
        assert_eq!(verified(src, &gcc()), vec![vec!["f".to_string()]]);
        // A group skipped here at file scope that would declare a name a function uses.
        let src = "#if __has_builtin(__builtin_y)\nstatic int helper(int x) { return x; }\n#endif\n\
                   int helper2(int x) { return x; }\nint f(int x) { return helper2(x); }\n";
        let r = verified(src, &gcc());
        assert!(r.iter().all(|v| !v.contains(&"f".to_string())), "{r:?}");
    }

    /// `#pragma GCC optimize` that names the stack protector reaches the functions declared
    /// after it, up to the `pop_options` or `reset_options` that ends it, and no other; one
    /// that may or may not be read is another reading of every function after it.
    #[test]
    fn optimize_pragmas_that_name_the_stack_protector() {
        let asked = |src: &str| {
            let p = parse_text("t.c", src, &gcc()).expect("read");
            let mut v: Vec<(String, Option<bool>)> = (p.optimize_ssp.iter())
                .map(|(n, a)| {
                    assert_eq!(a.len(), 1, "{n}: one unit");
                    (n.to_string(), a[0].1)
                })
                .collect();
            v.sort();
            v
        };
        let f = |n: &str| format!("int {n}(int x) {{ return x; }}\n");
        let (off, on) = (
            "#pragma GCC optimize(\"no-stack-protector\")\n",
            "#pragma GCC optimize(\"-fstack-protector-strong\")\n",
        );
        let (push, pop, reset) = (
            "#pragma GCC push_options\n",
            "#pragma GCC pop_options\n",
            "#pragma GCC reset_options\n",
        );
        let is = |n: &str, a: Option<bool>| (n.to_string(), a);
        // Before the pragma, after its end, and in a unit without it: nothing.
        assert_eq!(
            asked(&(f("a") + push + pop + &f("b") + "#pragma GCC optimize(\"O2\")\n" + &f("c"))),
            vec![]
        );
        assert_eq!(
            asked(&(f("a") + off + &f("b") + reset + &f("c"))),
            vec![is("b", Some(false))]
        );
        // Nested, and back; a level leaves what is in force; `_Pragma` is the directive.
        let src = f("a")
            + push
            + off
            + &f("b")
            + push
            + on
            + &f("c")
            + pop
            + "#pragma GCC optimize(3)\n"
            + &f("d")
            + pop
            + &f("e")
            + "_Pragma(\"GCC optimize(\\\"no-stack-protector\\\")\")\n"
            + &f("g");
        assert_eq!(
            asked(&src),
            vec![
                is("b", Some(false)),
                is("c", Some(true)),
                is("d", Some(false)),
                is("g", Some(false))
            ]
        );
        // A declaration under the pragma, at file scope or in a block, is enough; one under
        // another pragma that asks otherwise leaves the function's protector unknown.
        let src = String::new()
            + "int a(int);\n"
            + push
            + off
            + "int b(int);\nint c(int);\n"
            + "int d(int x) { int e(int); return e(x); }\n"
            + pop
            + push
            + on
            + "int c(int);\n"
            + pop
            + &f("a")
            + &f("b")
            + &f("c")
            + &f("e");
        assert_eq!(
            asked(&src),
            vec![
                is("b", Some(false)),
                is("c", None),
                is("d", Some(false)),
                is("e", Some(false))
            ]
        );
        // Forms not read, a `pop_options` with nothing saved after one, an attribute that
        // asks otherwise: unknown.
        for form in [
            "(\"no-stack-protector\", X)",
            "(\"stack-check\")",
            "(\"no-stack-protector\"",
            "()",
        ] {
            let src = format!("#pragma GCC optimize{form}\n{}", f("a"));
            assert_eq!(asked(&src), vec![is("a", None)], "{form}");
        }
        // (The option named last is the one in force.)
        for (form, last) in [
            ("(\"stack-protector-all,no-stack-protector\")", false),
            ("(\"no-stack-protector\", \"O1\", \"stack-protector\")", true),
            ("\"-fno-stack-protector\"", false),
        ] {
            let src = format!("#pragma GCC optimize{form}\n{}", f("a"));
            assert_eq!(asked(&src), vec![is("a", Some(last))], "{form}");
        }
        assert_eq!(asked(&(String::new() + off + pop + &f("a"))), vec![is("a", None)]);
        assert_eq!(asked(&(String::new() + pop + &f("a"))), vec![]);
        let src = String::new() + off + "__attribute__((optimize(\"stack-protector-all\"))) " + &f("a");
        assert_eq!(asked(&src), vec![is("a", None)]);
        // Under an `#if` only the compiler decides: every function after it is read both
        // ways, the ones before it once.
        let src = f("a") + "#if __has_builtin(__builtin_y)\n" + off + "#endif\n" + &f("b") + &f("c");
        assert_eq!(verified(&src, &gcc()), vec![vec!["b".to_string(), "c".to_string()]]);
        // (And `push_options` under one, with the pragma after it: the `pop_options` that
        // follows ends the pragma in one reading only.)
        let src =
            f("a") + "#if __has_builtin(__builtin_y)\n" + push + "#endif\n" + &f("b") + off + &f("c") + pop + &f("d");
        assert_eq!(verified(&src, &gcc()), vec![vec!["d".to_string()]]);
        // (With no pragma that names the protector, what is pushed and popped is nothing
        // cverif reads: one reading.)
        let src = f("a") + "#if __has_builtin(__builtin_y)\n" + push + "#endif\n" + &f("b") + pop + &f("d");
        assert_eq!(verified(&src, &gcc()), Vec::<Vec<String>>::new());
    }

    /// A function whose source depends on more answers than cverif reads it under is not
    /// verified: UNSUPPORTED, naming them.
    #[test]
    fn combination_bounds() {
        let mut src = String::from("int f(int x) {\n");
        for k in 0..7 {
            src.push_str(&format!("#if __has_builtin(__b{k})\n  x += {};\n#endif\n", k + 1));
        }
        src.push_str("  return x;\n}\nint g(int x) { return x; }\n");
        let n = not_sure(&src, &gcc());
        assert_eq!(n.len(), 1, "{n:?}");
        assert!(n[0].starts_with("f: ") && n[0].contains("7 not_sure answers"), "{n:?}");
        // Five answers: 32 readings that differ, more than are verified.
        let mut src = String::from("int f(int x) {\n");
        for k in 0..5 {
            src.push_str(&format!("#if __has_builtin(__b{k})\n  x += {};\n#endif\n", 1 << k));
        }
        src.push_str("  return x;\n}\n");
        let n = not_sure(&src, &gcc());
        assert!(n.len() == 1 && n[0].contains("32 ways"), "{n:?}");
        // Four: 16, verified.
        let mut src = String::from("int f(int x) {\n");
        for k in 0..4 {
            src.push_str(&format!("#if __has_builtin(__b{k})\n  x += {};\n#endif\n", 1 << k));
        }
        src.push_str("  return x;\n}\n");
        assert!(not_sure(&src, &gcc()).is_empty());
        assert_eq!(verified(&src, &gcc()).len(), 15);
    }

    /// A reading that stops at `#error` is one no compiler made: not verified.  Where the
    /// first reading is one, another is read first.
    #[test]
    fn readings_that_stop_at_error() {
        let src = "#if !__has_builtin(__builtin_x)\n#error needs it\n#endif\nint f(int x) {\n\
                   #if __has_builtin(__builtin_x)\n  return x;\n#else\n  return -x;\n#endif\n}\n";
        assert!(verified(src, &gcc()).is_empty());
        assert!(not_sure(src, &gcc()).is_empty());
    }

    /// An `#if` that depends on a predefined macro only the compiler knows the value of
    /// (`__ARM_FEATURE_LDREX`, whose value clang's releases disagree on) is read both ways,
    /// as is one that compares a query's value.
    #[test]
    fn values_only_the_compiler_knows() {
        let mut o = gcc();
        o.target.arch = Some("v7E-M".into());
        let src = "int f(int x) {\n#if __ARM_FEATURE_LDREX & 4\n  return x;\n#else\n  return -x;\n#endif\n}\n";
        assert_eq!(verified(src, &o), vec![vec!["f".to_string()]]);
        let src = "int f(int x) {\n#if __has_c_attribute(fallthrough) >= 201910L\n  return x;\n#else\n  return -x;\n#endif\n}\n";
        assert_eq!(verified(src, &o), vec![vec!["f".to_string()]]);
        // What the build attributes say of the core is known.
        let src = "int f(int x) {\n#if __ARM_ARCH == 7 && defined(__ARM_ARCH_7EM__)\n  return x;\n#else\n  return -x;\n#endif\n}\n";
        assert!(verified(src, &o).is_empty());
    }
}
