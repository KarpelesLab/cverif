//! Readable views of cverif's symbolic representation.
//!
//! * [`Dag`]: a compact owned copy of some terms of a [`Terms`] store (which lives only while
//!   one function is being verified), with the value of every node under a counterexample.
//! * [`Printer`]: C-like rendering of such terms, with shared sub-terms bound once, elision
//!   under a size budget, and a structural [`Printer::diff`] of two terms.
//! * [`report`]: explanations of failed or undecided proof obligations and per-path summaries.
//! * [`binary`]: disassembly listings and symbolic summaries of machine code on its own.

pub mod binary;
pub mod report;

use crate::c::ast::{Program, Type};
use crate::image::{Image, SymKind};
use crate::term::{Env, Node, T, Terms, mask, sext64};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

pub use report::{Decision, Explanation, FuncDetail, PathDump, Side, SideDump};

/// Name of the symbol standing for a sub-term that was not captured.
const ELIDED: &str = "\u{2026}";

/// Memory snapshots from this number on hold bytes nothing has written.
const UNINIT: u32 = 0x8000_0000;

/// An owned term graph: every node refers to nodes before it.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Dag {
    pub nodes: Vec<(Node, u8)>,
    /// Symbol names as the verifier knows them (`r0`, `&table#g3`, `ret0:ext1`, ...).
    pub syms: Vec<String>,
    /// Value of each node under the counterexample, when there is one.
    pub vals: Vec<Option<u64>>,
    /// Display names for symbols: parameter names for argument registers, string literals.
    pub alias: BTreeMap<String, String>,
    /// Names of the external calls made on the path: snapshot `k + 1` is memory after call `k`.
    pub calls: Vec<String>,
}

/// Copies terms of one store into a [`Dag`]; terms imported twice share their nodes.
pub struct Importer<'a> {
    tm: &'a Terms,
    env: Option<&'a Env>,
    map: HashMap<T, u32>,
    syms: HashMap<u32, u32>,
    memo: HashMap<T, u64>,
    /// Nodes beyond this many are replaced by a placeholder.
    pub limit: usize,
}

fn kids(n: &Node) -> Vec<T> {
    match n {
        Node::Const(_) | Node::Sym(_) => Vec::new(),
        Node::Sum(ts, _) => ts.iter().map(|t| t.0).collect(),
        Node::Not(a) | Node::Extract(a, _) | Node::ZExt(a) | Node::SExt(a) | Node::Load(_, a) | Node::Clz(a) => {
            vec![*a]
        }
        Node::Mul(a, b)
        | Node::UDiv(a, b)
        | Node::SDiv(a, b)
        | Node::And(a, b)
        | Node::Or(a, b)
        | Node::Xor(a, b)
        | Node::Shl(a, b)
        | Node::LShr(a, b)
        | Node::AShr(a, b)
        | Node::Eq(a, b)
        | Node::Ult(a, b)
        | Node::Slt(a, b)
        | Node::Concat(a, b) => vec![*a, *b],
        Node::Fp(op, a, b) => {
            if op.is_binary() {
                vec![*a, *b]
            } else {
                vec![*a]
            }
        }
        Node::Ite(c, a, b) | Node::Fma(c, a, b) => vec![*c, *a, *b],
    }
}

fn remap(n: &Node, f: &dyn Fn(T) -> T) -> Node {
    match n {
        Node::Const(v) => Node::Const(*v),
        Node::Sym(s) => Node::Sym(*s),
        Node::Sum(ts, k) => Node::Sum(ts.iter().map(|&(t, c)| (f(t), c)).collect(), *k),
        Node::Mul(a, b) => Node::Mul(f(*a), f(*b)),
        Node::UDiv(a, b) => Node::UDiv(f(*a), f(*b)),
        Node::SDiv(a, b) => Node::SDiv(f(*a), f(*b)),
        Node::And(a, b) => Node::And(f(*a), f(*b)),
        Node::Or(a, b) => Node::Or(f(*a), f(*b)),
        Node::Xor(a, b) => Node::Xor(f(*a), f(*b)),
        Node::Not(a) => Node::Not(f(*a)),
        Node::Shl(a, b) => Node::Shl(f(*a), f(*b)),
        Node::LShr(a, b) => Node::LShr(f(*a), f(*b)),
        Node::AShr(a, b) => Node::AShr(f(*a), f(*b)),
        Node::Eq(a, b) => Node::Eq(f(*a), f(*b)),
        Node::Ult(a, b) => Node::Ult(f(*a), f(*b)),
        Node::Slt(a, b) => Node::Slt(f(*a), f(*b)),
        Node::Ite(c, a, b) => Node::Ite(f(*c), f(*a), f(*b)),
        Node::Extract(a, lo) => Node::Extract(f(*a), *lo),
        Node::ZExt(a) => Node::ZExt(f(*a)),
        Node::SExt(a) => Node::SExt(f(*a)),
        Node::Concat(a, b) => Node::Concat(f(*a), f(*b)),
        Node::Load(m, a) => Node::Load(*m, f(*a)),
        Node::Clz(a) => Node::Clz(f(*a)),
        Node::Fp(op, a, b) => Node::Fp(*op, f(*a), f(*b)),
        Node::Fma(a, b, c) => Node::Fma(f(*a), f(*b), f(*c)),
    }
}

/// `Terms::eval` without deep recursion: operands are evaluated before what uses them.
fn eval_deep(tm: &Terms, t: T, env: &Env, memo: &mut HashMap<T, u64>) -> u64 {
    let mut stack = vec![t];
    while let Some(&x) = stack.last() {
        if memo.contains_key(&x) {
            stack.pop();
            continue;
        }
        let pending: Vec<T> = kids(tm.node(x)).into_iter().filter(|k| !memo.contains_key(k)).collect();
        if pending.is_empty() {
            tm.eval(x, env, memo);
            stack.pop();
        } else {
            stack.extend(pending);
        }
    }
    memo[&t]
}

impl<'a> Importer<'a> {
    pub fn new(tm: &'a Terms, env: Option<&'a Env>) -> Importer<'a> {
        Importer {
            tm,
            env,
            map: HashMap::new(),
            syms: HashMap::new(),
            memo: HashMap::new(),
            limit: 4000,
        }
    }
}

impl Dag {
    fn sym_id(&mut self, name: &str) -> u32 {
        match self.syms.iter().position(|s| s == name) {
            Some(i) => i as u32,
            None => {
                self.syms.push(name.to_string());
                self.syms.len() as u32 - 1
            }
        }
    }

    fn push(&mut self, node: Node, w: u8, val: Option<u64>) -> u32 {
        self.nodes.push((node, w));
        self.vals.push(val);
        self.nodes.len() as u32 - 1
    }

    /// Copy the term `t` (and what it is made of) into the graph.
    pub fn import(&mut self, imp: &mut Importer, t: T) -> u32 {
        let mut stack = vec![(t, false)];
        while let Some((x, expanded)) = stack.pop() {
            if imp.map.contains_key(&x) {
                continue;
            }
            let w = imp.tm.width(x);
            let node = imp.tm.node(x);
            let ks = kids(node);
            if !expanded && !ks.is_empty() {
                if self.nodes.len() + stack.len() >= imp.limit {
                    let val = imp.env.map(|e| eval_deep(imp.tm, x, e, &mut imp.memo));
                    let s = self.sym_id(ELIDED);
                    let id = self.push(Node::Sym(s), w, val);
                    imp.map.insert(x, id);
                    continue;
                }
                stack.push((x, true));
                stack.extend(ks.into_iter().rev().map(|k| (k, false)));
                continue;
            }
            // The operands have their values already: this does not recurse.
            let val = imp.env.map(|e| imp.tm.eval(x, e, &mut imp.memo));
            let owned = match node {
                Node::Sym(s) => {
                    let id = match imp.syms.get(s) {
                        Some(&id) => id,
                        None => {
                            let id = self.sym_id(imp.tm.sym_name(*s));
                            imp.syms.insert(*s, id);
                            id
                        }
                    };
                    Node::Sym(id)
                }
                // A child missing from the map was cut off by the limit while it was pending.
                n => remap(n, &|k| imp.map.get(&k).copied().unwrap_or(0)),
            };
            let id = self.push(owned, w, val);
            imp.map.insert(x, id);
        }
        imp.map[&t]
    }

    /// Copy several terms of a store; convenient for tests and one-off rendering.
    pub fn from_terms(tm: &Terms, roots: &[T], env: Option<&Env>) -> (Dag, Vec<u32>) {
        let mut dag = Dag::default();
        let mut imp = Importer::new(tm, env);
        imp.limit = usize::MAX;
        let ids = roots.iter().map(|&r| dag.import(&mut imp, r)).collect();
        (dag, ids)
    }

    pub fn width(&self, n: u32) -> u8 {
        self.nodes[n as usize].1
    }

    pub fn node(&self, n: u32) -> &Node {
        &self.nodes[n as usize].0
    }

    pub fn val(&self, n: u32) -> Option<u64> {
        self.vals.get(n as usize).copied().flatten()
    }

    fn as_const(&self, n: u32) -> Option<u64> {
        match self.node(n) {
            Node::Const(v) => Some(*v),
            _ => None,
        }
    }

    fn sym_name(&self, n: u32) -> Option<&str> {
        match self.node(n) {
            Node::Sym(s) => Some(&self.syms[*s as usize]),
            _ => None,
        }
    }

    /// The nodes `roots` are made of, in dependency order.
    pub fn reachable(&self, roots: &[u32]) -> Vec<u32> {
        let mut seen = vec![false; self.nodes.len()];
        let mut stack: Vec<u32> = roots.to_vec();
        while let Some(n) = stack.pop() {
            if std::mem::replace(&mut seen[n as usize], true) {
                continue;
            }
            stack.extend(kids(self.node(n)));
        }
        (0..self.nodes.len() as u32).filter(|&n| seen[n as usize]).collect()
    }

    /// The structured form of the nodes `roots` are made of: a JSON array of nodes, each with
    /// its `id` (what `args` and `terms[].node` of later nodes refer to), `op`, `width` and,
    /// under a counterexample, `value`.
    pub fn json(&self, roots: &[u32], names: &Names) -> String {
        let pr = Printer::new(self, names, &[], Style::default());
        let mut o = String::from("[");
        for (i, n) in self.reachable(roots).into_iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            let (node, w) = &self.nodes[n as usize];
            let (op, args): (&str, Vec<u32>) = match node {
                Node::Const(_) => ("const", vec![]),
                Node::Sym(_) => ("sym", vec![]),
                Node::Sum(..) => ("sum", vec![]),
                Node::Mul(..) => ("mul", kids(node)),
                Node::UDiv(..) => ("udiv", kids(node)),
                Node::SDiv(..) => ("sdiv", kids(node)),
                Node::And(..) => ("and", kids(node)),
                Node::Or(..) => ("or", kids(node)),
                Node::Xor(..) => ("xor", kids(node)),
                Node::Not(..) => ("not", kids(node)),
                Node::Shl(..) => ("shl", kids(node)),
                Node::LShr(..) => ("lshr", kids(node)),
                Node::AShr(..) => ("ashr", kids(node)),
                Node::Eq(..) => ("eq", kids(node)),
                Node::Ult(..) => ("ult", kids(node)),
                Node::Slt(..) => ("slt", kids(node)),
                Node::Ite(..) => ("ite", kids(node)),
                Node::Extract(..) => ("extract", kids(node)),
                Node::ZExt(..) => ("zext", kids(node)),
                Node::SExt(..) => ("sext", kids(node)),
                Node::Concat(..) => ("concat", kids(node)),
                Node::Load(..) => ("load", kids(node)),
                Node::Clz(..) => ("clz", kids(node)),
                Node::Fp(op, ..) => (op.name(), kids(node)),
                Node::Fma(..) => ("ffma", kids(node)),
            };
            let _ = write!(o, "{{\"id\":{n},\"op\":{},\"width\":{w}", json_str(op));
            match node {
                Node::Const(v) => {
                    let _ = write!(o, ",\"const\":\"{v:#x}\"");
                }
                Node::Sym(s) => {
                    let raw = &self.syms[*s as usize];
                    let _ = write!(
                        o,
                        ",\"name\":{},\"label\":{}",
                        json_str(raw),
                        json_str(&pr.sym_label(raw))
                    );
                }
                Node::Sum(ts, k) => {
                    o.push_str(",\"terms\":[");
                    for (j, (t, c)) in ts.iter().enumerate() {
                        let _ = write!(
                            o,
                            "{}{{\"coef\":\"{c:#x}\",\"node\":{t}}}",
                            if j > 0 { "," } else { "" }
                        );
                    }
                    let _ = write!(o, "],\"const\":\"{k:#x}\"");
                }
                Node::Extract(_, lo) => {
                    let _ = write!(o, ",\"low_bit\":{lo}");
                }
                Node::Load(m, _) => {
                    let _ = write!(o, ",\"snapshot\":{m}");
                }
                _ => {}
            }
            if !args.is_empty() {
                let list: Vec<String> = args.iter().map(|a| a.to_string()).collect();
                let _ = write!(o, ",\"args\":[{}]", list.join(","));
            }
            if let Some(v) = self.val(n) {
                let _ = write!(o, ",\"value\":\"{v:#x}\"");
            }
            o.push('}');
        }
        o.push(']');
        o
    }
}

/// A JSON string literal.
pub fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            '\r' => o.push_str("\\r"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The named objects and functions of the image, to render addresses.
#[derive(Clone, Debug, Default)]
pub struct Names {
    objs: Vec<Obj>,
}

#[derive(Clone, Debug)]
struct Obj {
    addr: u32,
    size: u32,
    name: String,
    /// Element size when the object is an array (0 otherwise).
    elem: u32,
    func: bool,
}

impl Names {
    pub fn new(image: &Image, prog: Option<&Program>) -> Names {
        let mut elems: HashMap<&str, u32> = HashMap::new();
        if let Some(p) = prog {
            for g in &p.globals {
                if let Type::Array(e, _) = p.ty(p.unqual(g.ty)) {
                    elems.insert(&g.name, p.size_of(*e).unwrap_or(0));
                }
            }
        }
        let mut n = Names::default();
        let mut syms: Vec<&crate::image::Symbol> = image
            .symbols
            .iter()
            .filter(|s| matches!(s.kind, SymKind::Func | SymKind::Object) && !s.name.starts_with('$'))
            .collect();
        syms.sort_by_key(|s| (s.addr, !s.global, s.name.clone()));
        for s in syms {
            if n.objs.last().is_some_and(|o| o.addr == s.addr) {
                continue;
            }
            // Function-local statics are `name.N` in the binary.
            let base = s.name.split('.').next().unwrap_or(&s.name);
            let func = s.kind == SymKind::Func;
            n.objs.push(Obj {
                addr: s.addr,
                size: s.size,
                name: s.name.clone(),
                elem: if func { 0 } else { elems.get(base).copied().unwrap_or(0) },
                func,
            });
        }
        // String literals have no symbol: name the bytes the source's literals were found at.
        if let Some(p) = prog {
            let env = crate::c::exec::CEnv::nested(p, image);
            for (bytes, addr) in p.strings.iter().zip(&env.str_addr) {
                if let Some(a) = *addr
                    && n.find(a).is_none()
                {
                    n.add(&report::string_label(bytes), a, bytes.len() as u32, 1, false);
                }
            }
        }
        n
    }

    /// Declare an object by hand (tests, images without symbols).
    pub fn add(&mut self, name: &str, addr: u32, size: u32, elem: u32, func: bool) {
        self.objs.push(Obj {
            addr,
            size,
            name: name.to_string(),
            elem,
            func,
        });
        self.objs.sort_by_key(|o| o.addr);
    }

    fn find(&self, addr: u32) -> Option<(&Obj, u32)> {
        let i = self.objs.partition_point(|o| o.addr <= addr);
        self.objs[..i].iter().rev().take(4).find_map(|o| {
            let off = addr - o.addr;
            (off < o.size || off == 0).then_some((o, off))
        })
    }

    /// `name` or `name+0x12` for an address inside a named object or function.
    pub fn locate(&self, addr: u32) -> Option<String> {
        let (o, off) = self.find(addr)?;
        Some(if off == 0 {
            o.name.clone()
        } else {
            format!("{}+{off:#x}", o.name)
        })
    }
}

/// Limits on what one rendering shows.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Style {
    /// Show everything: no elision.
    pub full: bool,
    /// Most nodes shown per rendered term.
    pub max_nodes: usize,
    /// Deepest nesting shown.
    pub max_depth: usize,
}

impl Default for Style {
    fn default() -> Style {
        Style {
            full: false,
            max_nodes: 160,
            max_depth: 12,
        }
    }
}

impl Style {
    pub fn full() -> Style {
        Style {
            full: true,
            max_nodes: usize::MAX,
            max_depth: usize::MAX,
        }
    }
}

/// How constants read best in a position.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sty {
    Num,
    Bits,
    Signed,
    Addr,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Atom,
    Unary,
    Mul,
    Add,
    Shift,
    Cmp,
    Bit,
    Logic,
    Cond,
}

const P_ATOM: u8 = 16;
const P_UNARY: u8 = 14;
const P_MUL: u8 = 13;
const P_ADD: u8 = 12;
const P_SHIFT: u8 = 11;
const P_REL: u8 = 10;
const P_EQ: u8 = 9;
const P_AND: u8 = 8;
const P_XOR: u8 = 7;
const P_OR: u8 = 6;
const P_LAND: u8 = 5;
const P_LOR: u8 = 4;
const P_COND: u8 = 3;

#[derive(Clone, Debug)]
enum Part {
    Lit(String),
    /// Sub-term, the lowest precedence it may have without parentheses, constant style.
    Kid(u32, u8, Sty),
}

#[derive(Clone, Debug)]
struct Shape {
    prec: u8,
    class: Class,
    /// The two operands may be exchanged.
    comm: bool,
    parts: Vec<Part>,
}

impl Shape {
    fn atom(s: impl Into<String>) -> Shape {
        Shape {
            prec: P_ATOM,
            class: Class::Atom,
            comm: false,
            parts: vec![Part::Lit(s.into())],
        }
    }

    fn of(prec: u8, class: Class, parts: Vec<Part>) -> Shape {
        Shape {
            prec,
            class,
            comm: false,
            parts,
        }
    }

    fn bin(prec: u8, class: Class, a: u32, op: &str, b: u32, sty: (Sty, Sty), assoc: bool) -> Shape {
        Shape {
            prec,
            class,
            comm: assoc,
            parts: vec![
                Part::Kid(a, prec, sty.0),
                Part::Lit(format!(" {op} ")),
                Part::Kid(b, if assoc { prec } else { prec + 1 }, sty.1),
            ],
        }
    }

    fn call(name: &str, args: &[(u32, Sty)]) -> Shape {
        let mut parts = vec![Part::Lit(format!("{name}("))];
        for (i, &(a, sty)) in args.iter().enumerate() {
            if i > 0 {
                parts.push(Part::Lit(", ".into()));
            }
            parts.push(Part::Kid(a, 0, sty));
        }
        parts.push(Part::Lit(")".into()));
        Shape::of(P_ATOM, Class::Atom, parts)
    }

    fn kids(&self) -> Vec<u32> {
        self.parts
            .iter()
            .filter_map(|p| match p {
                Part::Kid(k, _, _) => Some(*k),
                _ => None,
            })
            .collect()
    }
}

/// A place where the two terms of a [`Diff`] differ.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Hole {
    pub label: String,
    pub source: String,
    pub binary: String,
    /// Values of the two sides under the counterexample.
    pub source_val: Option<u64>,
    pub binary_val: Option<u64>,
    pub width: u8,
}

/// Two terms as their common skeleton and the places where they differ.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Diff {
    pub skeleton: String,
    pub holes: Vec<Hole>,
}

/// A sub-term used in several places, shown once under a name.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Let {
    pub name: String,
    pub text: String,
    pub node: u32,
    /// Value under the counterexample.
    pub value: Option<u64>,
    pub width: u8,
}

/// Renders terms of one [`Dag`]; sub-terms shared between the given roots get one name.
pub struct Printer<'a> {
    dag: &'a Dag,
    names: &'a Names,
    style: Style,
    shown: Vec<bool>,
    lets: HashMap<u32, usize>,
    order: Vec<u32>,
    /// Current nesting of the rendering, to bound the recursion whatever the style.
    depth: std::cell::Cell<usize>,
}

/// Deepest nesting ever rendered (even with `Style::full`): deeper sub-terms are elided.
const MAX_NESTING: usize = 400;

fn ty(signed: bool, w: u8) -> String {
    format!("{}{w}", if signed { 's' } else { 'u' })
}

fn num(v: u64) -> String {
    if v < 1024 { v.to_string() } else { format!("{v:#x}") }
}

/// A value of `w` bits for people: hexadecimal, with the signed reading when it is negative.
pub fn show_val(v: u64, w: u8) -> String {
    if w == 1 {
        return (if v == 1 { "true" } else { "false" }).to_string();
    }
    let s = sext64(v, w);
    if w > 1 && (-(1 << 20)..0).contains(&s) {
        format!("{v:#x} ({s})")
    } else if v < 10 {
        v.to_string()
    } else {
        format!("{v:#x} ({v})")
    }
}

impl<'a> Printer<'a> {
    pub fn new(dag: &'a Dag, names: &'a Names, roots: &[u32], style: Style) -> Printer<'a> {
        let n = dag.nodes.len();
        let mut p = Printer {
            dag,
            names,
            style,
            shown: vec![false; n],
            lets: HashMap::new(),
            order: Vec::new(),
            depth: std::cell::Cell::new(0),
        };
        // Tree size of every node, to tell what is worth a name.
        let mut size = vec![1u32; n];
        for i in 0..n {
            for k in kids(&dag.nodes[i].0) {
                size[i] = size[i].saturating_add(size[k as usize]);
            }
        }
        let mut refs = vec![0u32; n];
        for &r in roots {
            // Breadth first, so that what is left out is what is furthest from the root.
            let mut budget = style.max_nodes;
            let mut seen: HashMap<u32, ()> = HashMap::new();
            let mut queue = std::collections::VecDeque::from([(r, 0usize)]);
            seen.insert(r, ());
            while let Some((x, d)) = queue.pop_front() {
                if budget == 0 {
                    break;
                }
                budget -= 1;
                let first = !std::mem::replace(&mut p.shown[x as usize], true);
                if d >= style.max_depth {
                    continue;
                }
                for k in p.shape(x, Sty::Num).kids() {
                    if first {
                        refs[k as usize] += 1;
                    }
                    if seen.insert(k, ()).is_none() {
                        queue.push_back((k, d + 1));
                    }
                }
            }
        }
        for &r in roots {
            refs[r as usize] += 1;
        }
        for i in 0..n as u32 {
            let atom = matches!(dag.node(i), Node::Const(_) | Node::Sym(_));
            if p.shown[i as usize] && !atom && refs[i as usize] >= 2 && size[i as usize] >= 4 {
                p.lets.insert(i, p.order.len());
                p.order.push(i);
            }
        }
        p
    }

    /// The shared sub-terms, each defined from the ones before it.
    pub fn lets(&self) -> Vec<Let> {
        self.order
            .iter()
            .enumerate()
            .map(|(i, &n)| Let {
                name: format!("t{}", i + 1),
                text: self.body(n, Sty::Num),
                node: n,
                value: self.dag.val(n),
                width: self.dag.width(n),
            })
            .collect()
    }

    /// The memory cell of `size` bytes at address `addr`, as the target of a store.
    pub fn lvalue(&self, addr: u32, size: u8) -> String {
        if size == 0 || size > 8 {
            return format!("mem[{} .. +{size}]", self.addr(addr));
        }
        self.render(&self.load_shape(0, addr, size * 8))
    }

    /// Render a term (one of the roots given to [`Printer::new`], or anything else of the graph).
    pub fn expr(&self, n: u32) -> String {
        // A root that is shared is still shown in full where it is the whole expression.
        if self.lets.contains_key(&n) {
            return self.kid(n, 0, Sty::Num, None);
        }
        self.body(n, Sty::Num)
    }

    /// Render a term that is an address.
    pub fn addr(&self, n: u32) -> String {
        self.kid(n, 0, Sty::Addr, None)
    }

    fn body(&self, n: u32, sty: Sty) -> String {
        let s = self.shape(n, sty);
        self.render(&s)
    }

    fn render(&self, s: &Shape) -> String {
        let mut o = String::new();
        for part in &s.parts {
            match part {
                Part::Lit(l) => o.push_str(l),
                Part::Kid(k, min, sty) => o.push_str(&self.kid(*k, *min, *sty, Some(s))),
            }
        }
        o
    }

    fn is_atom(&self, n: u32) -> bool {
        matches!(self.dag.node(n), Node::Const(_) | Node::Sym(_))
    }

    fn kid(&self, n: u32, min: u8, sty: Sty, parent: Option<&Shape>) -> String {
        if let Some(i) = self.lets.get(&n) {
            return format!("t{}", i + 1);
        }
        if (!self.shown[n as usize] && !self.is_atom(n)) || self.depth.get() >= MAX_NESTING {
            return ELIDED.to_string();
        }
        let s = self.shape(n, sty);
        self.depth.set(self.depth.get() + 1);
        let body = self.render(&s);
        self.depth.set(self.depth.get() - 1);
        if needs_parens(&s, min, parent) {
            format!("({body})")
        } else {
            body
        }
    }

    fn label(&self, n: u32) -> Option<String> {
        self.dag.sym_name(n).map(|s| self.sym_label(s))
    }

    /// The display name of a symbol.
    pub fn sym_label(&self, raw: &str) -> String {
        if let Some(a) = self.dag.alias.get(raw) {
            return a.clone();
        }
        let call = |rest: &str, sep: char| -> Option<(u32, String)> {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            let tail = rest[digits.len()..].strip_prefix(sep)?;
            Some((digits.parse::<u32>().ok()?.saturating_add(1), tail.to_string()))
        };
        match raw {
            "SP0" => return "sp0".into(),
            "LR0" => return "lr0".into(),
            "RET0" => return "&result".into(),
            _ => {}
        }
        if let Some(rest) = raw.strip_prefix('&') {
            // `&name#g3`, `&func.local#2@1`, `&tmp.what#4`, `&func.<va>@1`
            let (name, act) = match rest.rsplit_once('@') {
                Some((n, a)) if a.chars().all(|c| c.is_ascii_digit()) => (n, a),
                _ => (rest, "1"),
            };
            let global = name.contains("#g") || name.contains("#f") || name.contains("#u");
            let name = name.split('#').next().unwrap_or(name);
            let name = match name.split_once('.') {
                Some((f, l)) if !global && f != "tmp" => l,
                _ => name,
            };
            return if act == "1" {
                format!("&{name}")
            } else {
                format!("&{name}@{act}")
            };
        }
        if let Some((k, name)) = raw.strip_prefix("ret").and_then(|r| call(r, ':')) {
            return format!("ret({name} #{k})");
        }
        if let Some((k, what)) = raw.strip_prefix("esc").and_then(|r| call(r, ':')) {
            let what = self.sym_label(&what);
            return format!("after_call{k}({})", what.trim_start_matches('&'));
        }
        if let Some((k, what)) = raw.strip_prefix("clob").and_then(|r| call(r, '.')) {
            return format!("clobbered{k}.{what}");
        }
        if let Some((k, _)) = raw.strip_prefix("vol").and_then(|r| call(r, '.')) {
            return format!("volatile_read{k}");
        }
        if let Some(off) = raw.strip_prefix("stk")
            && off.chars().all(|c| c.is_ascii_digit())
        {
            return format!("stack_arg[{off}]");
        }
        raw.to_string()
    }

    fn snapshot(&self, m: u32) -> String {
        if m == 0 {
            return String::new();
        }
        match self.dag.calls.get(m as usize - 1) {
            Some(name) => format!("{{after call #{m} to {name}}}"),
            None => format!("{{after call #{m}}}"),
        }
    }

    /// `&name`, `name + 4` or a function's name for a constant that is an address.
    fn addr_const(&self, v: u64, sty: Sty) -> Option<(String, u8)> {
        let v = u32::try_from(v).ok()?;
        if sty != Sty::Addr && v < 0x100 {
            return None;
        }
        let (o, off) = self
            .names
            .find(v & !1)
            .filter(|(o, _)| o.func)
            .or_else(|| self.names.find(v).filter(|(o, _)| !o.func))?;
        if o.func {
            return (off == 0).then(|| (o.name.clone(), P_ATOM));
        }
        let base = if o.elem > 0 {
            o.name.clone()
        } else {
            format!("&{}", o.name)
        };
        Some(if off == 0 {
            (base, if o.elem > 0 { P_ATOM } else { P_UNARY })
        } else {
            (format!("{base} + {off}"), P_ADD)
        })
    }

    fn konst(&self, v: u64, w: u8, sty: Sty) -> Shape {
        if w == 1 {
            return Shape::atom(if v == 1 { "true" } else { "false" });
        }
        if w == 32
            && sty != Sty::Bits
            && let Some((s, prec)) = self.addr_const(v, sty)
        {
            let class = match prec {
                P_ADD => Class::Add,
                P_UNARY => Class::Unary,
                _ => Class::Atom,
            };
            return Shape::of(prec, class, vec![Part::Lit(s)]);
        }
        let s = sext64(v, w);
        match sty {
            Sty::Bits => Shape::atom(if v < 10 { v.to_string() } else { format!("{v:#x}") }),
            Sty::Signed if (-0x100000..0).contains(&s) => {
                Shape::of(P_UNARY, Class::Unary, vec![Part::Lit(format!("-{}", -s))])
            }
            _ => Shape::atom(num(v)),
        }
    }

    /// A sum of `coefficient * term` plus a constant.
    fn sum_shape(&self, terms: &[(u32, u64)], k: u64, w: u8, sty: Sty) -> Shape {
        let m = mask(w);
        let limit = if self.style.full { usize::MAX } else { 24 };
        // `a - (a / k) * k` is how remainders are represented.
        let mut items: Vec<(Vec<Part>, bool)> = Vec::new(); // (parts, negative)
        let mut used = vec![false; terms.len()];
        for (i, &(q, c)) in terms.iter().enumerate() {
            let (a, d, signed) = match self.dag.node(q) {
                Node::UDiv(a, d) => (*a, *d, false),
                Node::SDiv(a, d) => (*a, *d, true),
                _ => continue,
            };
            let Some(dv) = self.dag.as_const(d) else { continue };
            if c != dv.wrapping_neg() & m {
                continue;
            }
            if let Some(j) = terms.iter().position(|&(x, cx)| x == a && cx == 1)
                && !used[j]
            {
                used[i] = true;
                used[j] = true;
                items.push((
                    vec![
                        Part::Kid(a, P_MUL, Sty::Num),
                        Part::Lit(if signed { " %s ".into() } else { " % ".into() }),
                        Part::Kid(d, P_MUL + 1, if signed { Sty::Signed } else { Sty::Num }),
                    ],
                    false,
                ));
            }
        }
        let mut base: Option<(String, u8)> = None;
        let mut k = k & m;
        // A symbolic base address comes first.
        let mut lead: Option<usize> = None;
        for (i, &(x, c)) in terms.iter().enumerate() {
            if c == 1 && !used[i] && self.label(x).is_some_and(|l| l.starts_with(['&', '"']) || l == "sp0") {
                lead = Some(i);
                break;
            }
        }
        if let Some(i) = lead {
            used[i] = true;
            items.insert(0, (vec![Part::Kid(terms[i].0, P_ADD, Sty::Addr)], false));
        } else if w == 32
            && let Some(b) = self.addr_const(k, sty)
        {
            base = Some(b);
            k = 0;
        }
        let mut more = 0usize;
        for (i, &(x, c)) in terms.iter().enumerate() {
            if used[i] {
                continue;
            }
            if items.len() >= limit {
                more += 1;
                continue;
            }
            let s = sext64(c, w);
            if c == 1 {
                items.push((vec![Part::Kid(x, P_ADD + 1, Sty::Num)], false));
            } else if s == -1 {
                items.push((vec![Part::Kid(x, P_ADD + 1, Sty::Num)], true));
            } else if s < 0 && s > -0x100000 {
                items.push((
                    vec![Part::Lit(format!("{} * ", -s)), Part::Kid(x, P_MUL + 1, Sty::Num)],
                    true,
                ));
            } else {
                items.push((
                    vec![Part::Lit(format!("{} * ", num(c))), Part::Kid(x, P_MUL + 1, Sty::Num)],
                    false,
                ));
            }
        }
        items.sort_by_key(|i| i.1);
        let mut parts: Vec<Part> = Vec::new();
        let ks = sext64(k, w);
        let neg_k = (-0x100000..0).contains(&ks);
        let mut count = 0;
        if let Some((b, _)) = &base {
            parts.push(Part::Lit(b.clone()));
            count += 1;
        } else if items.first().is_none_or(|i| i.1) && k != 0 && !neg_k {
            // Nothing positive to start with: the constant leads (`5 - x`).
            parts.push(Part::Lit(num(k)));
            k = 0;
            count += 1;
        }
        let single = items.len() == 1 && count == 0 && k == 0 && more == 0;
        for (p, neg) in items {
            match (count, neg) {
                (0, false) => {}
                (0, true) => parts.push(Part::Lit("-".into())),
                (_, false) => parts.push(Part::Lit(" + ".into())),
                (_, true) => parts.push(Part::Lit(" - ".into())),
            }
            if single && p.len() == 1 && !neg {
                // Not a sum at all (a partial sum of a diff): the term itself.
                if let Part::Kid(x, _, s) = p[0] {
                    return self.shape(x, s);
                }
            }
            parts.extend(p);
            count += 1;
        }
        if more > 0 {
            parts.push(Part::Lit(format!(" + {ELIDED}({more} more terms)")));
            count += 1;
        }
        if k != 0 || count == 0 {
            if count == 0 {
                return self.konst(k, w, if sty == Sty::Bits { Sty::Num } else { sty });
            }
            parts.push(Part::Lit(if neg_k {
                format!(" - {}", -ks)
            } else {
                format!(" + {}", num(k))
            }));
            count += 1;
        }
        if count == 1 {
            let unary = matches!(parts.first(), Some(Part::Lit(l)) if l == "-");
            let (prec, class) = if unary {
                (P_UNARY, Class::Unary)
            } else if parts.len() > 1 {
                (P_MUL, Class::Mul)
            } else {
                (base.map_or(P_ATOM, |b| b.1), Class::Atom)
            };
            return Shape::of(prec, class, parts);
        }
        Shape::of(P_ADD, Class::Add, parts)
    }

    /// `x - y == 0` (how the store keeps equalities of sums) as `x == y`.
    fn balance(&self, a: u32, zero: u32, op: &str) -> Option<Shape> {
        let d = self.dag;
        let w = d.width(a);
        let Node::Sum(ts, k) = d.node(a) else { return None };
        if d.as_const(zero) != Some(0) || w < 2 {
            return None;
        }
        let m = mask(w);
        let mut pos: Vec<(u32, u64)> = Vec::new();
        let mut neg: Vec<(u32, u64)> = Vec::new();
        for &(t, c) in ts.iter() {
            if sext64(c, w) < 0 {
                neg.push((t, c.wrapping_neg() & m));
            } else {
                pos.push((t, c));
            }
        }
        let (kp, kn) = if sext64(*k, w) < 0 {
            (0, k.wrapping_neg() & m)
        } else {
            (*k, 0)
        };
        if (neg.is_empty() && kn == 0) || (pos.is_empty() && kp == 0) {
            return None;
        }
        let (l, r) = (
            self.sum_shape(&pos, kp, w, Sty::Num),
            self.sum_shape(&neg, kn, w, Sty::Num),
        );
        let side = |s: Shape| {
            if matches!(
                s.class,
                Class::Bit | Class::Shift | Class::Logic | Class::Cond | Class::Cmp
            ) {
                let mut p = vec![Part::Lit("(".into())];
                p.extend(s.parts);
                p.push(Part::Lit(")".into()));
                p
            } else {
                s.parts
            }
        };
        let mut parts = side(l);
        parts.push(Part::Lit(format!(" {op} ")));
        parts.extend(side(r));
        Some(Shape::of(P_EQ, Class::Cmp, parts))
    }

    fn load_shape(&self, m: u32, a: u32, w: u8) -> Shape {
        let n = (w / 8) as u64;
        let t = ty(false, w);
        // Split the address into a named base, an offset and the rest.
        let mut base: Option<(String, u32, u32, bool)> = None; // (name, element size, object size, array)
        let mut off: i64 = 0;
        let mut rest: Vec<(u32, u64)> = Vec::new();
        let obj = |v: u64| -> Option<((String, u32, u32, bool), i64)> {
            let (o, off) = self.names.find(u32::try_from(v).ok()?)?;
            (!o.func).then(|| ((o.name.clone(), o.elem, o.size, o.elem > 0), off as i64))
        };
        let sym_base = |x: u32| -> Option<(String, u32, u32, bool)> {
            let l = self.label(x)?;
            if l == "sp0" || l.starts_with('"') {
                Some((l, 1, 0, true))
            } else {
                l.strip_prefix('&').map(|n| (n.to_string(), 0, 0, false))
            }
        };
        match self.dag.node(a) {
            Node::Const(v) => {
                if let Some((b, o)) = obj(*v) {
                    base = Some(b);
                    off = o;
                }
            }
            Node::Sym(_) => base = sym_base(a),
            Node::Sum(ts, k) => {
                rest = ts.iter().map(|&(t, c)| (t, c)).collect();
                if let Some(i) = rest.iter().position(|&(x, c)| c == 1 && sym_base(x).is_some()) {
                    base = sym_base(rest[i].0);
                    rest.remove(i);
                    off = sext64(*k, 32);
                } else if let Some((b, o)) = obj(*k) {
                    base = Some(b);
                    off = o;
                }
            }
            _ => {}
        }
        let snap = if m & UNINIT != 0 {
            String::new()
        } else {
            self.snapshot(m)
        };
        let mut shape = match base {
            None => Shape::of(
                P_UNARY,
                Class::Unary,
                vec![Part::Lit(format!("*({t} *)")), Part::Kid(a, P_UNARY + 1, Sty::Addr)],
            ),
            Some((name, elem, size, array)) => {
                let whole = rest.is_empty() && off == 0 && !array && (size as u64 == n || (size == 0 && w == 32));
                let scaled =
                    elem as u64 == n && off % n as i64 == 0 && rest.iter().all(|&(_, c)| sext64(c, 32) % n as i64 == 0);
                let stack = name == "sp0";
                if whole {
                    Shape::atom(name)
                } else if (array && scaled) || (stack && rest.is_empty()) {
                    // `table[i]`; stack slots are `sp0[-8]` by byte offset, whatever their size.
                    let div = if stack { 1 } else { n as i64 };
                    let idx: Vec<(u32, u64)> = rest
                        .iter()
                        .map(|&(x, c)| (x, (sext64(c, 32) / div) as u64 & mask(32)))
                        .collect();
                    let inner = self.sum_shape(&idx, (off / div) as u64 & mask(32), 32, Sty::Signed);
                    let mut parts = vec![Part::Lit(if stack && w != 32 {
                        format!("({t})sp0[")
                    } else {
                        format!("{name}[")
                    })];
                    parts.extend(inner.parts);
                    parts.push(Part::Lit("]".into()));
                    Shape::of(
                        if stack && w != 32 { P_UNARY } else { P_ATOM },
                        if stack && w != 32 { Class::Unary } else { Class::Atom },
                        parts,
                    )
                } else {
                    let mut parts = vec![Part::Lit(format!("*({t} *)({}{name}", if array { "" } else { "&" }))];
                    if !rest.is_empty() {
                        let inner = self.sum_shape(&rest, 0, 32, Sty::Num);
                        parts.push(Part::Lit(" + ".into()));
                        if inner.class == Class::Add || inner.prec > P_ADD {
                            parts.extend(inner.parts);
                        } else {
                            parts.push(Part::Lit("(".into()));
                            parts.extend(inner.parts);
                            parts.push(Part::Lit(")".into()));
                        }
                    }
                    if off != 0 {
                        parts.push(Part::Lit(if off < 0 {
                            format!(" - {}", -off)
                        } else {
                            format!(" + {off}")
                        }));
                    }
                    parts.push(Part::Lit(")".into()));
                    Shape::of(P_UNARY, Class::Unary, parts)
                }
            }
        };
        if m & UNINIT != 0 {
            shape.parts.insert(0, Part::Lit("uninit(".into()));
            shape.parts.push(Part::Lit(")".into()));
            shape.prec = P_ATOM;
            shape.class = Class::Atom;
        } else if !snap.is_empty() {
            if shape.prec < P_ATOM {
                shape.parts.insert(0, Part::Lit("(".into()));
                shape.parts.push(Part::Lit(")".into()));
            }
            shape.parts.push(Part::Lit(snap));
            shape.prec = P_ATOM;
            shape.class = Class::Atom;
        }
        shape
    }

    fn shape(&self, n: u32, sty: Sty) -> Shape {
        let d = self.dag;
        let w = d.width(n);
        let cast = |signed: bool, w: u8, x: u32| {
            Shape::of(
                P_UNARY,
                Class::Unary,
                vec![
                    Part::Lit(format!("({})", ty(signed, w))),
                    Part::Kid(x, P_UNARY, Sty::Num),
                ],
            )
        };
        // Constants read better on the right.
        let konst_last = |a: u32, b: u32| if d.as_const(a).is_some() { (b, a) } else { (a, b) };
        match d.node(n) {
            Node::Const(v) => self.konst(*v, w, sty),
            Node::Sym(s) => {
                let raw = &d.syms[*s as usize];
                let l = self.sym_label(raw);
                if l.starts_with('&') {
                    Shape::of(P_UNARY, Class::Unary, vec![Part::Lit(l)])
                } else {
                    Shape::atom(l)
                }
            }
            Node::Sum(ts, k) => {
                let terms: Vec<(u32, u64)> = ts.iter().map(|&(t, c)| (t, c)).collect();
                self.sum_shape(&terms, *k, w, sty)
            }
            Node::Mul(a, b) => Shape::bin(P_MUL, Class::Mul, *a, "*", *b, (Sty::Num, Sty::Num), true),
            Node::UDiv(a, b) => Shape::bin(P_MUL, Class::Mul, *a, "/", *b, (Sty::Num, Sty::Num), false),
            Node::SDiv(a, b) => Shape::bin(P_MUL, Class::Mul, *a, "/s", *b, (Sty::Signed, Sty::Signed), false),
            Node::And(a, b) if w == 1 => Shape::bin(P_LAND, Class::Logic, *a, "&&", *b, (Sty::Num, Sty::Num), true),
            Node::Or(a, b) if w == 1 => Shape::bin(P_LOR, Class::Logic, *a, "||", *b, (Sty::Num, Sty::Num), true),
            Node::Xor(a, b) if w == 1 => Shape::bin(P_EQ, Class::Cmp, *a, "!=", *b, (Sty::Num, Sty::Num), false),
            Node::And(a, b) => {
                let (a, b) = konst_last(*a, *b);
                Shape::bin(P_AND, Class::Bit, a, "&", b, (Sty::Bits, Sty::Bits), true)
            }
            Node::Or(a, b) => {
                let (a, b) = konst_last(*a, *b);
                Shape::bin(P_OR, Class::Bit, a, "|", b, (Sty::Bits, Sty::Bits), true)
            }
            Node::Xor(a, b) => {
                let (a, b) = konst_last(*a, *b);
                Shape::bin(P_XOR, Class::Bit, a, "^", b, (Sty::Bits, Sty::Bits), true)
            }
            Node::Not(a) if w == 1 => match d.node(*a) {
                Node::Eq(x, y) => {
                    let (x, y) = konst_last(*x, *y);
                    if let Some(s) = self.balance(x, y, "!=") {
                        return s;
                    }
                    let mut s = Shape::bin(P_EQ, Class::Cmp, x, "!=", y, (Sty::Num, Sty::Num), false);
                    s.comm = true;
                    s
                }
                Node::Ult(x, y) if d.as_const(*x).is_some() => {
                    Shape::bin(P_REL, Class::Cmp, *y, "<=", *x, (Sty::Num, Sty::Num), false)
                }
                Node::Ult(x, y) => Shape::bin(P_REL, Class::Cmp, *x, ">=", *y, (Sty::Num, Sty::Num), false),
                Node::Slt(x, y) if d.as_const(*x).is_some() => {
                    Shape::bin(P_REL, Class::Cmp, *y, "<=s", *x, (Sty::Signed, Sty::Signed), false)
                }
                Node::Slt(x, y) => Shape::bin(P_REL, Class::Cmp, *x, ">=s", *y, (Sty::Signed, Sty::Signed), false),
                _ => Shape::of(
                    P_UNARY,
                    Class::Unary,
                    vec![Part::Lit("!".into()), Part::Kid(*a, P_UNARY, Sty::Num)],
                ),
            },
            Node::Not(a) => Shape::of(
                P_UNARY,
                Class::Unary,
                vec![Part::Lit("~".into()), Part::Kid(*a, P_UNARY, Sty::Bits)],
            ),
            Node::Shl(a, b) => Shape::bin(P_SHIFT, Class::Shift, *a, "<<", *b, (Sty::Bits, Sty::Num), false),
            Node::LShr(a, b) => Shape::bin(P_SHIFT, Class::Shift, *a, ">>", *b, (Sty::Bits, Sty::Num), false),
            Node::AShr(a, b) => Shape::bin(P_SHIFT, Class::Shift, *a, ">>s", *b, (Sty::Signed, Sty::Num), false),
            Node::Eq(a, b) => {
                let (a, b) = konst_last(*a, *b);
                if let Some(s) = self.balance(a, b, "==") {
                    return s;
                }
                let mut s = Shape::bin(P_EQ, Class::Cmp, a, "==", b, (Sty::Num, Sty::Num), false);
                s.comm = true;
                s
            }
            Node::Ult(a, b) if d.as_const(*a).is_some() => {
                Shape::bin(P_REL, Class::Cmp, *b, ">", *a, (Sty::Num, Sty::Num), false)
            }
            Node::Ult(a, b) => Shape::bin(P_REL, Class::Cmp, *a, "<", *b, (Sty::Num, Sty::Num), false),
            Node::Slt(a, b) if d.as_const(*a).is_some() => {
                Shape::bin(P_REL, Class::Cmp, *b, ">s", *a, (Sty::Signed, Sty::Signed), false)
            }
            Node::Slt(a, b) => Shape::bin(P_REL, Class::Cmp, *a, "<s", *b, (Sty::Signed, Sty::Signed), false),
            Node::Ite(c, a, b) => Shape::of(
                P_COND,
                Class::Cond,
                vec![
                    Part::Kid(*c, P_COND + 1, Sty::Num),
                    Part::Lit(" ? ".into()),
                    Part::Kid(*a, P_COND + 1, sty),
                    Part::Lit(" : ".into()),
                    Part::Kid(*b, P_COND, sty),
                ],
            ),
            Node::Extract(a, 0) => cast(false, w, *a),
            Node::Extract(a, lo) if w == 1 => Shape::call(&format!("bit{lo}"), &[(*a, Sty::Bits)]),
            Node::Extract(a, lo) if matches!(w, 8 | 16 | 32) => Shape::of(
                P_UNARY,
                Class::Unary,
                vec![
                    Part::Lit(format!("({})(", ty(false, w))),
                    Part::Kid(*a, P_SHIFT, Sty::Bits),
                    Part::Lit(format!(" >> {lo})")),
                ],
            ),
            Node::Extract(a, lo) => Shape::call(&format!("bits{}_{lo}", lo + w - 1), &[(*a, Sty::Bits)]),
            // The top bits of a value, extended: a shift by a constant.
            Node::ZExt(a) | Node::SExt(a)
                if matches!(d.node(*a), Node::Extract(y, lo)
                    if *lo > 0 && d.width(*y) == w && *lo as u32 + d.width(*a) as u32 == w as u32) =>
            {
                let Node::Extract(y, lo) = d.node(*a) else {
                    unreachable!()
                };
                let signed = matches!(d.node(n), Node::SExt(_));
                Shape::of(
                    P_SHIFT,
                    Class::Shift,
                    vec![
                        Part::Kid(*y, P_SHIFT, if signed { Sty::Signed } else { Sty::Bits }),
                        Part::Lit(format!(" {} {lo}", if signed { ">>s" } else { ">>" })),
                    ],
                )
            }
            Node::ZExt(a) => match d.node(*a) {
                Node::Extract(y, 0) if d.width(*y) == w => Shape::of(
                    P_AND,
                    Class::Bit,
                    vec![
                        Part::Kid(*y, P_AND, Sty::Bits),
                        Part::Lit(match mask(d.width(*a)) {
                            m if m < 10 => format!(" & {m}"),
                            m => format!(" & {m:#x}"),
                        }),
                    ],
                ),
                _ => cast(false, w, *a),
            },
            Node::SExt(a) => {
                let wa = d.width(*a);
                let inner = match d.node(*a) {
                    Node::Extract(y, 0) => *y,
                    _ => *a,
                };
                Shape::of(
                    P_UNARY,
                    Class::Unary,
                    vec![
                        Part::Lit(format!("({})({})", ty(true, w), ty(true, wa))),
                        Part::Kid(inner, P_UNARY, Sty::Num),
                    ],
                )
            }
            Node::Concat(h, l) => {
                if d.as_const(*h) == Some(0) {
                    return cast(false, w, *l);
                }
                let mut args = vec![(*h, Sty::Bits)];
                let mut low = *l;
                while let Node::Concat(h2, l2) = d.node(low) {
                    if self.lets.contains_key(&low) {
                        break;
                    }
                    args.push((*h2, Sty::Bits));
                    low = *l2;
                }
                args.push((low, Sty::Bits));
                Shape::call("concat", &args)
            }
            Node::Load(m, a) => self.load_shape(*m, *a, w),
            Node::Clz(a) => Shape::call("clz", &[(*a, Sty::Bits)]),
            Node::Fp(op, a, b) => {
                let name = format!("{}{w}", op.name());
                if op.is_binary() {
                    Shape::call(&name, &[(*a, Sty::Bits), (*b, Sty::Bits)])
                } else {
                    Shape::call(&name, &[(*a, Sty::Bits)])
                }
            }
            Node::Fma(a, b, c) => Shape::call(
                &format!("ffma{w}"),
                &[(*a, Sty::Bits), (*b, Sty::Bits), (*c, Sty::Bits)],
            ),
        }
    }

    // ----- structural difference ---------------------------------------------

    /// The common skeleton of two terms, with a numbered hole wherever they differ.
    pub fn diff(&self, a: u32, b: u32) -> Diff {
        let mut holes = Vec::new();
        let skeleton = self.diff_kid(a, b, 0, Sty::Num, None, &mut holes, 0);
        Diff { skeleton, holes }
    }

    fn hole(&self, holes: &mut Vec<Hole>, src: (String, Option<u64>), bin: (String, Option<u64>), w: u8) -> String {
        // The same difference in several places is one hole.
        if let Some(h) = holes.iter().find(|h| h.source == src.0 && h.binary == bin.0) {
            return h.label.clone();
        }
        let label = format!("\u{27e6}{}\u{27e7}", holes.len() + 1);
        holes.push(Hole {
            label: label.clone(),
            source: src.0,
            binary: bin.0,
            source_val: src.1,
            binary_val: bin.1,
            width: w,
        });
        label
    }

    #[allow(clippy::too_many_arguments)]
    fn diff_kid(
        &self,
        a: u32,
        b: u32,
        min: u8,
        sty: Sty,
        parent: Option<&Shape>,
        holes: &mut Vec<Hole>,
        depth: usize,
    ) -> String {
        if a == b {
            return self.kid(a, min, sty, parent);
        }
        let d = self.dag;
        let w = d.width(a);
        let whole = |holes: &mut Vec<Hole>| {
            self.hole(
                holes,
                (self.kid(a, 0, sty, None), d.val(a)),
                (self.kid(b, 0, sty, None), d.val(b)),
                w,
            )
        };
        let visible = |n: u32| self.shown[n as usize] || self.is_atom(n);
        if depth > 64 || !visible(a) || !visible(b) || d.width(b) != w {
            return whole(holes);
        }
        // Sums: what both have in common, plus one hole for the rest.
        if let (Node::Sum(ta, ka), Node::Sum(tb, kb)) = (d.node(a), d.node(b)) {
            let common: Vec<(u32, u64)> = ta.iter().filter(|x| tb.contains(x)).map(|&(t, c)| (t, c)).collect();
            let rest = |ts: &[(T, u64)]| -> Vec<(u32, u64)> {
                ts.iter()
                    .filter(|x| !common.contains(x))
                    .map(|&(t, c)| (t, c))
                    .collect()
            };
            let (ra, rb) = (rest(ta), rest(tb));
            let same_k = ka == kb;
            let single = ra.len() == 1 && rb.len() == 1 && ra[0].1 == rb[0].1;
            if !common.is_empty() || (same_k && *ka != 0) || single {
                let part = |r: &[(u32, u64)], k: u64| -> (String, Option<u64>) {
                    let k = if same_k { 0 } else { k };
                    let val = r
                        .iter()
                        .try_fold(k, |acc, &(x, c)| Some(acc.wrapping_add(d.val(x)?.wrapping_mul(c))));
                    (
                        self.render(&self.sum_shape(r, k, w, Sty::Num)),
                        val.map(|v| v & mask(w)),
                    )
                };
                let inner = if single && same_k {
                    // The same multiple of two different terms.
                    let c = ra[0].1;
                    let s = self.diff_kid(ra[0].0, rb[0].0, P_MUL + 1, Sty::Num, None, holes, depth + 1);
                    match sext64(c, w) {
                        1 => (s, false),
                        -1 => (s, true),
                        sc if sc < 0 && sc > -0x100000 => (format!("{} * {s}", -sc), true),
                        _ => (format!("{} * {s}", num(c)), false),
                    }
                } else {
                    (self.hole(holes, part(&ra, *ka), part(&rb, *kb), w), false)
                };
                let mut o = String::new();
                let k = if same_k { *ka } else { 0 };
                if common.is_empty() && k == 0 {
                    o = if inner.1 { format!("-{}", inner.0) } else { inner.0 };
                } else {
                    let c = self.sum_shape(&common, k, w, sty);
                    o.push_str(&self.render(&c));
                    o.push_str(if inner.1 { " - " } else { " + " });
                    o.push_str(&inner.0);
                }
                return if min > P_ADD { format!("({o})") } else { o };
            }
        }
        let (sa, mut sb) = (self.shape(a, sty), self.shape(b, sty));
        let (ka, mut kb) = (sa.kids(), sb.kids());
        if sa.comm && sb.comm && ka.len() == 2 && kb.len() == 2 && (ka[0] == kb[1] || ka[1] == kb[0]) {
            kb.swap(0, 1);
            let mut i = 0;
            for p in sb.parts.iter_mut() {
                if let Part::Kid(k, _, _) = p {
                    *k = kb[i];
                    i += 1;
                }
            }
        }
        let same = ka.len() == kb.len()
            && !ka.is_empty()
            && sa.parts.len() == sb.parts.len()
            && sa.parts.iter().zip(&sb.parts).all(|(x, y)| match (x, y) {
                (Part::Lit(x), Part::Lit(y)) => x == y,
                (Part::Kid(..), Part::Kid(..)) => true,
                _ => false,
            });
        if !same {
            return whole(holes);
        }
        let mut o = String::new();
        let mut i = 0;
        for part in &sa.parts {
            match part {
                Part::Lit(l) => o.push_str(l),
                Part::Kid(k, kmin, ksty) => {
                    o.push_str(&self.diff_kid(*k, kb[i], *kmin, *ksty, Some(&sa), holes, depth + 1));
                    i += 1;
                }
            }
        }
        if needs_parens(&sa, min, parent) {
            format!("({o})")
        } else {
            o
        }
    }
}

fn needs_parens(s: &Shape, min: u8, parent: Option<&Shape>) -> bool {
    if s.prec < min {
        return true;
    }
    let Some(p) = parent else { return false };
    let binary = |c: Class| !matches!(c, Class::Atom | Class::Unary);
    if !binary(s.class) || !binary(p.class) {
        return false;
    }
    // What C's precedence allows but nobody reads correctly: `a & b == c`, `a + b << c`.
    (matches!(p.class, Class::Bit | Class::Shift | Class::Logic) && s.prec != p.prec)
        || (matches!(s.class, Class::Bit | Class::Shift) && matches!(p.class, Class::Mul | Class::Add | Class::Cmp))
}
