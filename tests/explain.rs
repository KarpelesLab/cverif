//! The readable views of the symbolic representation: the term printer and its structural
//! diff, the explanations attached to functions that are not proved, the per-path summaries
//! (`--dump`) and the stand-alone summaries of machine code (`--dump-binary`).
//!
//! The assertions look at structure and keywords, not at exact text, so that they hold for
//! any compiler version.  Tests that need the cross compiler skip themselves without it.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;

use cverif::explain::binary::{self, Budget};
use cverif::explain::{Dag, Explanation, Names, Printer, Style};
use cverif::image::Image;
use cverif::term::{Env, Node, T, Terms};
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

// ----- the printer ----------------------------------------------------------------

fn show(tm: &Terms, t: T) -> String {
    let (dag, ids) = Dag::from_terms(tm, &[t], None);
    Printer::new(&dag, &Names::default(), &ids, Style::default()).expr(ids[0])
}

fn syms(tm: &mut Terms, names: &[&str]) -> Vec<T> {
    names.iter().map(|n| tm.sym(n, 32)).collect()
}

#[test]
fn precedence_and_parentheses() {
    let mut tm = Terms::new();
    let v = syms(&mut tm, &["a", "b", "c"]);
    let (a, b, c) = (v[0], v[1], v[2]);
    let sum = tm.add(a, b);
    let quot = tm.udiv(sum, c);
    assert_eq!(show(&tm, quot), "(a + b) / c");
    let bc = tm.mul(b, c);
    let s2 = tm.add(a, bc);
    assert_eq!(show(&tm, s2), "a + b * c");
    // Bitwise operators inside comparisons and arithmetic are always parenthesised.
    let masked = tm.and(a, b);
    let e = tm.eq(masked, c);
    assert_eq!(show(&tm, e), "c == (a & b)");
    let x = tm.xor(a, b);
    let s3 = tm.add(x, c);
    let s = show(&tm, s3);
    assert!(s.contains("(a ^ b)"), "{s}");
    // Signedness appears only where it matters.
    let lt = tm.slt(a, b);
    assert_eq!(show(&tm, lt), "a <s b");
    let ult = tm.ult(a, b);
    assert_eq!(show(&tm, ult), "a < b");
    let nlt = tm.not(ult);
    assert_eq!(show(&tm, nlt), "a >= b");
    // Small negative constants read as subtractions, masks as hexadecimal.
    let m1 = tm.konst(32, 0xffff_ffff);
    let dec = tm.add(a, m1);
    assert_eq!(show(&tm, dec), "a - 1");
    let diff = tm.sub(a, b);
    assert_eq!(show(&tm, diff), "a - b");
    let big = tm.konst(32, 0xff00);
    let hi = tm.and(a, big);
    assert_eq!(show(&tm, hi), "a & 0xff00");
    // A conditional and narrowing/widening.
    let ite = tm.ite(lt, a, b);
    assert_eq!(show(&tm, ite), "a <s b ? a : b");
    let lo = tm.extract(a, 0, 8);
    assert_eq!(show(&tm, lo), "(u8)a");
    let sx = tm.sext(lo, 32);
    assert_eq!(show(&tm, sx), "(s32)(s8)a");
    let zx = tm.zext(lo, 32);
    assert_eq!(show(&tm, zx), "a & 0xff");
}

#[test]
fn remainders_read_as_remainders() {
    let mut tm = Terms::new();
    let a = tm.sym("a", 32);
    let seven = tm.konst(32, 7);
    let q = tm.udiv(a, seven);
    let back = tm.mul(q, seven);
    let rem = tm.sub(a, back);
    assert_eq!(show(&tm, rem), "a % 7");
    let b = tm.sym("b", 32);
    let sum = tm.add(rem, b);
    assert_eq!(show(&tm, sum), "a % 7 + b");
    // Shifts by a constant are stored as bit ranges; they still read as shifts.
    let three = tm.konst(32, 3);
    let l = tm.lshr(a, three);
    assert_eq!(show(&tm, l), "a >> 3");
    let r = tm.ashr(a, three);
    assert_eq!(show(&tm, r), "a >>s 3");
}

#[test]
fn shared_subterms_are_bound_once() {
    let mut tm = Terms::new();
    let v = syms(&mut tm, &["a", "b", "c"]);
    let ab = tm.mul(v[0], v[1]);
    let big = tm.xor(ab, v[2]);
    let sh = tm.udiv(big, v[1]);
    let sq = tm.mul(big, big);
    let t = tm.or(sh, sq);
    let (dag, ids) = Dag::from_terms(&tm, &[t], None);
    let none = Names::default();
    let pr = Printer::new(&dag, &none, &ids, Style::default());
    let text = pr.expr(ids[0]);
    let lets = pr.lets();
    assert_eq!(lets.len(), 1, "{lets:?}");
    assert_eq!(lets[0].name, "t1");
    assert!(lets[0].text.contains("a * b"), "{lets:?}");
    assert!(text.matches("t1").count() >= 2, "{text}");
    assert!(!text.contains("a * b"), "{text}");

    // A chain in which every step uses the previous one twice: 2^60 nodes as a tree.
    let mut x = v[0];
    for i in 0..60 {
        let sq = tm.mul(x, x);
        let k = tm.konst(32, 0x1000 + i);
        let m = tm.xor(x, k);
        x = tm.add(sq, m);
    }
    let (dag, ids) = Dag::from_terms(&tm, &[x], None);
    let none = Names::default();
    let pr = Printer::new(&dag, &none, &ids, Style::full());
    let total: usize = pr.lets().iter().map(|l| l.text.len()).sum::<usize>() + pr.expr(ids[0]).len();
    assert!(total < 8000, "{total} characters");
    assert!(pr.lets().len() >= 50);
}

#[test]
fn addresses_and_memory_use_the_symbol_table() {
    let mut names = Names::default();
    names.add("table", 0x2000_0000, 16, 1, false);
    names.add("g_counter", 0x2000_0100, 4, 0, false);
    names.add("words", 0x2000_0200, 32, 4, false);
    names.add("handler", 0x0800_0040, 12, 0, true);
    let mut tm = Terms::new();
    let i = tm.sym("i", 32);
    let seven = tm.konst(32, 7);
    let idx = tm.and(i, seven);
    let base = tm.konst(32, 0x2000_0000);
    let addr = tm.add(base, idx);
    let load = tm.load(0, addr, 1);
    let gc = tm.konst(32, 0x2000_0100);
    let counter = tm.load(0, gc, 4);
    let later = tm.load(2, gc, 4);
    let four = tm.konst(32, 4);
    let scaled = tm.mul(i, four);
    let wbase = tm.konst(32, 0x2000_0208);
    let waddr = tm.add(wbase, scaled);
    let word = tm.load(0, waddr, 4);
    let sp = tm.sym("SP0", 32);
    let m8 = tm.konst(32, (-8i64) as u64 & 0xffff_ffff);
    let slot_addr = tm.add(sp, m8);
    let slot = tm.load(0x8000_0000, slot_addr, 4);
    let ret = tm.sym("ret0:ext1", 32);
    let f = tm.konst(32, 0x0800_0041);
    let r0 = tm.sym("r0", 32);
    let unknown = tm.load(0, r0, 2);
    let roots = [load, counter, later, word, slot, ret, f, gc, addr, unknown];
    let (mut dag, ids) = Dag::from_terms(&tm, &roots, None);
    dag.calls = vec!["ext0".into(), "ext1".into()];
    dag.alias.insert("r0".into(), "p".into());
    let pr = Printer::new(&dag, &names, &ids, Style::default());
    assert_eq!(pr.expr(ids[0]), "table[i & 7]");
    assert_eq!(pr.expr(ids[1]), "g_counter");
    assert_eq!(pr.expr(ids[2]), "g_counter{after call #2 to ext1}");
    assert_eq!(pr.expr(ids[3]), "words[i + 2]");
    assert_eq!(pr.expr(ids[4]), "uninit(sp0[-8])");
    assert_eq!(pr.expr(ids[5]), "ret(ext1 #1)");
    assert_eq!(pr.expr(ids[6]), "handler");
    assert_eq!(pr.expr(ids[7]), "&g_counter");
    assert_eq!(pr.expr(ids[8]), "table + (i & 7)");
    assert_eq!(pr.expr(ids[9]), "*(u16 *)p");
}

#[test]
fn elision_keeps_output_small_and_full_shows_everything() {
    let mut tm = Terms::new();
    let v = syms(&mut tm, &["a", "b"]);
    let mut x = v[0];
    for i in 0..300u64 {
        // Nothing is shared: each level wraps the previous one once.
        let k = tm.konst(32, 0x10001 + 2 * i);
        x = if i % 2 == 0 { tm.mul(x, k) } else { tm.xor(x, v[1]) };
        let one = tm.konst(32, 1 + i);
        x = tm.add(x, one);
    }
    let (dag, ids) = Dag::from_terms(&tm, &[x], None);
    let short = Printer::new(&dag, &Names::default(), &ids, Style::default()).expr(ids[0]);
    assert!(short.contains('\u{2026}'), "{short}");
    assert!(short.len() < 2000, "{} characters", short.len());
    let full = Printer::new(&dag, &Names::default(), &ids, Style::full()).expr(ids[0]);
    assert!(!full.contains('\u{2026}'));
    assert!(full.len() > short.len());
    // Deterministic.
    let again = Printer::new(&dag, &Names::default(), &ids, Style::default()).expr(ids[0]);
    assert_eq!(short, again);
}

#[test]
fn very_deep_terms_do_not_overflow_the_stack() {
    let mut tm = Terms::new();
    let a = tm.sym("a", 32);
    let b = tm.sym("b", 32);
    let mut x = a;
    for i in 0..200_000u64 {
        let k = tm.konst(32, 3 + 2 * (i % 1000));
        x = tm.mul(x, k);
        x = tm.xor(x, b);
    }
    let mut env = Env::default();
    for (t, v) in [(a, 5u64), (b, 9)] {
        if let Node::Sym(id) = tm.node(t) {
            env.syms.insert(*id, v);
        }
    }
    // The default thread stack of a test (2 MB) must be enough, with values and in full.
    let (dag, ids) = Dag::from_terms(&tm, &[x], Some(&env));
    assert!(dag.val(ids[0]).is_some());
    let full = Printer::new(&dag, &Names::default(), &ids, Style::full()).expr(ids[0]);
    assert!(full.contains('\u{2026}'), "nesting is bounded even in full");
    let d = Printer::new(&dag, &Names::default(), &ids, Style::default()).diff(ids[0], ids[0]);
    assert!(d.holes.is_empty());
}

#[test]
fn diff_shows_the_common_skeleton_once() {
    let mut tm = Terms::new();
    let v = syms(&mut tm, &["a", "b", "c", "d", "e"]);
    let (a, b, c, d, e) = (v[0], v[1], v[2], v[3], v[4]);
    let mut env = Env::default();
    for (i, &t) in v.iter().enumerate() {
        if let Node::Sym(id) = tm.node(t) {
            env.syms.insert(*id, 10 + i as u64);
        }
    }
    // a + b against a - b: the common term once, the rest side by side.
    let (plus, minus) = (tm.add(a, b), tm.sub(a, b));
    // The same operation on different operands deep inside a common context.
    let ab = tm.mul(a, b);
    let l = tm.xor(ab, c);
    let r = tm.xor(ab, e);
    let (l2, r2) = (tm.lshr(l, d), tm.lshr(r, d));
    let (dag, ids) = Dag::from_terms(&tm, &[plus, minus, l2, r2], Some(&env));
    let none = Names::default();
    let pr = Printer::new(&dag, &none, &ids, Style::default());
    let d1 = pr.diff(ids[0], ids[1]);
    assert_eq!(d1.holes.len(), 1);
    assert!(d1.skeleton.starts_with("a "), "{}", d1.skeleton);
    assert_eq!(d1.holes[0].source, "b");
    assert_eq!(d1.holes[0].binary, "-b");
    assert_eq!(d1.holes[0].source_val, Some(11));
    assert_eq!(d1.holes[0].binary_val, Some(0xffff_fff5));
    let d2 = pr.diff(ids[2], ids[3]);
    assert_eq!(d2.holes.len(), 1, "{d2:?}");
    assert!(
        d2.skeleton.contains("a * b") && d2.skeleton.contains(">> d"),
        "{}",
        d2.skeleton
    );
    assert_eq!((d2.holes[0].source.as_str(), d2.holes[0].binary.as_str()), ("c", "e"));
    assert_eq!((d2.holes[0].source_val, d2.holes[0].binary_val), (Some(12), Some(14)));
    // Identical terms have no holes.
    assert!(pr.diff(ids[2], ids[2]).holes.is_empty());
}

/// A small deterministic generator of random terms (in the spirit of tests/core_fuzz.rs).
struct Gen {
    state: u64,
}

impl Gen {
    fn next(&mut self) -> u64 {
        self.state = self
            .state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.state >> 33
    }

    fn pick(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn term(&mut self, tm: &mut Terms, pool: &mut Vec<T>, depth: u32) -> T {
        if depth == 0 || self.pick(5) == 0 {
            return match self.pick(4) {
                0 => {
                    let v = [0, 1, 7, 0xff, 0x1234, 0x2000_0004, 0xffff_ffff, 0x8000_0000][self.pick(8) as usize];
                    tm.konst(32, v)
                }
                1 if !pool.is_empty() => pool[self.pick(pool.len() as u64) as usize],
                _ => {
                    let names = ["r0", "r1", "r2", "SP0", "&x#g1", "ret0:f", "stk0", "clob1.r2", "&str#0"];
                    tm.sym(names[self.pick(names.len() as u64) as usize], 32)
                }
            };
        }
        let a = self.term(tm, pool, depth - 1);
        let b = self.term(tm, pool, depth - 1);
        let t = match self.pick(20) {
            0 => tm.add(a, b),
            1 => tm.sub(a, b),
            2 => tm.mul(a, b),
            3 => tm.and(a, b),
            4 => tm.or(a, b),
            5 => tm.xor(a, b),
            6 => tm.not(a),
            7 => tm.shl(a, b),
            8 => tm.lshr(a, b),
            9 => tm.ashr(a, b),
            10 => tm.udiv(a, b),
            11 => {
                let c = tm.ult(a, b);
                tm.ite(c, a, b)
            }
            12 => {
                let c = tm.slt(a, b);
                let n = tm.not(c);
                tm.zext(n, 32)
            }
            13 => {
                let lo = self.pick(24) as u8;
                let w = 1 + self.pick((32 - lo as u64).min(16)) as u8;
                let x = tm.extract(a, lo, w);
                if self.pick(2) == 0 {
                    tm.zext(x, 32)
                } else {
                    tm.sext(x, 32)
                }
            }
            14 => {
                let size = [1u8, 2, 4][self.pick(3) as usize];
                let epoch = [0, 1, 3, 0x8000_0000][self.pick(4) as usize];
                let l = tm.load(epoch, a, size);
                tm.zext(l, 32)
            }
            15 => {
                let h = tm.extract(a, 0, 16);
                let l = tm.extract(b, 8, 16);
                tm.concat(h, l)
            }
            16 => {
                let c = tm.eq(a, b);
                tm.zext(c, 32)
            }
            17 => tm.sdiv(a, b),
            18 => {
                let k = tm.konst(32, 1 + self.pick(40));
                let q = tm.udiv(a, k);
                let m = tm.mul(q, k);
                tm.sub(a, m)
            }
            _ => tm.clz(a),
        };
        pool.push(t);
        t
    }
}

#[test]
fn printer_never_panics_and_respects_its_budget() {
    let mut names = Names::default();
    names.add("x", 0x2000_0000, 64, 4, false);
    let style = Style::default();
    for seed in 0..300u64 {
        let mut g = Gen {
            state: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) + 1,
        };
        let mut tm = Terms::new();
        let mut pool = Vec::new();
        let depth = 2 + (seed % 9) as u32;
        let a = g.term(&mut tm, &mut pool, depth);
        let b = g.term(&mut tm, &mut pool, depth);
        let mut env = Env::default();
        for id in 0..tm.num_syms() {
            env.syms.insert(id, g.next());
        }
        let (mut dag, ids) = Dag::from_terms(&tm, &[a, b], Some(&env));
        dag.calls = vec!["f".into()];
        dag.alias.insert("&str#0".into(), "\"hi\"".into());
        let pr = Printer::new(&dag, &names, &ids, style);
        let mut total = 0;
        for &r in &ids {
            let s = pr.expr(r);
            assert!(!s.is_empty());
            total += s.len();
        }
        let lets = pr.lets();
        total += lets.iter().map(|l| l.name.len() + l.text.len()).sum::<usize>();
        // At most `max_nodes` nodes per root are shown, each a few dozen characters.
        let budget = 48 * style.max_nodes * ids.len();
        assert!(
            total <= budget,
            "seed {seed}: {total} characters for a budget of {budget}"
        );
        let d = pr.diff(ids[0], ids[1]);
        assert!(
            d.skeleton.len() + d.holes.iter().map(|h| h.source.len() + h.binary.len()).sum::<usize>() <= 2 * budget
        );
        // The values recorded are those of the store's own evaluation.
        let mut memo = Default::default();
        assert_eq!(dag.val(ids[0]), Some(tm.eval(a, &env, &mut memo)), "seed {seed}");
        // Same input, same output; the structured form is well-formed JSON.
        let again = Printer::new(&dag, &names, &ids, style);
        assert_eq!(again.expr(ids[0]), pr.expr(ids[0]));
        check_json(&dag.json(&ids, &names));
        // Without limits nothing is left out (the terms here are far from the nesting bound).
        let full = Printer::new(&dag, &names, &ids, Style::full());
        let all: String = full
            .lets()
            .iter()
            .map(|l| l.text.clone())
            .chain([full.expr(ids[0])])
            .collect();
        assert!(!all.contains('\u{2026}'), "seed {seed}");
    }
}

// ----- a minimal JSON reader, to check what is written ------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(m) => m.iter().find(|x| x.0 == key).map(|x| &x.1),
            _ => None,
        }
    }

    fn str(&self) -> &str {
        match self {
            Json::Str(s) => s,
            _ => panic!("not a string: {self:?}"),
        }
    }

    fn arr(&self) -> &[Json] {
        match self {
            Json::Arr(a) => a,
            _ => panic!("not an array: {self:?}"),
        }
    }
}

struct JsonReader<'a> {
    s: &'a [u8],
    i: usize,
}

impl JsonReader<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) {
        self.ws();
        assert_eq!(
            self.s.get(self.i),
            Some(&c),
            "JSON: expected {:?} at {}",
            c as char,
            self.i
        );
        self.i += 1;
    }

    fn value(&mut self) -> Json {
        self.ws();
        match self.s[self.i] {
            b'{' => {
                self.i += 1;
                let mut m = Vec::new();
                self.ws();
                if self.s[self.i] == b'}' {
                    self.i += 1;
                    return Json::Obj(m);
                }
                loop {
                    self.ws();
                    let Json::Str(k) = self.value() else {
                        panic!("JSON: key")
                    };
                    self.eat(b':');
                    m.push((k, self.value()));
                    self.ws();
                    if self.s[self.i] == b',' {
                        self.i += 1;
                    } else {
                        self.eat(b'}');
                        return Json::Obj(m);
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut a = Vec::new();
                self.ws();
                if self.s[self.i] == b']' {
                    self.i += 1;
                    return Json::Arr(a);
                }
                loop {
                    a.push(self.value());
                    self.ws();
                    if self.s[self.i] == b',' {
                        self.i += 1;
                    } else {
                        self.eat(b']');
                        return Json::Arr(a);
                    }
                }
            }
            b'"' => {
                self.i += 1;
                let mut out = Vec::new();
                loop {
                    match self.s[self.i] {
                        b'"' => break,
                        b'\\' => {
                            self.i += 1;
                            match self.s[self.i] {
                                b'n' => out.push(b'\n'),
                                b't' => out.push(b'\t'),
                                b'r' => out.push(b'\r'),
                                b'u' => {
                                    self.i += 4;
                                    out.push(b'?');
                                }
                                c => out.push(c),
                            }
                        }
                        c => {
                            assert!(c >= 0x20, "JSON: control character in a string");
                            out.push(c);
                        }
                    }
                    self.i += 1;
                }
                self.i += 1;
                Json::Str(String::from_utf8(out).expect("JSON: UTF-8"))
            }
            b't' => {
                self.i += 4;
                Json::Bool(true)
            }
            b'f' => {
                self.i += 5;
                Json::Bool(false)
            }
            b'n' => {
                self.i += 4;
                Json::Null
            }
            _ => {
                let start = self.i;
                while self.i < self.s.len() && matches!(self.s[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    self.i += 1;
                }
                let text = std::str::from_utf8(&self.s[start..self.i]).unwrap();
                Json::Num(
                    text.parse()
                        .unwrap_or_else(|_| panic!("JSON: number {text:?} at {start}")),
                )
            }
        }
    }
}

fn check_json(text: &str) -> Json {
    let mut r = JsonReader {
        s: text.as_bytes(),
        i: 0,
    };
    let v = r.value();
    r.ws();
    assert_eq!(r.i, text.len(), "JSON: trailing text");
    v
}

// ----- explanations and summaries of compiled code ----------------------------------

const GCC: &str = "arm-none-eabi-gcc";

fn have_gcc() -> bool {
    Command::new(GCC)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn compile(src: &Path, level: &str, extra: &[&str]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("explain");
    std::fs::create_dir_all(&dir).unwrap();
    let stem = src.file_stem().unwrap().to_string_lossy();
    let tag: String = extra
        .iter()
        .flat_map(|e| e.chars())
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let obj = dir.join(format!("{stem}{level}{tag}.o"));
    // Tests run in parallel and share objects: write under a private name, then rename.
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let part = dir.join(format!("{stem}{level}{tag}.{}.{seq}.part", std::process::id()));
    let out = cc_cache::output(
        Command::new(GCC)
            .args(["-mthumb", "-mcpu=cortex-m3", "-ffreestanding", "-c", level])
            .args(extra)
            .arg(src)
            .arg("-o")
            .arg(&part),
    )
    .expect("run gcc");
    assert!(
        out.status.success(),
        "gcc failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::rename(&part, &obj).expect("rename object");
    obj
}

fn load(obj: &Path) -> Image {
    Image::from_elf(&minilib::read(obj)).expect("load ELF")
}

/// Verify `only` (or everything) with a bounded effort, on a thread with a roomy stack.
fn run(obj: &Path, src: &Path, only: &[&str], dump: usize) -> (Report, Image, cverif::c::ast::Program) {
    let (obj, src) = (obj.to_path_buf(), src.to_path_buf());
    let only: Vec<String> = only.iter().map(|s| s.to_string()).collect();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let image = load(&obj);
            let prog = cverif::c::parse_files(&[src], &cverif::c::Options::for_image(&image)).expect("parse C");
            let opts = {
                let mut built = Options::default();
                built.jobs = 2;
                built.work_limit = 30_000;
                built.only = only;
                built.dump = dump;
                built
            };
            let mut r = verify(&prog, &image, &opts);
            // (The results of the library routines linked in, see `support/minilib.rs`, are what
            // the results that rest on them name, in `modulo`.)
            r.funcs.retain(|f| f.library.is_none());
            (r, image, prog)
        })
        .unwrap()
        .join()
        .unwrap()
}

fn explanation<'a>(r: &'a Report, func: &str) -> &'a Explanation {
    let f = r.funcs.iter().find(|f| f.name == func).expect("function verified");
    assert!(matches!(f.status, Status::Mismatch(_)), "{func}: {:?}", f.status);
    f.detail
        .as_ref()
        .and_then(|d| d.explanation.as_ref())
        .unwrap_or_else(|| panic!("{func}: no explanation"))
}

fn input(e: &Explanation, name: &str) -> u32 {
    e.inputs
        .iter()
        .find(|i| i.label == name)
        .unwrap_or_else(|| panic!("no input {name} in {:?}", e.inputs))
        .value as u32
}

fn sides(e: &Explanation) -> (u32, u32) {
    let (s, b) = (e.source.expect("source term"), e.binary.expect("binary term"));
    (e.dag.val(s).expect("value") as u32, e.dag.val(b).expect("value") as u32)
}

/// What the explanation of every mutant must have, whatever the mutation.
fn common_checks(e: &Explanation, r: &Report, image: &Image, prog: &cverif::c::ast::Program, func: &str) {
    let names = Names::new(image, Some(prog));
    assert_eq!(e.outcome, "mismatch");
    let text = e.text(&names, Style::default());
    assert!(text.contains("compared:"), "{func}:\n{text}");
    assert!(
        e.src_loc
            .as_ref()
            .is_some_and(|l| l.0.ends_with("mutants.c") && l.1 > 0),
        "{func}: {:?}",
        e.src_loc
    );
    let f = r.funcs.iter().find(|f| f.name == func).unwrap();
    let at = e.bin_addr.expect("binary location");
    assert!(
        at >= f.addr && at < f.addr + f.size,
        "{func}: {at:#x} outside the function"
    );
    if e.source.is_some() {
        assert!(e.has_model, "{func}: no counterexample");
        assert!(
            text.contains("source:") && text.contains("binary:") && text.contains("counterexample"),
            "{text}"
        );
        let (s, b) = sides(e);
        assert_ne!(s, b, "{func}: the two sides evaluate to the same value\n{text}");
    }
    // The JSON form: an object with the documented members, terms as text and as nodes.
    let j = check_json(&e.json(&names));
    assert_eq!(j.get("outcome").unwrap().str(), "mismatch");
    for key in [
        "goal",
        "what",
        "reason",
        "location",
        "path",
        "assumptions",
        "lets",
        "nodes",
    ] {
        assert!(j.get(key).is_some(), "{func}: no {key} in the JSON explanation");
    }
    if let Some(src) = j.get("source") {
        let node = src.get("node").expect("node id");
        let nodes = j.get("nodes").unwrap().arr();
        assert!(
            nodes.iter().any(|n| n.get("id") == Some(node)),
            "{func}: dangling node id"
        );
        assert!(src.get("text").is_some() && src.get("value").is_some());
        assert!(j.get("diff").is_some() && j.get("counterexample").is_some());
        // Every reference inside the node list is to an earlier node.
        for n in nodes {
            let Some(Json::Num(id)) = n.get("id") else {
                panic!("node without id")
            };
            for a in n.get("args").map(|a| a.arr()).unwrap_or(&[]) {
                let Json::Num(a) = a else {
                    panic!("argument is not an id")
                };
                assert!(a < id);
            }
        }
    }
}

#[test]
fn mutants_are_explained() {
    if !have_gcc() {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let src = corpus("mutants.c");
    for level in ["-O1", "-Os"] {
        // m_add: a + b against a - b.
        let (r, image, prog) = run(&compile(&src, level, &["-DMUTANT=1"]), &src, &["m_add"], 0);
        let e = explanation(&r, "m_add");
        common_checks(e, &r, &image, &prog, "m_add");
        assert_eq!(e.goal, "return_value");
        let (a, b) = (input(e, "a"), input(e, "b"));
        assert_eq!(sides(e), (a.wrapping_add(b), a.wrapping_sub(b)), "{level}");
        let names = Names::new(&image, Some(&prog));
        let pr = Printer::new(
            &e.dag,
            &names,
            &[e.source.unwrap(), e.binary.unwrap()],
            Style::default(),
        );
        let d = pr.diff(e.source.unwrap(), e.binary.unwrap());
        assert_eq!(d.holes.len(), 1, "{level}: {d:?}");
        // The common part is `a`; what differs is the sign of `b`.
        assert!(
            d.skeleton.contains('a') && !d.skeleton.contains('b'),
            "{level}: {}",
            d.skeleton
        );
        assert!(
            d.holes[0].source.contains('b') && d.holes[0].binary.contains('b'),
            "{level}: {d:?}"
        );
        assert_ne!(
            d.holes[0].source.contains('-'),
            d.holes[0].binary.contains('-'),
            "{level}: {d:?}"
        );
        assert_eq!(d.holes[0].source_val, Some(b as u64));
        assert_eq!(d.holes[0].binary_val, Some(b.wrapping_neg() as u64));
        let text = e.text(&names, Style::default());
        assert!(text.contains("differ in:"), "{text}");
        // No undefined behaviour in the counterexample: the assumption is listed.
        assert!(!e.assumptions.is_empty() && text.contains("assuming"), "{text}");

        // m_cmp: `<` against `<=`; both sides are constants, the path tells the story.
        let (r, image, prog) = run(&compile(&src, level, &["-DMUTANT=2"]), &src, &["m_cmp"], 0);
        let e = explanation(&r, "m_cmp");
        common_checks(e, &r, &image, &prog, "m_cmp");
        let (a, b) = (input(e, "a") as i32, input(e, "b") as i32);
        assert_eq!(
            sides(e),
            (if a < b { 1 } else { 2 }, if a <= b { 1 } else { 2 }),
            "{level}"
        );
        assert!(
            e.path
                .iter()
                .any(|d| d.line.as_ref().is_some_and(|l| l.0.ends_with("mutants.c"))),
            "{level}: {:?}",
            e.path
        );

        // m_const: one constant off by one.
        let (r, image, prog) = run(&compile(&src, level, &["-DMUTANT=3"]), &src, &["m_const"], 0);
        let e = explanation(&r, "m_const");
        common_checks(e, &r, &image, &prog, "m_const");
        let x = input(e, "x");
        let want = x.wrapping_mul(1000003).wrapping_add(12345);
        assert_eq!(sides(e), (want, want.wrapping_add(1)), "{level}");
        let names = Names::new(&image, Some(&prog));
        let pr = Printer::new(
            &e.dag,
            &names,
            &[e.source.unwrap(), e.binary.unwrap()],
            Style::default(),
        );
        let d = pr.diff(e.source.unwrap(), e.binary.unwrap());
        assert_eq!(d.holes.len(), 1, "{level}: {d:?}");
        assert!(d.skeleton.contains('x'), "{level}: {}", d.skeleton);
        assert!(
            d.holes[0].source.contains("3039") && d.holes[0].binary.contains("303a"),
            "{level}: {d:?}"
        );

        // m_store: the wrong member is written.
        let (r, image, prog) = run(&compile(&src, level, &["-DMUTANT=5"]), &src, &["m_store"], 0);
        let e = explanation(&r, "m_store");
        common_checks(e, &r, &image, &prog, "m_store");
        assert_eq!(e.goal, "memory");
        let names = Names::new(&image, Some(&prog));
        let text = e.text(&names, Style::default());
        assert!(
            e.address.is_some() && text.contains("address:") && text.contains("p"),
            "{text}"
        );
        assert!(
            text.contains("memory at"),
            "the counterexample lists memory cells:\n{text}"
        );

        // m_call: the argument of an external call.
        let (r, image, prog) = run(&compile(&src, level, &["-DMUTANT=6"]), &src, &["m_call"], 0);
        let e = explanation(&r, "m_call");
        common_checks(e, &r, &image, &prog, "m_call");
        assert_eq!(e.goal, "argument");
        assert!(e.what.contains("ext_a"), "{}", e.what);
        let x = input(e, "x");
        assert_eq!(sides(e), (x.wrapping_add(1), x.wrapping_add(2)), "{level}");

        // m_backdoor: the counterexample is the hidden key.
        let (r, image, prog) = run(&compile(&src, level, &["-DMUTANT=7"]), &src, &["m_backdoor"], 0);
        let e = explanation(&r, "m_backdoor");
        common_checks(e, &r, &image, &prog, "m_backdoor");
        assert_eq!(input(e, "key"), 0x5ec2e7, "{level}");
        assert_eq!(sides(e).1, 1, "{level}");

        // m_order: two calls exchanged; there is no pair of values, only the call sequence.
        let (r, image, prog) = run(&compile(&src, level, &["-DMUTANT=9"]), &src, &["m_order"], 0);
        let e = explanation(&r, "m_order");
        common_checks(e, &r, &image, &prog, "m_order");
        assert_eq!(e.goal, "call_sequence");
        assert!(e.what.contains("ext_a") && e.what.contains("ext_b"), "{}", e.what);

        // m_shift: arithmetic against logical shift.
        let (r, image, prog) = run(&compile(&src, level, &["-DMUTANT=10"]), &src, &["m_shift"], 0);
        let e = explanation(&r, "m_shift");
        common_checks(e, &r, &image, &prog, "m_shift");
        let x = input(e, "x");
        assert_eq!(sides(e), (((x as i32) >> 3) as u32, x >> 3), "{level}");
        let names = Names::new(&image, Some(&prog));
        let text = e.text(&names, Style::default());
        assert!(text.contains(">>s") && text.contains(">> 3"), "{text}");
    }
}

#[test]
fn loop_mutant_is_explained() {
    if !have_gcc() {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let src = corpus("mutants.c");
    let (r, image, prog) = run(&compile(&src, "-Os", &["-DMUTANT=4"]), &src, &["m_loop"], 0);
    let e = explanation(&r, "m_loop");
    common_checks(e, &r, &image, &prog, "m_loop");
    let x = input(e, "x");
    let sum = |n: u32| (0..n).fold(0u32, |s, i| s.wrapping_add(x >> i));
    assert_eq!(sides(e), (sum(8), sum(7)));
    // The whole report carries the explanation, and only for the function that failed.
    let json = check_json(&cverif::report::json(&r, &image, "mutants.o"));
    let funcs = json.get("functions").unwrap().arr();
    assert_eq!(funcs.len(), 1);
    assert_eq!(
        funcs[0].get("explanation").unwrap().get("goal").unwrap().str(),
        "return_value"
    );
}

#[test]
fn proved_functions_carry_no_detail() {
    if !have_gcc() {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let src = corpus("mutants.c");
    let (r, image, _) = run(&compile(&src, "-Os", &[]), &src, &[], 0);
    assert!(r.funcs.len() >= 8);
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}", f.name);
        assert!(f.detail.is_none(), "{}", f.name);
    }
    let json = cverif::report::json(&r, &image, "mutants.o");
    check_json(&json);
    assert!(!json.contains("\"explanation\""));
}

#[test]
fn bounded_results_name_the_limit() {
    if !have_gcc() {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let src = corpus("mutants.c");
    let obj = compile(&src, "-Os", &[]);
    let (obj2, src2) = (obj.clone(), src.clone());
    let (r, image) = std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let image = load(&obj2);
            let prog = cverif::c::parse_files(&[src2], &cverif::c::Options::for_image(&image)).expect("parse C");
            let mut opts = {
                let mut built = Options::default();
                built.jobs = 2;
                built.work_limit = 30_000;
                built.only = vec!["m_backdoor".into()];
                built
            };
            opts.limits.max_paths = 1;
            (verify(&prog, &image, &opts), image)
        })
        .unwrap()
        .join()
        .unwrap();
    let f = &r.funcs[0];
    assert!(matches!(f.status, Status::Bounded(_)), "{:?}", f.status);
    let e = f.detail.as_ref().unwrap().explanation.as_ref().unwrap();
    assert_eq!((e.outcome.as_str(), e.goal.as_str()), ("bounded", "limit"));
    assert_eq!(e.reason, "path limit");
    assert_eq!(e.induction, Some(false));
    let text = e.text(&Names::new(&image, None), Style::default());
    assert!(
        text.contains("limit:") && text.contains("path limit") && text.contains("induction"),
        "{text}"
    );
    let j = check_json(&e.json(&Names::new(&image, None)));
    assert_eq!(j.get("induction_attempted"), Some(&Json::Bool(false)));
}

#[test]
fn dump_summarises_every_path_of_both_sides() {
    if !have_gcc() {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let src = corpus("mutants.c");
    for level in ["-O1", "-Os"] {
        let obj = compile(&src, level, &[]);
        let (r, image, prog) = run(&obj, &src, &["m_call", "m_table", "m_store", "m_cmp", "m_order"], 16);
        let names = Names::new(&image, Some(&prog));
        let text = |func: &str| {
            let f = r.funcs.iter().find(|f| f.name == func).unwrap();
            assert_eq!(f.status, Status::Proved, "{func}");
            let d = f.detail.as_ref().unwrap_or_else(|| panic!("{func}: nothing dumped"));
            assert_eq!(
                d.paths.len(),
                f.paths + f.undefined_paths,
                "{func}: one summary per path"
            );
            for p in &d.paths {
                assert!(p.source.is_some() && p.binary.is_some(), "{func}: both sides");
            }
            d.dump_text(&names, Style::default())
        };
        // An external call with its argument and result, on both sides.
        let t = text("m_call");
        assert!(t.contains("path 1 of 1: proved"), "{t}");
        assert_eq!(t.matches("call #1 ext_a(").count(), 2, "{t}");
        assert!(t.contains("x + 1") && t.contains("ret(ext_a #1)"), "{t}");
        assert!(t.contains("source: mutants.c:") && t.contains("binary: 0x"), "{t}");
        // A table lookup through the symbol table.
        let t = text("m_table");
        assert!(t.contains("m_table_data[i & 3]"), "{t}");
        // A store through a pointer parameter.
        let t = text("m_store");
        assert_eq!(t.matches("store ").count(), 2, "{t}");
        assert!(t.contains("(p + 4)") && t.contains("\u{2190} v"), "{t}");
        // Two paths, each with its condition and where it was decided.
        let t = text("m_cmp");
        assert!(t.contains("path 2 of 2"), "{t}");
        assert!(t.contains("when:") && t.contains("[source mutants.c:"), "{t}");
        assert!(t.contains("return  1") && t.contains("return  2"), "{t}");
        // Calls in order.
        let t = text("m_order");
        let (a, b) = (t.find("call #1 ext_a").unwrap(), t.find("call #2 ext_b").unwrap());
        assert!(a < b, "{t}");
        // Nothing is collected unless asked for.
        let (r, _, _) = run(&obj, &src, &["m_call"], 0);
        assert!(r.funcs[0].detail.is_none());
    }
}

#[test]
fn binary_summary_keeps_completed_paths_at_the_term_limit() {
    // cmp r0, #0; beq done; 96 x adds r1, #1; done: bx lr.
    // The short path finishes before the other one reaches the cap (#234).
    let mut code = vec![0x00, 0x28, 95, 0xd0];
    code.extend([0x01, 0x31].repeat(96));
    code.extend([0x70, 0x47]);
    let image = Image::from_raw(&code, 0x1000, "00001000 T f\n").unwrap();
    let end = 0x1000 + code.len() as u32;
    let mut budget = Budget::default();
    budget.max_terms = 100;
    let (detail, partial) = binary::summarize(&image, 0x1000, end, &budget);
    assert!(partial);
    assert_eq!(detail.paths.len(), 1);
    assert_eq!(detail.paths[0].outcome, "returns");
    assert_eq!(detail.explanation.unwrap().outcome, "bounded");
    let text = binary::dump_binary(&image, "f", Style::default(), &budget).unwrap();
    assert!(text.contains("1 path, NOT ALL PATHS EXPLORED"), "{text}");
    assert!(text.contains("memory limit (100 term nodes)"), "{text}");

    // A limit during setup must not reuse the previous summary's notes.
    budget.max_terms = 1;
    let (detail, partial) = binary::summarize(&image, 0x1000, end, &budget);
    assert!(partial && detail.paths.is_empty());
    assert!(detail.explanation.unwrap().reason.contains("memory limit"));
    let (detail, partial) = binary::summarize(&image, 0x1000, end, &Budget::default());
    assert!(!partial && detail.explanation.is_none());
    assert_eq!(detail.paths.len(), 2);
}

#[test]
fn dump_binary_summarises_machine_code_alone() {
    if !have_gcc() {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let src = corpus("mutants.c");
    let image = std::sync::Arc::new(load(&compile(&src, "-Os", &[])));
    let budget = Budget::default();
    let text = |spec: &str| {
        let image = image.clone();
        let spec = spec.to_string();
        std::thread::Builder::new()
            .stack_size(32 << 20)
            .spawn(move || binary::dump_binary(&image, &spec, Style::default(), &budget))
            .unwrap()
            .join()
            .unwrap()
    };
    // Straight-line code: one path, r0 = r0 + r1.
    let t = text("m_add").unwrap();
    assert!(t.contains("<m_add>:") && t.contains("bx lr"), "{t}");
    assert!(t.contains("1 path") && !t.contains("NOT ALL"), "{t}");
    assert!(t.contains("return  r0 = r0 + r1"), "{t}");
    // A comparison: two paths with complementary signed conditions.
    let t = text("m_cmp").unwrap();
    assert!(t.contains("2 paths"), "{t}");
    assert!(t.contains("r0 = 1") && t.contains("r0 = 2"), "{t}");
    assert!(
        t.contains("<s") || t.contains(">=s") || t.contains("<=s") || t.contains(">s"),
        "{t}"
    );
    // A call is an event: its argument registers, and its result as a fresh value.
    let t = text("m_call").unwrap();
    assert!(t.contains("call #1 ext_a(r0 = r0 + 1"), "{t}");
    assert!(t.contains("ret(ext_a #1)"), "{t}");
    assert!(t.contains("; <ext_a>"), "the listing names the callee:\n{t}");
    // A store through a pointer register.
    let t = text("m_store").unwrap();
    assert!(
        t.contains("store") && t.contains("(r0 + 4)") && t.contains("\u{2190} r1"),
        "{t}"
    );
    // A read-only table is read through its symbol.
    let t = text("m_table").unwrap();
    assert!(t.contains("m_table_data"), "{t}");
    // By address and by range; errors for what does not exist.
    let f = image.func("m_cmp").unwrap();
    let by_addr = text(&format!("{:#x}", f.addr)).unwrap();
    assert!(by_addr.contains("2 paths"), "{by_addr}");
    let by_range = text(&format!("{:x}-{:x}", f.addr, f.addr + f.size)).unwrap();
    assert!(by_range.contains("2 paths"), "{by_range}");
    assert!(text("no_such_function").is_err());
    // A path limit is reported, not hidden.
    let image2 = image.clone();
    let (detail, partial) = std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let f = image2.func("m_cmp").unwrap();
            let budget = {
                let mut built = Budget::default();
                built.max_paths = 1;
                built
            };
            binary::summarize(&image2, f.addr, f.addr + f.size, &budget)
        })
        .unwrap()
        .join()
        .unwrap();
    assert!(partial);
    assert_eq!(detail.paths.len(), 1);
}

#[test]
fn listing_agrees_with_objdump() {
    if !have_gcc() {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let Ok(out) = Command::new("arm-none-eabi-objdump").arg("--version").output() else {
        eprintln!("skipping: arm-none-eabi-objdump not installed");
        return;
    };
    assert!(out.status.success());
    let src = corpus("mutants.c");
    for level in ["-O1", "-Os", "-O2"] {
        let obj = compile(&src, level, &[]);
        let image = load(&obj);
        let out = Command::new("arm-none-eabi-objdump")
            .args(["-d", "--no-show-raw-insn"])
            .arg(&obj)
            .output()
            .expect("run objdump");
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        // objdump: "00000000 <name>:" then "   0:\tadds\tr0, r0, r1".
        let mut theirs: Vec<(String, Vec<(u32, String)>)> = Vec::new();
        for line in text.lines() {
            if let Some(name) = line.strip_suffix(">:").and_then(|l| l.split('<').nth(1)) {
                theirs.push((name.to_string(), Vec::new()));
            } else if let Some((addr, rest)) = line.split_once(":\t")
                && let Ok(a) = u32::from_str_radix(addr.trim(), 16)
                && let Some(f) = theirs.last_mut()
            {
                let mnemonic = rest.split_whitespace().next().unwrap_or("").to_string();
                f.1.push((a, mnemonic));
            }
        }
        let (mut total, mut same) = (0, 0);
        for (name, insns) in &theirs {
            let Some(f) = image.func(name) else { continue };
            let base = insns.first().map_or(0, |i| i.0);
            let ours = binary::disassemble(&image, f.addr, f.addr + f.size);
            let code: Vec<&(u32, String)> = insns
                .iter()
                .filter(|i| i.0 - base < f.size && !i.1.starts_with('.'))
                .collect();
            let ours: Vec<_> = ours.iter().filter(|l| !l.text.starts_with('.')).collect();
            assert_eq!(ours.len(), code.len(), "{level} {name}: number of instructions");
            for (o, t) in ours.iter().zip(&code) {
                assert_eq!(o.addr - f.addr, t.0 - base, "{level} {name}: instruction boundaries");
                total += 1;
                // Mnemonics differ in suffixes (`.n`, `s`) and aliases (`nop`); most agree on the stem.
                let stem = |s: &str| s.split('.').next().unwrap_or(s).chars().take(2).collect::<String>();
                if stem(o.text.split_whitespace().next().unwrap_or("")) == stem(&t.1) {
                    same += 1;
                }
            }
        }
        assert!(total > 30, "{level}: only {total} instructions compared");
        assert!(same * 10 >= total * 9, "{level}: {same} of {total} mnemonics agree");
    }
}
