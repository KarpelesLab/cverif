//! Independent checker for the SAT solver's UNSAT answers.
//!
//! With proof logging on (`Solver::enable_proof`), the solver in [`crate::sat`] records
//! every clause it is given and every clause it derives in a [`Trace`].  A derived clause
//! carries *hints* in the style of LRAT: the identifiers of earlier clauses which, once the
//! negation of the derived clause is assumed, each become unit in turn under unit
//! propagation, the last one becoming false (reverse unit propagation, RUP).  An UNSAT
//! answer under assumptions `a1 .. an` names one clause of the trace; it is certified when
//! that clause was checked and every literal of it is the negation of an assumption, since
//! the clause then says that the assumptions cannot all hold.
//!
//! This module shares nothing with the solver but the data: literals are the solver's
//! encoding (`2 * variable + negated`), read through `Lit.0`.  It trusts nothing the
//! solver says beyond `Input` steps, which are the clauses the encoding added, recorded
//! verbatim on entry to `Solver::add_clause` before any processing.  Every other clause
//! must be checked before it can be used.  Deleting clauses is always sound.
//!
//! Clause identifiers are consecutive: the first step defines clause 1 and every `Input`
//! or `Derive` step the next one.  A hint therefore always names an earlier clause, so no
//! clause can be justified, directly or not, by itself.
//!
//! The checker is kept deliberately small; it is the part of the prover a reviewer has to
//! trust (together with the bit-blasting encoding, which it does not cover).

use crate::sat::Lit;

/// One step of a clausal proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<'a> {
    /// A clause of the problem, exactly as the encoding added it.
    Input { id: u64, lits: &'a [Lit] },
    /// A clause claimed to follow by unit propagation through the `hints`, in order.
    Derive { id: u64, lits: &'a [Lit], hints: &'a [u64] },
    /// A clause that is no longer needed.
    Delete { id: u64 },
}

/// Kind and sizes of one step of a [`Trace`]; its literals and hints follow those of the
/// steps before it in `Trace::lits` and `Trace::hints`.
#[derive(Clone, Copy, Debug)]
enum Op {
    Input { id: u64, lits: u32 },
    Derive { id: u64, lits: u32, hints: u32 },
    Delete { id: u64 },
}

/// A sequence of steps, stored without an allocation per step.
#[derive(Clone, Debug, Default)]
pub struct Trace {
    ops: Vec<Op>,
    lits: Vec<Lit>,
    hints: Vec<u64>,
}

impl Trace {
    pub fn push(&mut self, step: Step) {
        let n = |x: usize| u32::try_from(x).expect("clause too long");
        match step {
            Step::Input { id, lits } => {
                self.ops.push(Op::Input {
                    id,
                    lits: n(lits.len()),
                });
                self.lits.extend_from_slice(lits);
            }
            Step::Derive { id, lits, hints } => {
                self.ops.push(Op::Derive {
                    id,
                    lits: n(lits.len()),
                    hints: n(hints.len()),
                });
                self.lits.extend_from_slice(lits);
                self.hints.extend_from_slice(hints);
            }
            Step::Delete { id } => self.ops.push(Op::Delete { id }),
        }
    }

    pub fn len(&self) -> usize {
        self.ops.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    /// The steps, in order.
    pub fn steps(&self) -> impl Iterator<Item = Step<'_>> {
        let (mut l, mut h) = (0usize, 0usize);
        self.ops.iter().map(move |op| match *op {
            Op::Input { id, lits } => {
                l += lits as usize;
                Step::Input {
                    id,
                    lits: &self.lits[l - lits as usize..l],
                }
            }
            Op::Derive { id, lits, hints } => {
                l += lits as usize;
                h += hints as usize;
                Step::Derive {
                    id,
                    lits: &self.lits[l - lits as usize..l],
                    hints: &self.hints[h - hints as usize..h],
                }
            }
            Op::Delete { id } => Step::Delete { id },
        })
    }
}

/// Literal values in the checker's assignment.
const UNSET: u8 = 0;
const TRUE: u8 = 1;
const FALSE: u8 = 2;

/// Marks a deleted clause in `Checker::index`.
const GONE: (usize, usize) = (usize::MAX, 0);

/// The clauses checked so far.
pub struct Checker {
    /// Literals of the live clauses, one after the other.
    lits: Vec<Lit>,
    /// For clause `id`: its range in `lits`, or `GONE`.  Entry 0 is unused.
    index: Vec<(usize, usize)>,
    /// Number of entries of `lits` that belong to deleted clauses.
    garbage: usize,
    /// Value of each literal code (index `Lit.0`); all `UNSET` between checks.
    value: Vec<u8>,
    /// Literal codes set during the current check, to undo afterwards.
    set: Vec<u32>,
    /// Steps processed (statistics).
    pub steps: u64,
}

impl Default for Checker {
    fn default() -> Checker {
        Checker::new()
    }
}

impl Checker {
    pub fn new() -> Checker {
        Checker {
            lits: Vec::new(),
            index: vec![GONE],
            garbage: 0,
            value: Vec::new(),
            set: Vec::new(),
            steps: 0,
        }
    }

    /// Process every step of a trace, stopping at the first error.
    pub fn check(&mut self, trace: &Trace) -> Result<(), String> {
        trace.steps().try_for_each(|s| self.step(s))
    }

    /// Process one step.
    pub fn step(&mut self, step: Step) -> Result<(), String> {
        self.steps += 1;
        match step {
            Step::Input { id, lits } => self.add(id, lits),
            Step::Derive { id, lits, hints } => {
                self.rup(lits, hints).map_err(|e| format!("clause {id}: {e}"))?;
                self.add(id, lits)
            }
            Step::Delete { id } => {
                let (_, len) = self.clause_range(id).ok_or(format!("deleting unknown clause {id}"))?;
                self.index[id as usize] = GONE;
                self.garbage += len;
                if self.garbage > 1 << 16 && self.garbage > self.lits.len() / 2 {
                    self.compact();
                }
                Ok(())
            }
        }
    }

    /// Record clause `id`, which must be the next identifier.
    fn add(&mut self, id: u64, lits: &[Lit]) -> Result<(), String> {
        if id != self.index.len() as u64 {
            return Err(format!("clause {id} out of sequence (expected {})", self.index.len()));
        }
        self.index.push((self.lits.len(), lits.len()));
        self.lits.extend_from_slice(lits);
        Ok(())
    }

    fn clause_range(&self, id: u64) -> Option<(usize, usize)> {
        let r = *self.index.get(usize::try_from(id).ok()?)?;
        (r != GONE).then_some(r)
    }

    /// The literals of a live clause.
    fn clause(&self, id: u64) -> Option<&[Lit]> {
        let (start, len) = self.clause_range(id)?;
        Some(&self.lits[start..start + len])
    }

    /// Drop the literals of deleted clauses.
    fn compact(&mut self) {
        let mut lits = Vec::with_capacity(self.lits.len() - self.garbage);
        for r in self.index.iter_mut().filter(|r| **r != GONE) {
            let start = lits.len();
            lits.extend_from_slice(&self.lits[r.0..r.0 + r.1]);
            r.0 = start;
        }
        self.lits = lits;
        self.garbage = 0;
    }

    /// Is the answer "UNSAT under `assumptions`" justified by clause `id`?  It is when the
    /// clause has been checked and each of its literals is the negation of an assumption.
    pub fn check_unsat(&self, assumptions: &[Lit], id: u64) -> Result<(), String> {
        let clause = self.clause(id).ok_or(format!("final clause {id} is unknown"))?;
        for l in clause {
            if !assumptions.iter().any(|a| a.0 == l.0 ^ 1) {
                return Err(format!(
                    "final clause {id} has literal {}, not the negation of an assumption",
                    l.0
                ));
            }
        }
        Ok(())
    }

    fn val(&self, l: u32) -> u8 {
        self.value.get(l as usize).copied().unwrap_or(UNSET)
    }

    /// Make literal `l` true (and its negation false).
    fn assign(&mut self, l: u32) {
        let need = (l as usize | 1) + 1;
        if self.value.len() < need {
            self.value.resize(need, UNSET);
        }
        self.value[l as usize] = TRUE;
        self.value[(l ^ 1) as usize] = FALSE;
        self.set.push(l);
    }

    /// Reverse unit propagation along the hints: assume every literal of `lits` false, then
    /// each hint must be unit (one literal unset, the others false; it is set true) until
    /// one has every literal false.
    fn rup(&mut self, lits: &[Lit], hints: &[u64]) -> Result<(), String> {
        let result = self.rup_inner(lits, hints);
        for l in self.set.drain(..) {
            self.value[l as usize] = UNSET;
            self.value[(l ^ 1) as usize] = UNSET;
        }
        result
    }

    fn rup_inner(&mut self, lits: &[Lit], hints: &[u64]) -> Result<(), String> {
        for l in lits {
            match self.val(l.0) {
                // Already false: a repeated literal.
                FALSE => {}
                // Made true by its negation earlier in the clause: a tautology.
                TRUE => return Ok(()),
                _ => self.assign(l.0 ^ 1),
            }
        }
        for &h in hints {
            let (start, len) = self.clause_range(h).ok_or(format!("hint {h} is unknown"))?;
            let mut unit = None;
            for k in start..start + len {
                let l = self.lits[k].0;
                match self.val(l) {
                    FALSE => {}
                    TRUE => return Err(format!("hint {h} is satisfied")),
                    _ if unit.is_none() || unit == Some(l) => unit = Some(l),
                    _ => return Err(format!("hint {h} is not unit")),
                }
            }
            match unit {
                None => return Ok(()),
                Some(l) => self.assign(l),
            }
        }
        Err("the hints end without a conflict".into())
    }
}
