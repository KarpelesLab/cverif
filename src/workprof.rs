//! Where a function's work units go (`CVERIF_WORKPROF`): a measurement aid.
//!
//! The work limit counts terms built and solver propagations (see `Ctx::work`).  With the
//! variable set, the work done between two marks is attributed to the innermost open scope
//! (the stack of scope labels is the key), and the table is printed on stderr at the end of
//! each function.  Nothing here changes what is computed; with the variable unset every call
//! returns at once.
//!
//! Scopes: the phases (`induction`, `joins`), C expression evaluation (`c-eval`), machine
//! instructions (`thumb-exec`), memory reads (`read@` the caller) and solver questions (`q@`
//! the caller, with the answer).  Also printed: the number of new terms by scope and kind of
//! node, each question that took more than a million propagations (`CVERIF_WORKPROF_BIG`: another
//! number) (with its assumptions under
//! `CVERIF_WORKPROF_FACTS`, its goal in full under `CVERIF_WORKPROF_FULL`, as a list of shared
//! nodes under `CVERIF_WORKPROF_DAG`), each read that built more than 200 terms, and under
//! `CVERIF_WORKPROF_BT` (a build with debug information) where terms are made, sampled.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::OnceLock;

pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CVERIF_WORKPROF").is_some())
}

/// Propagations above which a question is printed (`CVERIF_WORKPROF_BIG`, default a million).
pub fn big_query() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("CVERIF_WORKPROF_BIG")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1_000_000)
    })
}

#[derive(Default)]
struct Prof {
    stack: Vec<String>,
    last: (u64, u64),
    /// Per scope path: (times entered, terms, propagations).
    tab: BTreeMap<String, (u64, u64, u64)>,
    /// New terms by kind of node.
    kinds: BTreeMap<String, u64>,
    made: u64,
    /// Sampled creation sites (`CVERIF_WORKPROF_BT`).
    sites: BTreeMap<String, u64>,
}

/// A term was created (counted by kind).
pub fn new_term(n: &crate::term::Node) {
    let name = format!("{n:?}");
    let kind = name.split(['(', ' ']).next().unwrap_or("?").to_string();
    let sample = P.with(|p| {
        let mut p = p.borrow_mut();
        let top = p
            .stack
            .last()
            .map(|l| l.split('@').next().unwrap_or("").to_string())
            .unwrap_or_default();
        *p.kinds.entry(format!("{top}/{kind}")).or_default() += 1;
        p.made += 1;
        p.made % 16 == 0
    });
    if sample && std::env::var_os("CVERIF_WORKPROF_BT").is_some() {
        // Where terms are made: the first frames outside the term module.
        let bt = std::backtrace::Backtrace::force_capture().to_string();
        let frames: Vec<String> = bt
            .lines()
            .filter_map(|l| l.trim_start().strip_prefix("at "))
            .filter(|l| l.contains("/src/") && !l.contains("/rustlib/") && !l.contains("/library/"))
            .map(|l| {
                let f = l.rsplit("/src/").next().unwrap_or(l);
                f.rsplit_once(':').map_or(f, |x| x.0).to_string()
            })
            .filter(|f| !f.starts_with("term.rs") && !f.starts_with("workprof.rs"))
            .take(3)
            .collect();
        let key = format!("{kind} @ {}", frames.join(" < "));
        P.with(|p| *p.borrow_mut().sites.entry(key).or_default() += 16);
    }
}

thread_local! {
    static P: RefCell<Prof> = RefCell::new(Prof::default());
    /// The profiles (and notes) of the functions whose verification is under way on this
    /// thread, outermost first: a function may verify another (a callee) before it is done.
    static SAVED: RefCell<Vec<(Prof, Vec<String>)>> = const { RefCell::new(Vec::new()) };
}

/// The profile of the function being verified, set aside while that of another is taken.
pub struct Scope(());

/// Start the profile of a function, or of a run with a context of its own (`None` when
/// profiling is off): what the function whose verification is under way has gathered is set
/// aside, and comes back, labels and marks included, when the returned value is dropped
/// (after `dump`, or with what the run gathered thrown away).  Without this, a callee
/// verified in the same thread would print and reset the caller's profile, and a run with
/// counters of its own (what a routine keeps, `code_keeps`) would move the marks: the
/// caller's remaining work would lose its labels or be counted twice.
pub fn begin() -> Option<Scope> {
    if !enabled() {
        return None;
    }
    let prof = P.with(|p| std::mem::take(&mut *p.borrow_mut()));
    let notes = NOTES.with(|n| std::mem::take(&mut *n.borrow_mut()));
    SAVED.with(|s| s.borrow_mut().push((prof, notes)));
    Some(Scope(()))
}

impl Drop for Scope {
    fn drop(&mut self) {
        if let Some((prof, notes)) = SAVED.with(|s| s.borrow_mut().pop()) {
            P.with(|p| *p.borrow_mut() = prof);
            NOTES.with(|n| *n.borrow_mut() = notes);
        }
    }
}

fn charge(p: &mut Prof, terms: u64, props: u64) {
    let dt = terms.saturating_sub(p.last.0);
    let dp = props.saturating_sub(p.last.1);
    p.last = (terms, props);
    if dt == 0 && dp == 0 {
        return;
    }
    let key = if p.stack.is_empty() {
        "-".to_string()
    } else {
        p.stack.join(" > ")
    };
    let e = p.tab.entry(key).or_default();
    e.1 += dt;
    e.2 += dp;
}

/// Open a scope: what was done since the last mark goes to the enclosing one.
pub fn enter(label: impl FnOnce() -> String, terms: u64, props: u64) {
    P.with(|p| {
        let mut p = p.borrow_mut();
        charge(&mut p, terms, props);
        let l = label();
        p.stack.push(l);
    })
}

/// Open a scope unless the innermost one has the same label (a recursive call): whether
/// it was opened (and is to be closed).
pub fn enter_unique(label: &str, terms: u64, props: u64) -> bool {
    let same = P.with(|p| p.borrow().stack.last().is_some_and(|l| l == label));
    if same {
        return false;
    }
    enter(|| label.to_string(), terms, props);
    true
}

/// What was done since the last mark goes to the innermost scope, and counting goes on from
/// `(terms, props)` (the prover was swapped for another, whose counters start elsewhere).
pub fn rebase(before: (u64, u64), after: (u64, u64)) {
    P.with(|p| {
        let mut p = p.borrow_mut();
        charge(&mut p, before.0, before.1);
        p.last = after;
    })
}

/// Close the innermost scope.
pub fn exit(terms: u64, props: u64) {
    exit_as("", terms, props)
}

/// Close the innermost scope, with `suffix` added to its label (an outcome known only now).
pub fn exit_as(suffix: &str, terms: u64, props: u64) {
    P.with(|p| {
        let mut p = p.borrow_mut();
        if let Some(l) = p.stack.last_mut() {
            l.push_str(suffix);
        }
        charge(&mut p, terms, props);
        let key = p.stack.join(" > ");
        p.tab.entry(key).or_default().0 += 1;
        p.stack.pop();
    })
}

/// Print the table for the function just verified and start afresh.
pub fn dump(name: &str, terms: u64, props: u64) {
    P.with(|p| {
        let mut p = p.borrow_mut();
        charge(&mut p, terms, props);
        let mut rows: Vec<(&String, &(u64, u64, u64))> = p.tab.iter().collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.1.1 + r.1.2 / 1000));
        let total = terms + props / 1000;
        let mut s = format!(
            "workprof {name}: work {total} (terms {terms}, props/1000 {})\n",
            props / 1000
        );
        // Leaves aggregated, then the full paths.
        let mut leaf: BTreeMap<&str, (u64, u64, u64)> = BTreeMap::new();
        for (k, v) in &rows {
            let l = k.rsplit(" > ").next().unwrap_or(k);
            let e = leaf.entry(l).or_default();
            e.0 += v.0;
            e.1 += v.1;
            e.2 += v.2;
        }
        let mut leaves: Vec<_> = leaf.into_iter().collect();
        leaves.sort_by_key(|r| std::cmp::Reverse(r.1.1 + r.1.2 / 1000));
        for (k, v) in leaves.iter().take(40) {
            s += &format!(
                "  leaf {:>9} work {:>9} terms {:>9} kprops {:>7} n  {k}\n",
                v.1 + v.2 / 1000,
                v.1,
                v.2 / 1000,
                v.0
            );
        }
        for (k, v) in rows.iter().take(60) {
            s += &format!(
                "  path {:>9} work {:>9} terms {:>9} kprops {:>7} n  {k}\n",
                v.1 + v.2 / 1000,
                v.1,
                v.2 / 1000,
                v.0
            );
        }
        let mut kinds: Vec<_> = p.kinds.iter().collect();
        kinds.sort_by_key(|k| std::cmp::Reverse(*k.1));
        s += "  kinds";
        for (k, n) in kinds {
            s += &format!(" {k}:{n}");
        }
        s += "\n";
        let mut sites: Vec<_> = p.sites.iter().collect();
        sites.sort_by_key(|k| std::cmp::Reverse(*k.1));
        for (k, n) in sites.iter().take(40) {
            s += &format!("  site {n:>7} {k}\n");
        }
        eprint!("{s}");
        *p = Prof::default();
    })
}

/// The term as a list of shared nodes, leaves first (for reading big terms).
pub fn dag(tm: &crate::term::Terms, root: crate::term::T) -> String {
    use crate::term::Node;
    let mut order = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![(root, false)];
    while let Some((t, done)) = stack.pop() {
        if done {
            order.push(t);
            continue;
        }
        if !seen.insert(t) {
            continue;
        }
        stack.push((t, true));
        for k in crate::bv::Prover::children_of(tm.node(t)) {
            stack.push((k, false));
        }
    }
    let mut s = String::new();
    for t in order {
        let w = tm.width(t);
        let line = match tm.node(t) {
            Node::Const(v) => format!("{v:#x}"),
            Node::Sym(id) => tm.sym_name(*id).to_string(),
            Node::Sum(ts, k) => {
                let mut p: Vec<String> = ts.iter().map(|(x, c)| format!("{c:#x}*t{x}")).collect();
                p.push(format!("{k:#x}"));
                p.join(" + ")
            }
            Node::Load(m, a) => format!("mem{m}[t{a}]"),
            Node::Extract(a, lo) => format!("t{a}[{lo}+:{w}]"),
            n => {
                let kids: Vec<String> = crate::bv::Prover::children_of(n)
                    .iter()
                    .map(|k| format!("t{k}"))
                    .collect();
                let name = format!("{n:?}");
                let op = name.split('(').next().unwrap_or("?").to_string();
                format!("{op}({})", kids.join(", "))
            }
        };
        s += &format!("  t{t}:{w} = {line}\n");
    }
    s
}

thread_local! {
    static NOTES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// A note on how a stage went (printed with the function's `workphases` line).
pub fn note(s: impl FnOnce() -> String) {
    if enabled() {
        NOTES.with(|n| n.borrow_mut().push(s()));
    }
}

/// The notes since the last call.
pub fn take_notes() -> Vec<String> {
    NOTES.with(|n| std::mem::take(&mut *n.borrow_mut()))
}
