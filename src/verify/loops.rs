//! Loops whose trip count depends on the input, proved by induction.
//!
//! Path-by-path exploration can only cover a loop up to some number of iterations.  This module
//! instead pairs a loop of the source with a loop of the machine code at a *cut point* (a block
//! of the source, an address of the binary) and proves a simulation relation there:
//!
//! * **base** — on every path from the function entry, when both sides first arrive at the cut
//!   point the relation holds;
//! * **step** — started at the cut point in *any* state satisfying the relation, both sides
//!   either leave the function with equal results or arrive at the cut point again with the
//!   relation holding, having performed the same observable events in between.
//!
//! Together these cover every execution with any number of iterations.  The relation is a
//! conjunction of simple facts guessed from one concrete path through the loop — a location
//! keeps the value it had on arrival, a machine location equals a source variable, or is a
//! linear function of one — and weakened until it is inductive: a fact that fails in the base
//! or the step is dropped and everything is checked again.  Whatever no fact constrains is
//! replaced by a fresh unknown at the start of the step, so the step really covers every state
//! the relation admits.  Any difficulty makes the attempt fail, leaving the function to the
//! bounded exploration; nothing found here is ever reported as a difference.
//!
//! # Dispatch loops
//!
//! A loop whose body is a `switch` or an if-chain of independent arms, each going back to the
//! head (an interpreter, a lexer, a scanner over a format string) is the same proof: the step
//! from the head is one segment per arm, and the arms are the paths of the step.  Nothing is
//! assumed about an arm that is not proved: the function is PROVED only when every path of
//! the step from every cut arrives or leaves correctly, and no credit is given for a part of
//! the arms (a relation that only some arms preserve is not a relation, so "the arms proved"
//! would be proved from states the others may never produce).  Three things make it work:
//!
//! * **All the candidates of a location at once.**  The one path the relation is guessed from
//!   goes through one or two arms, and what those arms leave alone looks constant, or equal
//!   to something it is unrelated to.  Every candidate still standing is part of the relation:
//!   the step starts from states that satisfy them all and each arrival is asked for each of
//!   them, so a round removes exactly the candidates some path breaks.  (Tried one after the
//!   other instead, a wrong candidate lets the step start in states no execution reaches, and
//!   right candidates of other locations are refuted there.)  A path of the step that fails
//!   outright (a mismatch, a solver that gives up) while candidates are still being refuted
//!   proves nothing either way, since it may start from such a state: the failure is reported
//!   only if it is still there in the round that refutes nothing.
//! * **Cuts from a path prefix.**  Guessing wants a path that reaches the loop and goes round
//!   it twice.  In a large function no *whole* path of that kind is found within the budget
//!   (it would also have to leave the loop and reach a return), so when that search fails the
//!   source is run until it has arrived twice at a loop head and the machine code until its
//!   first backward jump after the same events (`SegCtl::prefix`).  Such a run proves nothing
//!   and nothing is concluded from it but where to cut and what to guess.
//! * **Ranges of state variables.**  A variable only ever given constants stays within them
//!   (`constant_ranges`); compilers thread the jumps between the arms of a state machine and
//!   keep in a register only the values the arms store.  As every fact, proved or dropped.
//!   Likewise a flag word only given constants or having constant bits set has no other bit
//!   (`flag_masks`).
//!
//! The source side decides a `switch` of more than four ordered cases by halving, so an arm is
//! a path of depth log2(cases), not of depth cases.
//!
//! A loop that no path explored beforehand goes round (one inside an arm of a dispatch loop)
//! gets its cut point while the attempt runs, when a path of the base case or of a step goes
//! round it (`Lazy`); the stage that cuts at path prefixes leaves inner loops to that.
//!
//! A loop that calls a function that may return twice (a bytecode interpreter inside its
//! exception region) is proved like any other, with what the second return needs: see
//! `verify::RtPath`.
//!
//! An interpreter's loops nest in a way of their own: the `for (;;)` that re-arms its
//! exception region around a label the handler jumps back to, the dispatch `for (;;)` around
//! the label its opcodes jump back to.  The compiler makes one head of each pair, so a loop
//! all of whose cycles go through the head of a loop inside it gets no cut point of its own
//! (`cycles_cut`), and a cut block is one that every cycle of its loop goes through.  The arms
//! of the dispatch may lie before it in the binary, an arm jumping back to a block of its own
//! that jumps forward to the dispatch: the prefix of such a loop is run on past that jump
//! (`explore_prefix`).  The dispatch may have two heads (one per register the opcode's
//! address arrives in), one running straight into the other: a step in which the binary goes
//! round through the other head gets it as a cut point, which replaces the first
//! (`Lazy::add_copy`).  An exception handler is a long body: a path of an attempt that runs
//! out of depth without going round a loop is explored again deeper, up to `DEPTH_MAX`.
//!
//! # Loops inside a followed callee
//!
//! Where the binary has a callee inline, the source is followed into it and its loop is the
//! function's.  A cut point there is a block of the callee together with the calls that lead
//! to it (`Chains`, `c::exec::Site`): the source stops at it only in an activation made by
//! exactly those calls.  The relation's source locations are the locals of every activation
//! on that call stack, so the callers' state is carried across the loop head like the
//! callee's, and locals of any of them may be visible to external code (`exposed`).  The
//! activations of a cut point's call stack name their locals after it (see
//! `CExec::run_segment`), so that every arrival sees the same objects.  The step starts with
//! those activations made again (`CExec::resume_at`). Where the source runs on past a cut
//! to finish an unrolled loop's remainder, it keeps the live activations instead, checking
//! every call site against the chain. In both cases, when the callee returns its caller goes on
//! with the operation of the call, done again with the call's value in its place.  That is
//! the source's behaviour only if nothing else of the operation was done before the call, so
//! the calls followed are those whose value is converted, tested against a constant, returned
//! or stored in a local (`c::exec::resumable`), and a resumed operation that does not take the
//! value fails the attempt.  A call may also be in the right operand of `&&` or `||` (`*s &&
//! strchr(set, *s)`): the left one was evaluated before the call and decided that the right
//! one is, so the resumed operation takes the right one's value without evaluating the left
//! one again.  The facts guessed include the callers' comparisons, evaluated
//! among their own locals.  A function with loops of its own is tried with cut points chosen
//! beforehand in those alone first (its callees' loops get theirs only as the attempt goes
//! round them, see `Lazy`), then with its callees' loops as well, the
//! cut points of all of them together before any alone (one of two nested loops cannot be
//! proved without a cut point in the other).  Where the test of each of its own loops calls
//! such a function first (`while ((e = iter_next(d, &cur)) != NULL)`), the callees' loops
//! alone come before all of those: the compiler makes one loop of the two, whose head is the
//! callee's, and every cycle of the own loop goes round it.  Discovery's trials of a source function at
//! addresses that may be another function's cut only the function's own loops
//! (`verify::trying`).
//!
//! # Copies of a loop head
//!
//! A compiler may make several copies of a loop's head (one per way into the loop: a loop
//! rotated differently on each, a test duplicated by jump threading).  A block of the source
//! then has several cut points, one per address, each with its own relation; the invariant at
//! the block is their disjunction.  The base case and every step must arrive at a pair
//! (block, address) that is a cut point, and satisfy that cut point's relation: by induction
//! every arrival of an execution satisfies the relation of the copy it is at.  The relations
//! are guessed from the arrivals at each copy (taken in order with the source's arrivals,
//! `build_cut`), from one explored path through several copies (`group_plans`) or from a
//! second path that goes through another copy than the first.
//!
//! One loop of the source may also be two loops of the binary, one inside the other: gcc
//! -O2 gives the iterations that only skip (an empty slot of a hash table) a small loop of
//! their own that avoids the head of the loop around it.  A loop cut while an attempt runs
//! is then paired first with an address every cycle of the binary passes, read from its
//! control flow (see `flow` and `Lazy::through_every_cycle`), its relation guessed from a
//! path that skips between the two arrivals; a choice of where to cut like the others.
//!
//! # Copies of a loop head entered by jumps
//!
//! gcc -O2 threads the jumps from the end of the arms of a loop's body into a copy of the
//! loop's test, after which the binary goes on with the next iteration where the test leads,
//! often into the middle of code that an iteration started elsewhere also runs through.  The
//! boundary of the source's iterations is then not an address but a way into one: the branch
//! of the binary's own loop test (`mov r3, r1; cmp r3, #93; bne 36` at the end of one arm,
//! where the arm that falls through to `36` is half-way through its iteration).  A cut point
//! may therefore count only the arrivals at its address by given instructions (`Cut::m_from`,
//! `Machine::cut_from`); an arrival by any other way is not an arrival, the segment goes on.
//!
//! This is sound for the same reason as a cut point of any kind: where a segment ends is a
//! choice of the proof, not a property of the program.  Every path of the base case and of
//! every step still has to end at a counted arrival with the relation of that cut point
//! holding, or leave the function with the same results as the source; a path that passes an
//! address without the arrival counting is explored on like any other (and a path that never
//! arrives runs out of depth, which fails the attempt).  The step from such a cut point starts
//! from every state of the machine at the address that the relation admits: how the binary got
//! there is not part of its state (the instruction before is not a register; an arrival in an
//! IT block is never counted, so ITSTATE is clear at every one).  So every execution is cut
//! into segments at the arrivals that count, each covered by a path of the base case or of a
//! step, exactly as with cut points that count every arrival.  Which arrival the instruction
//! before is taken from is the machine's own record of the path (none after a region whose
//! two sides were run at once, where it is one of two: no such arrival counts).
//!
//! Such copies are found while an attempt runs (`Lazy::add_copy`): where the source stopped
//! at a cut point and the binary went on, the first conditional branch of the binary on the
//! condition of the source's last branch (the same term: the loop test reads the same byte on
//! both sides; or a test that decides it, `c == 39` taken for `c != 0`) is where the binary
//! made its own loop test.  (Of the source's branches only those on conditions it had not
//! decided before on the path count: the binary may have made its test of one it had at that
//! earlier place.)  The binary may make the other tests of the source's iteration after it
//! (gcc tests the loop's next character before the look-ahead of a `'''`): the copy follows
//! its branches on the other conditions of the iteration, then its jumps and its branches on
//! what the path had decided, up to its first branch on something new, the next iteration's
//! (`Machine::watch_cond`).  Where it went on from there, by that way, is the copy, and only
//! the arrivals by that way count there (an address a jump enters at an iteration's end may
//! be one another iteration reaches half-way); failing that, the target of its first
//! backward jump, where every arrival counts.  Each way into an address has a cut point of
//! its own, with its own relation (the arms of a state machine each jump to the loop's test
//! with the state kept their own way).  The relation is guessed from one arrival, with what the
//! binary may know of the next characters (`deref_facts`) among the guesses.  As every cut
//! point added, it is only a guess, checked like the others.
//!
//! Where a copy is missing, the binary passes it without the arrival counting and arrives an
//! iteration or more after the source, which refutes relations that hold: an arrival that
//! refutes something after the binary went round a loop of its own past its loop test gets
//! the copy added instead, and in a round that added a copy what the arrivals refuted is
//! forgotten, the next round checking the relation again.  A copy that is no boundary after
//! all (where the binary went, the source may be at one place or another, as the binary has
//! yet to test what decides it) loses every tie to the source and poisons the steps from it:
//! it is retired, one per round, and may come back, twice at most, guessed from another path.
//! None of this is more than a choice of cut points: only a round that
//! changes nothing proves anything, every path of it arriving with the relation holding.
//!
//! # Segments that end where the binary has made the source's decisions
//!
//! Copies placed that way still land where the binary has yet to test what decides where
//! the source is (a quote skipped or not, depending on a state the copy's path knew), or one
//! iteration too far (a look-ahead read that the next iteration makes again).  So once an
//! attempt at the function's own loops, whose bodies branch on more than their tests (the
//! arms of a scanner), has a copy entered by given ways, its segments end by a rule of their
//! own
//! (`SegCtl::dyn_copies`). Where the cut points do not share a loop, only the blocks with
//! copies use this rule. The source runs to its cut point as always, noting the literals
//! of the conditions it decided on the way that the path had not decided before
//! (`CExec::iter_lits`: its branches, the left operands of `&&` and `||`, `?:`, and of a
//! `switch` the case taken, or for the default that the value is none of the cases');
//! the binary then runs until it has made each of them (`Machine::need`): a conditional
//! branch on the same condition, or branches on the same value with constants whose
//! outcomes together leave only values that satisfy it (`c == 39` says `c != 0`; `c != 93`
//! and `c < 94` say `c < 93`).  Its segment ends at the first block it enters after that,
//! by a branch or a jump: the arrival is at the copy (the source's block, that address,
//! that way in), whose cut point is added with a relation guessed from that arrival
//! (`Lazy::add_dyn`) when there is none yet.  No other arrival at a cut address counts.
//!
//! This is sound as every choice of where segments end is: the rule is a function of what
//! the path did in the segment (the source runs its segment first, then the binary), so it
//! cuts every execution into segments, each covered by a path of the base case or of a
//! step, and every path still has to end at an arrival whose cut point's relation holds,
//! or leave the function as the source does.  The step from a copy starts from every state
//! of the binary at its address that the relation admits (the way in is not part of the
//! state: an arrival is never inside an IT block, which a branch ends), and the binary
//! executes at least one instruction before its segment can end there.  A binary that never
//! makes a decision the source made runs on until the path runs out of depth, which fails
//! the attempt.
//!
//! In such an attempt, where the source leaves the function in a segment, no arrival of the
//! binary at a cut address counts either (`SegCtl::pass_on_return`): it has to leave as
//! well, with the same result.  A choice of where segments end like the others.
//!
//! An attempt is made this way first, with at most two thirds of what is left of the budget
//! once it has a copy; where it fails, it is made again from the same cut points with the
//! copies' arrivals counted by their ways in alone (`attempt`).
//!
//! # One loop of the source, several of the binary
//!
//! gcc -O2 may split one loop of the source into several of the binary that share code:
//! MicroPython's `mp_obj_int_formatted` has one digit loop with a separator test in it; the
//! binary has one loop for the digits without separators and one for those with, the code
//! of a digit above 9 shared by both and branching back on the separator into either.  No
//! address of the binary is passed by every cycle: a cut point at one of them alone leaves
//! a cycle that never arrives, which the base case or the step goes round until it runs out
//! of budget.  One block of the source then has as many cut points as the binary has places
//! where an iteration of it ends, each with its own relation, found the way copies of a loop
//! head are: the segments from that block end where the binary has made the source's
//! decisions (see above), at the first block it enters after that which lies on a cycle of
//! the function (`flow::acyclic`; an iteration the compiler peeled off the front of the loop
//! is no place an iteration ends), and the copy found there gets its cut point
//! (`Lazy::add_dyn`).  So one cut point of the source is paired with a set of the binary's,
//! one per way the binary's loops come back round, every cycle of the binary passing one.
//!
//! Where a cut point's address is one that some cycle of its part of the binary avoids, no
//! address of that part being passed by every cycle (`flow::cycle_avoids`), its loop of the
//! source has no loop inside it (`split_loop`), and a path of the base case failed with the
//! source stopped at its block and the binary gone on round a loop of its own (`CopyMiss`),
//! the attempt that failed is made once more so, with all that is left of the budget and
//! before any other (`attempt`): the segments from that block end
//! by the rule above, whatever the other loops' do (`SegCtl::dyn_copies` names the blocks),
//! and the cut point the pairing chose is retired, its block staying where the source stops
//! (a marker): no step starts from its address, which may lie half-way through an iteration,
//! and no arrival is taken there but by the rule.  The pairings of such a loop are tried
//! with a block that every cycle of the source passes, where the arms of the body join,
//! first (`split_order`): the binary has its copies of the iteration's end right after the
//! arms' decisions.  Where the cut points of several blocks are paired with different
//! numbers of the source's arrivals (a peeled first iteration), the base case stops the
//! source at each block's own (`CExec::cut_leads`).  A decision the binary makes on the same
//! value as the source but not in the same words (`c >= 10` signed in the source, unsigned
//! in the binary, on a remainder below 2^31) counts as made where the binary's decisions and
//! what held at the start of the segment imply the source's (a question to the prover).
//!
//! This is sound as every choice of where segments end is: the rule is a function of the
//! path (where the source stopped, what the binary decided, the code's own cycles), so it
//! cuts every execution into segments, each covered by a path of the base case or of a
//! step; every path still has to end at a cut point that is not retired with its relation
//! holding, or leave the function as the source does.  A retired cut point is neither a
//! start nor an arrival, so nothing is assumed of it.
//!
//! # Cells the binary stores late
//!
//! A compiler may keep a variable of memory in a register across a loop and store it only
//! later (gcc -O2's store sinking, or a store before the loop dropped because the loop
//! stores the cell again before anything reads it), where the source stores it at every
//! iteration.  At the loop head the source's cell then holds a value the binary has in a
//! register while its own cell still holds an older one: world memory differs there.  The
//! relation may therefore leave some cells of world memory free on the binary's side
//! (`Cut::held`): at an arrival, every byte either side wrote is compared but those of the
//! held cells (`compare_world_besides`), and the step starts with the binary's held cells
//! holding fresh unknowns, the source's holding what world memory holds.  What the binary
//! keeps in their place (the register) is related to the source's cell by the facts
//! guessed as always: a machine location holding the value of an expression of the source
//! that reads the cell (`Cand::Val`), proved by the base case and the step like any other.
//!
//! This is sound because it only weakens the relation, and the comparisons that matter are
//! untouched.  The relation now says "world memory is the same on both sides except, perhaps,
//! in the binary's held cells": every arrival of the base case and of the step is checked
//! for exactly that, and the step starts from every state that satisfies it, since a fresh
//! unknown stands for any contents of the binary's cell.  The induction is then the usual
//! one.  What external code can see is compared at its events, none of which knows of held
//! cells: a call (whose callee may read the cell), a return, a trap compare all of world
//! memory (`compare_world`), so the binary has to have stored the right value by then, on
//! every path of the step.  A read of the cell by the binary itself before it stores it
//! (directly, or through a pointer that may point there) reads the unknown, from which it
//! cannot compute what the source does: the step fails, or the read value is one the
//! relation says nothing about, which needs nothing.  A store of either side that may
//! overlap a held cell without being exactly it is compared where it is apart from every
//! held cell where it is proved to be apart or exactly one of them, and wherever it lands
//! otherwise (a byte stored through a pointer that may point into the word the binary
//! keeps in a register): comparing its bytes inside a held cell only asks more of the
//! arrival, never less.
//!
//! A held cell is named by its address, a term, that must mean the same address at every
//! arrival of an execution: it is built from the function's inputs (the registers it was
//! entered with, loads of world memory as it was at entry at addresses of those) and from
//! the values calls returned on the path from the entry (`ret…`, without the suffix of a
//! step's segment: the step's own calls name theirs apart, `Ctx::event_sym`).  A symbol of a
//! call is then a constant of the execution, the same at every arrival: of one execution, the
//! base case shows that its first arrival satisfies the relation for the value the call
//! returned there, and the step, proved for every value of the symbol, that the relation
//! with that value is kept.  (On a path of the base case that made no such call, the symbol
//! is free and the arrival is checked for all its values, which is no weaker.)  The cells are
//! guessed where an arrival finds world memory different, the binary's cell not stored in
//! the segment and a register of the binary holding the source's value or one computed
//! from the cell (`may_hold`; in a step, only while the round has refuted nothing), at most
//! `HELD_MAX` of them, the round being run again with them as with every relation that
//! grows.  These conditions only choose where to weaken; they carry no part of the
//! argument above.  Never in an attempt
//! that keeps world memory as it was (`Cut::world_same`), nor for constant time (where the
//! binary's cell would have to be known public or secret).
//!
//! A loop that writes world memory may still keep a cell set from the function's inputs.
//! Where both sides' sampled arrivals agree on such a store, the step starts with those
//! bytes in both memories and fresh memory everywhere else. The base case and each step
//! prove the cell's value at every arrival. A refuted cell is dropped and the round rerun.
//!
//! # What is assumed rather than guessed
//!
//! Every fact of the relation is a guess that the base case and the step must prove, so a
//! wrong or lucky guess costs a proof, never soundness.  Three things are not of that kind:
//!
//! * **Locals visible to external code.**  A cut point carries the set of locals whose address
//!   external code has seen at some arrival, each with its place in the binary's frame, and
//!   the step starts with all of them exposed and bound (source object and frame cells are the
//!   same memory).  At an arrival where one of them is not exposed yet this is an
//!   over-approximation on both sides at once: more pointers may alias the object than can,
//!   so the step covers more states than occur.  Binding early is the choice of the address
//!   of a source object, which the source's behaviour does not depend on beyond what it
//!   assumed about that address (`can_bind` checks that the choice contradicts none of it);
//!   the step then has to show that the binary passes exactly that address at every call, as
//!   the first call of an ordinary path does, and that the place is aligned.  An arrival with
//!   the object bound elsewhere fails the attempt.  Objects of dynamic size (variable-length
//!   arrays, `alloca` blocks) live at a cut point are carried in a relation of their own,
//!   exposed or not: see `DynCut`.
//!   Unknown values of the start state are marked as possibly pointing into exposed objects.
//! * **Bytes the source never wrote.**  A frame cell of an exposed local "holds the object's
//!   bytes" also where the source's bytes are indeterminate: the step then starts with the
//!   source's byte equal to whatever the cell holds.  An indeterminate byte may be any value,
//!   this one included, and the binary only has to behave as the source may.
//! * **Stale stack addresses.**  A register that holds a stack address at some arrival and
//!   that no fact describes starts the step as an unknown that is *not* treated as a pointer
//!   into the frame.  That is harmless only if the value is never used, so every path of the
//!   step is checked: the code must write the register before reading it, and before any call
//!   that could read it as an argument.  (Returned in r0, or left in a callee-saved register
//!   at the return, the unknown fails the ordinary comparisons.)

use super::*;
use crate::c::ast::{BinOp, Body, EK, Expr, Term, Type};
use crate::c::exec::{CHAIN_SHIFT, CutSnap, PENDING, Site, UNROLLED, cut_chain};
use crate::sym::OrderTurn;
use crate::term::Node;
use crate::thumb::exec::MachSnap;
use std::collections::BTreeMap;

mod flow;
pub(super) mod joins;
mod search;

/// The solver a sample runs with (see `joins`, `search`): not the function's, which holds
/// the circuits of every term it was asked about and makes each question pay for
/// propagating through them, but one of the samples' own, kept from one sample to the next
/// (`Ctx::sample_prover`): the samples go along the same paths and ask the same questions,
/// which it answers from what it found before.  Nothing a sample asks is part of a proof.
fn sample_prover(ctx: &mut Ctx) -> crate::bv::Prover {
    let mut own = match ctx.sample_prover.take() {
        Some(p) => *p,
        None => crate::bv::Prover::configured(false, false),
    };
    own.take_rom(&mut ctx.prover);
    own.budget = joins::SAMPLE_CONFLICTS;
    own
}

/// Back from a sample: `own` (see `sample_prover`) is kept for the next one, unless it grew
/// past its cap (and could only answer "unknown" from then on), and its effort since its
/// counters read `since` counts as the function's.
fn keep_sample_prover(ctx: &mut Ctx, mut own: crate::bv::Prover, since: (u64, u64, u64, u64)) {
    ctx.prover.take_rom(&mut own);
    ctx.prover.absorb_since(&own, since);
    if !own.overflowed() {
        ctx.sample_prover = Some(Box::new(own));
    }
}

/// Coverage established by a successful proof.
#[derive(Default)]
pub(super) struct Proof {
    pub cov: Vec<u32>,
    pub bytes: Vec<(u32, u8)>,
    pub paths: usize,
}

/// Why no proof by induction was found: a short stable code for the kind of obstacle and the
/// detail of the attempt that got furthest.
#[derive(Clone, Debug)]
pub(super) struct Failure {
    pub code: &'static str,
    pub detail: String,
    /// How far the attempt got; of several attempts the furthest is reported.
    rank: u8,
}

impl Failure {
    fn new(code: &'static str, detail: impl Into<String>, rank: u8) -> Failure {
        Failure {
            code,
            detail: detail.into(),
            rank,
        }
    }

    /// The induction was abandoned for a path from the entry on which the two sides call
    /// different functions (see `verify::run_seg`).
    pub(super) fn calls_differ() -> Failure {
        Failure::new(
            "base-failed",
            "the binary calls a function where the source calls another, on a path from the entry",
            4,
        )
    }

    /// A proof cut at joins that went through a call that may return twice (not claimed).
    pub(super) fn returns_twice() -> Failure {
        Failure::new("returns-twice", "a segment calls a function that may return twice", 0)
    }

    /// The failure of one attempt with given cut points, in the base case or in the step.
    fn of(stop: &Stop, step: bool, cuts: &[Cut]) -> Failure {
        let at: Vec<String> = cuts.iter().map(|c| format!("{:#x}", c.m_pc)).collect();
        let phase = if step { "step" } else { "base case" };
        let place = format!("{phase}, cut at {}", at.join(" "));
        let rank = 4 + u8::from(step);
        match stop {
            Stop::Truncated(w) if w.contains("did not stabilise") => {
                Failure::new("no-relation", format!("{w} ({place})"), rank)
            }
            // (A path stopped going round a loop without a cut point again stands for one
            // that would have run out of depth there: see `CExec::revisited`.)
            Stop::Truncated(w) if out_of_depth(w) || w.contains("too many paths") => {
                Failure::new("body-too-large", format!("{w} ({place})"), rank)
            }
            Stop::Truncated(w) => Failure::new("budget", format!("{w} ({place})"), rank),
            Stop::Unsupported(w) => {
                let w = w.strip_prefix("loop proof: ").unwrap_or(w);
                let code = if w.contains("visible to external code") {
                    "exposed-local"
                } else if w.contains("dynamic size") {
                    "dynamic-object"
                } else if w.contains("loop head") || w.contains("different loops") {
                    "events"
                } else {
                    "unsupported-shape"
                };
                Failure::new(code, format!("{w} ({place})"), rank)
            }
            Stop::Mismatch(w, _) | Stop::Inconclusive(w) => Failure::new(
                if step { "step-failed" } else { "base-failed" },
                format!("{w} ({place})"),
                rank,
            ),
            _ => Failure::new("unsupported-shape", format!("{stop:?} ({place})"), rank),
        }
    }
}

/// How a source value is seen in a machine location of another width.
#[derive(Clone, Copy, Debug, PartialEq)]
enum View {
    Same,
    Zext,
    Sext,
    /// The bits starting at this position.
    Part(u8),
    /// The low bits of the source value, this many, zero-extended: a `char` the binary keeps
    /// as such in a register where the source has an `int` whose other bits it never uses
    /// again.  (Only a guess like the others: what the source does with the rest of its bits
    /// from the start state, which leaves them unknown, must still be what the binary does.)
    Low(u8),
    /// The bits of this mask of the source value, in a 32-bit location of a 32-bit value (or
    /// of a narrower one, zero-extended, the mask within its bits): the other bits of the
    /// machine location are not related to anything.  (A flag word the binary keeps as it was
    /// where the source has set a bit in it on this path: the binary branched on the
    /// condition already and sets the bit itself where it uses the word.  A `uint8_t` index
    /// gcc keeps in a register it increments without wrapping, using its low byte only.)
    /// The start state gives the other bits unknown values and an arrival compares only the
    /// bits of the mask (see `masked_value`), so the step covers every value they may have:
    /// if the binary depended on them, it fails.  Other uses of a view know nothing of it
    /// (`apply_view` gives no value).
    Masked(u32),
    /// The source value, 0 or 1, as the bit at this position of a 32-bit location whose other
    /// bits are not related to anything: a `bool` the source sets from a flag of a word (`bool
    /// compare_only_ptrs = map->all_keys_are_qstrs;`, cleared on some paths) where the binary
    /// keeps the word itself on one path and 0 or 1 on the others, testing only the bit.  An
    /// arrival compares the bit and checks that the source value is 0 or 1 (see
    /// `masked_value`); the start state gives the other bits unknown values and assumes the
    /// source value is 0 or 1, which every arrival showed.  So the step covers every value
    /// the other bits may have: if the binary depended on them, it fails.  Other uses of a
    /// view know nothing of it (`apply_view` gives no value).
    Flag(u8),
}

#[derive(Clone, Debug)]
enum Cand {
    /// A loop counting down keeps the original start of the array:
    /// cursor + stride * (remaining - length).
    Stride(usize, usize, usize, u64),
    /// The location holds this value on every arrival.
    Inv(T),
    /// A machine location holds the value of source location `.0`.
    Rel(usize, View),
    /// A machine location holds `a * view(source location) + b`.
    Lin(usize, View, u64, T),
    /// A machine location holds the value an expression of the source has in the source's
    /// state (the index is into `Cut::exprs`): what the compiler computed once and kept, such
    /// as the address of the element a loop is at, or a value loaded before the loop.
    Val(usize, View),
    /// A machine location holds `a * view(source location .0) + base + d`, where the base is
    /// the value of another source location or of an expression of the source: a pointer
    /// that walks an array whose address is not the same on every path into the loop.  `d`
    /// is a constant, or a term of the function's register inputs (the end of an array
    /// walked backwards, `base + 4 * n` with `n` a parameter): like every fact, a guess the
    /// base case and the step prove.
    Lin2(usize, View, u64, Base, T),
    /// A machine location holds `a * (value of expression .0 of the source) + base + d`: the
    /// end of an array kept as a pointer where the count is read from memory rather than
    /// held in a variable (`items + rest->len`, read once by the binary before a loop that
    /// stores only where it cannot change `rest->len`, read again by the source at every
    /// iteration).  The expression is evaluated in the source's state at each arrival and at
    /// the start of the step, so the fact ties the machine location to the memory the step
    /// starts from (a fact of the value it had at the first arrival does not).  The base,
    /// if any, is added, or subtracted where `.2.1` says so (`parser->top - i - 1`, the end
    /// of a loop that counts `i` down as it pops).  Without a base, a scaled index the source computes from such a count (`4 * (rest->len - n +
    /// i)`, kept as a byte offset that moves with `i`).  Like every fact, a guess the base
    /// case and the step prove.
    LinE(usize, u64, Option<(Base, bool)>, T),
    /// A location holds `a * (source location .0) + sign * (source location .2) + d`: two
    /// variables of the source that both move, or a difference of them (an index kept as
    /// the distance between two pointers), plus a third that does not move when `.4` names
    /// one (the end of an array as pointer - index + length).  Location `.2` is zero-extended
    /// where it is narrower (a `char` the source adds to a character, `c += base_char - 10`,
    /// that the binary has yet to add).
    Two(usize, u64, usize, bool, Option<usize>, u64),
    /// A cell of the binary's frame holds the bytes of the source's object `.0` at offset
    /// `.1`: the object is visible to external code and the two are the same memory.  Bytes
    /// the source never wrote are indeterminate there, and the cell may hold anything.
    Obj(T, i64),
    /// A source location holds a pointer into the object of dynamic size `.0` (see
    /// `DynCut`), at an offset nothing else is known of (with `.1`, at most the object's
    /// size: inside the object or just past its end): the step starts with the object's base
    /// plus an unknown.  (A pointer that a loop moves by amounts it computes, as one that
    /// appends strings to a buffer.)
    Into(usize, bool),
    /// A source pointer into a fixed-size local, with nonzero offset at most its size.
    LocalPtr(T, u32),
    /// A machine location holds the address of the binary's block for object `.0` plus `.1`.
    DynAt(usize, u64),
    /// A machine location holds the address source location `.1` holds, as an address in the
    /// binary's block for object `.0` (that is, the block plus the location's offset from the
    /// object), plus `.2`.
    DynPtr(usize, usize, u64),
    /// A machine location holds two source locations side by side: source location `.0` in
    /// its low bits, `.1` in the bits above, their widths together the location's.  Two
    /// adjacent narrow fields saved by one wide load and restored by one wide store, where
    /// the source has a local of each (gcc's load and store merging: `uint16_t a = c->x, b =
    /// c->y;` kept as one register).  The machine location's value is a function of the two,
    /// as for `Rel`: a guess the base case and the step prove like any other.
    Cat(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Base {
    /// A source location (index into `Cut::c_locs`).
    Loc(usize),
    /// An expression of the source (index into `Cut::exprs`).
    Expr(usize),
}

/// A 32-bit location of the relation: of the source (`C`) or of the machine code (`M`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum VRef {
    C(usize),
    M(usize),
}

/// A fact about the values of locations at the cut point, believed to hold on every arrival.
/// Unrolled loops need them: the machine code tests its exit once per several iterations of
/// the source, which is only right because the counter stays a multiple of the unrolling
/// factor and below the bound rounded down to one.  Like every fact of the relation, a guess
/// that the base case and the step must prove: assumed at the start of the step, checked on
/// every arrival, and dropped when an arrival refutes it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum VFact {
    /// `a < b`, unsigned.
    Ult(VRef, VRef),
    /// `a <= b`, unsigned.
    Ule(VRef, VRef),
    /// `a & mask == c`.
    Low(VRef, u64, u64),
    /// `(b - a) & mask == c`.
    DiffLow(VRef, VRef, u64, u64),
    /// `b - a >= d`, unsigned: at least one more round of an unrolled loop to go.
    Gap(VRef, VRef, u64),
    /// `a != 0`: a pointer the source dereferenced on the way in and keeps through the loop
    /// (a compiler that saw the dereference may test it no more inside, or test it on a copy
    /// it made of the loop's head).
    NonZero(VRef),
    /// `a <= k`, unsigned: a count the binary keeps scaled (`end - p` for `n` elements of `k`
    /// bytes, `end` compared with `p` where the source tests `n`) does not wrap round when
    /// scaled, so that the scaled value is zero exactly where the count is.
    AtMost(VRef, u64),
    /// A scan's remaining length is at most a fixed input word.
    UleInput(VRef, T),
    /// A bounded countdown and the items counted so far, without wrap.
    SumAtMost(VRef, VRef, u64),
    /// A cursor into a read-only object, including its final byte.
    Within(VRef, u32, u32),
    /// `a + b == c`: a total the binary keeps in two parts that it adds after the loop, where
    /// the source adds them before (`total += pad; while (pad > 0) ...; return total;`, with
    /// the binary keeping the old total and the pad as it was).  Neither part need be related
    /// to anything on its own: arrivals from different paths into the loop split the total
    /// differently.
    Sum(VRef, VRef, VRef),
    /// `(a, b) == (x, y)` or `(a, b) == (y, x)`, with `x` and `y` terms the loop does not move
    /// (the values the two locations had at the first arrival): two variables that the source
    /// swaps on some paths into the loop and not on others (`if (op == LESS) SWAP(len1,
    /// len2)`), where the binary keeps them unswapped and compares them only in ways that do
    /// not depend on their order (`len1 != len2`).
    Swap(VRef, VRef, T, T),
    /// `a == x || a == y`, with `x` and `y` constants: a variable the source sets to one of two
    /// values before the loop and does not move in it (`char sign = '\0'; if (num < 0) sign =
    /// '-';`), where the binary, which keeps whether it is set in a register, stores the
    /// constant it knows the variable then holds (`if (sign) *--b = sign;` as a store of
    /// `'-'`).  An invariant of one value is refuted by the arrivals of the other path; the
    /// relation then knows nothing of the variable without this.  Sound as every fact: only
    /// assumed at the start of a step, and checked at every arrival of the base case and of
    /// every step (an arrival with a third value refutes it, and the round proves nothing).
    Either(VRef, T, T),
    /// `(a != 0) == (b != 0)`: a machine location that holds a byte the source has turned
    /// into a `bool` (`bool saved = c->flag;`), kept as it was loaded where the source holds
    /// `flag != 0`, the binary testing it or storing `x != 0` where the source uses the
    /// `bool` (`c->flag = saved;`).  Neither is a function of the other, so no candidate of
    /// the location says it.  Sound as every fact: only assumed at the start of a step, and
    /// checked at every arrival of the base case and of every step.
    Truth(VRef, VRef),
    /// `c ? a == x : a == y`, with `x` and `y` constants or operands of the input
    /// comparison `c` (see `input_facts`). For constants, which value of an `Either` the variable
    /// holds, by the test of the inputs that chose it (`if (num < 0) sign = '-';`), where the
    /// binary does not keep the variable and tests the input again (clang keeps `num` as it
    /// was entered in the frame and tests `if (num_in < 0)` where the source tests `if
    /// (sign)`).  Without it the step knows the variable is one of the two but not which, and
    /// the binary's test of the input decides what the source's test of the variable may not.
    /// Sound as every fact: `c` speaks of the inputs alone, so it means the same thing at every
    /// arrival and in the step's start state, and the fact is only assumed at the start of a
    /// step and checked at every arrival of the base case and of every step (an arrival where
    /// the variable holds the value the other side of `c` gives refutes it).
    EitherIf(VRef, T, T, T),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Reg(u8),
    /// Floating-point register s0-s31.
    FReg(u8),
    Mem {
        base: T,
        off: i64,
        size: u8,
    },
}

#[derive(Clone, Debug)]
struct Loc {
    place: Place,
    /// Facts to try, strongest first; `active == cands.len()` means nothing is known.
    cands: Vec<Cand>,
    active: usize,
    /// Facts were already added after the explored path's own were refuted.
    refined: bool,
}

impl Loc {
    fn width(&self) -> u8 {
        match self.place {
            Place::Reg(_) | Place::FReg(_) => 32,
            Place::Mem { size, .. } => size * 8,
        }
    }
}

/// An activation on the call stack of a cut point: the function, and what its locals are named
/// after (`@1` for the function under verification, the call stack for the others: see
/// `CExec::run_segment`).
#[derive(Clone, Debug)]
struct Frame {
    fid: u32,
    suffix: String,
}

/// The base of local `i` of the activation.
fn local_base(ctx: &mut Ctx, p: &Program, sc: &Frame, i: usize) -> Option<T> {
    let f = &p.funcs[sc.fid as usize];
    let l = f.locals.get(i)?;
    Some(ctx.private_base(&format!("&{}.{}#{i}@{}", f.name, l.name, sc.suffix)))
}

/// Call stacks of cut points inside functions the source follows (the binary has them
/// inline): index 0 is the function itself.  A cut block `id` is block `id & BLOCK_MASK` of
/// the innermost function of call stack `cut_chain(id)`.
#[derive(Default)]
struct Chains {
    sites: Vec<Vec<Site>>,
    frames: Vec<std::rc::Rc<Vec<Frame>>>,
    /// The function's code, where the binary's backward jumps of its loops are: (start, end).
    /// Empty where no cut point is to be added during an attempt (see `attempt`).
    range: Code,
    /// For a large set of joins, start with direct matches. The join
    /// finder already compares registers against the live variables.
    direct_only: bool,
    /// Machine headers for a wrapper with many inlined loops.
    inline_headers: BTreeSet<u32>,
    /// Natural headers of nested inlined scans with a branch back to
    /// the guard, rather than the start of the body.
    guard_headers: BTreeSet<u32>,
    /// Inlined helpers with several scans called at the start of a loop.
    /// Each caller contributes its loop body and exit blocks.
    helpers: BTreeMap<usize, (usize, usize)>,
    /// Large dispatch with loops in the caller and in an inlined case.
    dispatch: bool,
    /// The guarded dispatch loops of a caller with several nested
    /// loops. Their first iteration may have been peeled off.
    guarded_dispatch: BTreeSet<usize>,
    /// Nested loop bodies in inlined callees. A join in the caller can
    /// lead straight into both bodies before either loop repeats.
    enclosing: BTreeMap<usize, usize>,
    /// Inlined loops with a direct call at the start of the body and
    /// its possible copies in the binary, keyed by the source body.
    call_copies: BTreeMap<usize, Vec<u32>>,
    /// A join between successive loops and the binary's loop headers.
    between: Option<(Pair, BTreeSet<u32>)>,
    /// Paths explored that went round loops (`explore`): their decisions, the seed of a
    /// steered one's input (`search::sampled`), and the cut blocks they arrived at twice or
    /// more.  A path prefix for one of those loops is the start of such a path
    /// (`explore_prefix`), found again without a search.
    looping: std::cell::RefCell<Vec<Looping>>,
    /// Whole paths through the loops, reused when sampling joins inside them.
    join_seeds: std::cell::RefCell<Vec<joins::Seed>>,
    /// Cut candidates inside followed callees guessed on paths from the entry.
    entry_cuts: std::cell::RefCell<Vec<Cut>>,
    /// Cut points at the joins inside the function's own loops, with their relations, once
    /// an attempt has needed them (see `attempt`); empty if none could be set up.
    joined: std::cell::RefCell<Option<Vec<Cut>>>,
    /// Attempts whose step had too many paths: the cut points each started with, and those it
    /// ended with (see `attempt`).  Tried again with cut points at inner joins last.
    crowded: std::cell::RefCell<Vec<(Vec<Cut>, Vec<Cut>)>>,
    /// Cut points an attempt could have added at loops without one in place of those it
    /// added (another pairing of the same loop: see `Lazy::add`), each with the segment whose
    /// path it was guessed from (0 for the base case, `j + 1` for the step from cut point
    /// `j`).  Tried, one at a time, with the cut points the attempt started with when it
    /// fails (see `attempt`).
    alternates: std::cell::RefCell<Vec<(u32, Cut)>>,
    /// A path of an attempt on which the binary left the function where the source stopped at
    /// a loop head was given a copy of the loop head (see `attempt_in`): the attempt is also
    /// one to try again with the source running on (`retry_finishing`).
    returned: std::cell::Cell<bool>,
    /// Segments may end where the binary has made the source's decisions, once an attempt
    /// has a copy entered by given ways (see `attempt`), and an attempt's did.
    dyn_ok: std::cell::Cell<bool>,
    saw_copy: std::cell::Cell<bool>,
    /// Segments also end where the binary has made the source's decisions at a cut point whose
    /// address the binary's loop may go round without passing (see `flow::cycle_avoids` and
    /// "One loop of the source, several of the binary" in the module comment), and an
    /// attempt had such a cut point.
    split_ok: std::cell::Cell<bool>,
    saw_split: std::cell::Cell<bool>,
    /// A loop to unroll on a retry of a failed step (see `attempt`).
    unroll: std::cell::Cell<Option<usize>>,
    /// A cut point was not set up because the budget ran out while its values were read
    /// (see `build_cut_in`): the attempt that wanted it ran out of budget.
    cut_short: std::cell::Cell<bool>,
    /// The control flow of the function's code (see `flow::successors`), once a path prefix
    /// has needed it; None if it could not be read.
    flow: std::cell::OnceCell<Option<FlowGraph>>,
    /// A followed call that leads to a loop got no call stack: there were `stack_max` of
    /// them (see `callee_loops`).  Its loops have no cut point.
    stacks_full: bool,
    /// Most cut points an attempt may have, those added to it included (see `cut_max`).
    cut_max: usize,
    /// An attempt wanted a cut point beyond `cut_max`.
    cuts_full: std::cell::Cell<bool>,
    /// An attempt ended at the rounds it may make (see `round_max`) while it was still
    /// adding cut points: how many rounds that is, 0 if none did.
    rounds_full: std::cell::Cell<usize>,
    /// A whole path steered round one loop stopped at the branch decisions it may make: how
    /// many that is (see `search::Guide::depth`), 0 if none did.
    steer_deep: std::cell::Cell<usize>,
}

/// Each instruction of a function's code with the instructions it may go on to.
type FlowGraph = std::sync::Arc<std::collections::BTreeMap<u32, Vec<u32>>>;

/// A path that went round loops (see `Chains::looping`).
type Looping = (Vec<bool>, Option<u64>, Vec<usize>);

/// Paths kept in `Chains::looping`.
const LOOPING: usize = 24;

const BLOCK_MASK: usize = (1 << CHAIN_SHIFT) - 1;

impl Chains {
    // A wrapper with several loops and a nested call. Stepping from an
    // inlined inner loop also has to carry values of the suspended caller.
    fn nested_scans(&self) -> bool {
        !self.guard_headers.is_empty()
            || !self.inline_headers.is_empty() && self.sites.iter().any(|site| site.len() > 1)
    }

    fn new(fid: u32) -> Chains {
        Chains {
            sites: vec![Vec::new()],
            frames: vec![std::rc::Rc::new(vec![Frame {
                fid,
                suffix: "1".into(),
            }])],
            range: Code::default(),
            direct_only: false,
            inline_headers: BTreeSet::new(),
            guard_headers: BTreeSet::new(),
            helpers: BTreeMap::new(),
            dispatch: false,
            guarded_dispatch: BTreeSet::new(),
            enclosing: BTreeMap::new(),
            call_copies: Default::default(),
            between: None,
            looping: Default::default(),
            join_seeds: Default::default(),
            entry_cuts: Default::default(),
            joined: Default::default(),
            crowded: Default::default(),
            alternates: Default::default(),
            returned: Default::default(),
            dyn_ok: Default::default(),
            saw_copy: Default::default(),
            split_ok: Default::default(),
            saw_split: Default::default(),
            unroll: Default::default(),
            cut_short: Default::default(),
            flow: Default::default(),
            stacks_full: false,
            cut_max: LAZY_MAX,
            cuts_full: Default::default(),
            rounds_full: Default::default(),
            steer_deep: Default::default(),
        }
    }

    /// Is there room for one more cut point beside `n`?  Notes a refusal for the report
    /// (see `limit_reached`).
    fn room(&self, n: usize) -> bool {
        if n >= self.cut_max && !self.cuts_full.replace(true) {
            crate::workprof::note(|| format!("cuts-full{}", self.cut_max));
        }
        n < self.cut_max
    }

    /// What to report of a failure where a limit on the loops looked at was reached: the
    /// failure itself is then most often one of a loop left without a cut point (a path
    /// that goes round it until it runs out of depth), which says nothing of the cause.
    /// The limit on the branch decisions of a path steered round a loop is reported only
    /// where no path round a loop was found.
    fn limit_reached(&self, f: Failure) -> Failure {
        let what = if self.stacks_full {
            format!(
                "the source has more loops in calls the binary has inline than are looked at ({} call stacks): the others have no cut point",
                self.sites.len()
            )
        } else if self.cuts_full.get() {
            format!("an attempt needed more than {} cut points", self.cut_max)
        } else if self.rounds_full.get() > 0 && f.code == "no-relation" {
            format!(
                "an attempt was still adding cut points after {} rounds",
                self.rounds_full.get()
            )
        } else if self.steer_deep.get() > 0 && f.code == "no-looping-path" && f.detail == NO_PATH {
            format!(
                "a path round a loop of the source needed more than {} branch decisions",
                self.steer_deep.get()
            )
        } else {
            return f;
        };
        Failure::new("loop-limit", format!("{what}; {}: {}", f.code, f.detail), f.rank)
    }

    /// The innermost function of a cut block and its body.
    fn body<'p>(&self, p: &'p Program, id: usize) -> Option<(u32, &'p Body)> {
        let fid = self.frames.get(cut_chain(id))?.last()?.fid;
        Some((fid, p.funcs[fid as usize].body.as_ref()?))
    }
}

/// A machine location holds the value a call of one of the C library's pure functions
/// (`c::exec::PURE_LIBRARY`) with these arguments has in the source's state: GCC computes
/// `strlen(p->pin)` once, before a loop whose source calls it at every round's test
/// (`for (i = 0; i < strlen(p->pin); i++)` in a loop that stores nothing: KeepKey's
/// `check_pin_input`), and keeps it in a register.
///
/// What the fact says of the source's state is that the function, called there with these
/// arguments, returns the location's value.  At an arrival it is checked as the source
/// knows it: the source has a call of the function with these arguments (the same terms)
/// whose value it would give a call made now (`CExec::pure_now`: nothing the function can
/// read stored to since, no other event since; the rule by which the source reuses such a
/// value anywhere, see `c::exec::PURE_LIBRARY`), and that value is the location's.  So at
/// every arrival of the base case and of every step the call would return the location's
/// value.  The step starts with the source knowing that the call has that value over the
/// memory it starts with (`CExec::carry_pure`), which every state the relation admits
/// satisfies, and reuses it on the same terms as any value of an earlier call: a store to
/// what the call can read, or another event, ends it, and the source then makes the call.
/// The arguments are terms that do not move (as an invariant's value), the same at every
/// arrival, checked as terms.  Like every fact, a guess that the base case and the step must
/// prove, dropped when an arrival refutes it.  (A binary that computes the value once before
/// a loop that changes the string is refuted at the arrival after the store: the source's
/// value is gone, and so is the fact; the loop is not proved, or the binary differs.)
///
/// Why this is sound: the relation says of the source's state that the call returns the
/// location's value.  Every arrival is shown to satisfy it by what the source knows there,
/// which is sound for the reason any reuse of a pure call's value is (`PURE_LIBRARY`: the
/// value of an earlier call over memory nothing has been stored to since, as far as the
/// function can read it, is what the call returns now).  A step's start state satisfies it
/// by construction, and what the step does with it is only the source's reuse, on the same
/// terms, of a value the call has in that state; a step's start state in which the call
/// would return something else is not one the relation admits, and the step need not cover
/// it.
///
/// The binary is given the value too, as a call it made itself (`verify::pure_repeat`: a
/// call of the function with the same arguments, before it stores anything or models
/// another routine, returns it), only for arguments that point into world memory (no local
/// of either side), and only where the two sides' world memories are one at the start of
/// the step: compared at every arrival with no cell of the binary's left free (the step
/// starts both from the same unknown memory), or kept as the first arrival's on both sides
/// where the two were the same writes over the same memory.  Then the binary's call reads
/// the same bytes as the source's would, and returns the same value: GCC calls
/// `strlen(p->pin)` again at the head of a second loop, after the first kept it.
#[derive(Clone, Debug, PartialEq)]
struct PureFact {
    name: String,
    args: Vec<T>,
    /// The machine location (index into `Cut::m_locs`).
    m: usize,
}

#[derive(Clone)]
struct Cut {
    id: usize,
    /// The cut block (`block | chain << CHAIN_SHIFT`, see `Chains`).
    c_block: usize,
    /// The activations live there, the function under verification first.
    frames: std::rc::Rc<Vec<Frame>>,
    m_pc: u32,
    /// The instructions of the binary by which an arrival at `m_pc` counts (empty: every
    /// arrival counts): see `Copies of a loop head entered by jumps` in the module comment.
    m_from: Vec<u32>,
    /// Arrivals of the source at its cut block when the machine code first reaches its own
    /// (more than one when the compiler peeled iterations off the front of the loop).
    lead: usize,
    /// The first store preceded the backward target on the sampled path.
    /// Also use this lead when entering from a different loop.
    peeled: bool,
    /// Source iterations per machine iteration (more than one for an unrolled loop).
    ratio: usize,
    c_locs: Vec<Loc>,
    m_locs: Vec<Loc>,
    /// Private objects of the source whose every byte is a location.
    c_full: HashSet<T>,
    /// Locals of the source external code can reach at some arrival, and where the binary
    /// keeps them.  At an arrival where one is not exposed yet, nothing is lost by treating it
    /// as exposed already: the step then covers more states than occur.
    exposed: Vec<ExposedLocal>,
    /// Objects of dynamic size live at the cut point (see `DynCut`), in the order the source
    /// created them.
    dyns: Vec<DynCut>,
    /// Locals whose address a location of the source held at some arrival, with the place of
    /// the frame a machine location paired with it held then (see `note_pointed`).
    /// (with the machine location, the source location paired, and the candidate that paired
    /// them: `Rel` or `Lin2` based on the source location)
    pointed: Vec<(ExposedLocal, usize, usize, Cand)>,
    /// Registers that hold a stack address at some arrival and about which the relation says
    /// nothing: neither the code nor a callee may read them before the code writes them.
    stale: u16,
    /// The same for cells of the binary's frame below the stack pointer of the loop head (offset
    /// from the entry stack pointer, size): what a callee followed in the loop left there, such
    /// as the stack address it saved.  See `stale_cell_read`.
    stale_mem: Vec<(i64, u8)>,
    /// The branch that leads into the cut block, known to have been taken on arrival.
    pred: Option<(usize, bool)>,
    pred_exprs: Vec<(Expr, bool)>,
    /// Expressions of the source whose value a machine location may hold (`Cand::Val`).
    exprs: std::rc::Rc<Vec<Expr>>,
    /// Expressions from this index on are evaluated one frame out.
    caller_begin: usize,
    /// Comparisons between variables of the source believed to hold on every arrival, with
    /// the activation (index into `frames`) whose locals they are of.
    facts: Vec<(Expr, bool, usize)>,
    fail_facts: BTreeSet<usize>,
    /// Facts about the values of the locations (see `VFact`).
    vfacts: Vec<VFact>,
    fail_vfacts: BTreeSet<usize>,
    /// Conditions on the function's inputs alone (see `input_facts`), and whether each is one
    /// of the compilers' model of the language (`Ctx::model`).
    inputs: Vec<(T, bool)>,
    fail_inputs: BTreeSet<usize>,
    /// Values of pure library calls the source would reuse, held by machine locations (see
    /// `PureFact`).
    pures: Vec<PureFact>,
    fail_pures: BTreeSet<usize>,
    /// The base case stops the source at the first of its arrivals that agrees with the
    /// machine's first arrival in the value of an induction variable, not after `lead` arrivals.
    sync: bool,
    /// The source locations that moved by a constant other than zero from the first explored
    /// arrival to the second (counters), by index into `c_locs`: the induction variables a
    /// synchronised base case goes by first (see `sync_key`).
    c_steps: Vec<bool>,
    /// The source may run on to its next arrival at a cut point when the binary goes on to
    /// leave the function (the exit test a rotated loop makes before its head): see
    /// `SegCtl::finish` and `retry_finishing`.
    finish: bool,
    /// Replaced by a later copy of the same loop head that every path from this address
    /// reaches before anything else (see `Lazy::add_copy`): no longer arrived at, nor a start.
    retired: bool,
    /// Conditions on the source's state that hold at this point in every execution without
    /// undefined behaviour (`size_assumption`): assumed at the start of the step, not proved.
    /// The flag identifies bounds that rely on GCC's strict aliasing rule.
    assumed: Vec<(Expr, bool)>,
    /// World memory is not modified by the loop: both sides keep the write log of the first arrival.
    world_same: bool,
    c_world: Vec<Write>,
    c_epoch: u32,
    m_world: Vec<Write>,
    m_epoch: u32,
    /// Stores of an entry-dependent value to the same world cell on both sides.
    /// Each cell is checked at every arrival when the rest of memory is abstracted.
    history: Vec<Expr>,
    outside: Vec<Expr>,
    stable_cells: Vec<(T, u8, T)>,
    fail_stable_cells: BTreeSet<usize>,
    /// Cells of world memory (address, size) whose bytes in the binary's memory the relation
    /// leaves free: see `Cells the binary stores late` in the module comment.
    held: Vec<(T, u8)>,
    // Facts refuted in the current round.
    // (location, which of its candidates)
    fail_c: BTreeSet<(usize, usize)>,
    fail_m: BTreeSet<(usize, usize)>,
    fail_pred: bool,
    fail_world: bool,
    grew: bool,
    /// Locations (of the machine code: `true`) whose value some arrival showed may point into
    /// a local visible to external code (see `old_loc`).
    not_old: BTreeSet<(bool, usize)>,
    fail_old: BTreeSet<(bool, usize)>,
    /// Constant time: the locations whose unknown value at the start of a step stands for a
    /// secret (all others are assumed equal in the two runs, and proved so on every arrival),
    /// and whether world memory does.  Grown until the assumption is inductive.
    ct_c: BTreeSet<usize>,
    ct_m: BTreeSet<usize>,
    ct_world: bool,
    ct_fail_c: BTreeSet<usize>,
    ct_fail_m: BTreeSet<usize>,
    ct_fail_world: bool,
    /// Constant time: what was secret at the arrivals seen so far, joined (symbols, memory
    /// snapshots, places of memory: see `ct::Checker::arrived`), and the join the steps of the
    /// current round started from (see `ct::Checker::begin_step_from`).  A round in which the
    /// arrivals took more as secret than its steps started with proves nothing.
    ct_seen: crate::ct::Secrets,
    ct_start: crate::ct::Secrets,
}

/// An object of dynamic size (a variable-length array, an `alloca` block) live at a cut point.
///
/// The relation says three things of it, each the same at every arrival:
///
/// * its size is the term `obj.size` (the one the explored path's arrival had: a term of the
///   inputs, or of the unknowns of an earlier cut point's step, not of anything the loop moves);
/// * the binary keeps it at `at`, an address in the binary's frame (again a term the loop does
///   not move: the stack pointer once the block is allocated, or where the explored path
///   handed it to a callee);
/// * the two hold the same bytes, wherever the source's bytes are determinate.
///
/// Every arrival is checked for all three (`arrive`): the object live there is the same in
/// number, kind and size, it is bound to `at` (bound there by the arrival if no call had bound
/// it yet: the choice of the object's address, as at a call that first hands it out, with the
/// same checks that the place is inside the live frame, aligned and consistent with what the
/// source assumed of the address), and its contents are compared byte by byte with the block
/// (`verify::dyn_agree`).  The step then starts with the object of the explored arrival
/// (`obj.base`, so that facts about pointers into it carry over) bound to `at`, and with both
/// the object and the block holding one and the same unknown, of the size of the object
/// (`start_state`): every state the relation admits, since a byte both hold may be anything and
/// a byte the source never wrote may be anything on the source's side.  An object the source
/// handed to external code at some arrival is visible to external code from the start of the
/// step (`exposed`), which only lets the step cover more states.
#[derive(Clone, Debug)]
struct DynCut {
    obj: crate::c::exec::DynObj,
    at: T,
    /// `at` less the binary's stack pointer, at the explored arrival.
    sp_off: Option<i64>,
    /// The size is the same term at every arrival (`obj.size`); otherwise it is the value of
    /// source location `size_loc` (a length a first loop computed, kept through a second).
    size_inv: bool,
    size_loc: Option<usize>,
    /// The binary's block is at `at` at every arrival; otherwise somewhere the arrival's
    /// stack pointer says (`sp_off`), which the step starts as an unknown place below the
    /// cells of the frame the relation has (see `frame_floor`).
    at_inv: bool,
    exposed: bool,
}

/// The memory both sides' views of the dynamic object `k` of cut point `id` start a step with.
fn dyn_havoc_id(id: usize, k: usize) -> u32 {
    0x7000_0000 + (((id as u32) & 0xffff) << 8) + (k as u32 & 0xff)
}

impl Cut {
    /// Evaluate each expression in its own activation, both when sampling
    /// a possible relation and when checking it on every arrival.
    fn expression_frame(&self, k: usize) -> &Frame {
        &self.frames[self.frames.len() - 1 - usize::from(k >= self.caller_begin)]
    }

    fn refuted(&self) -> bool {
        !self.fail_c.is_empty()
            || !self.fail_m.is_empty()
            || !self.fail_facts.is_empty()
            || !self.fail_vfacts.is_empty()
            || !self.fail_inputs.is_empty()
            || !self.fail_pures.is_empty()
            || !self.fail_stable_cells.is_empty()
            || self.fail_pred
            || self.fail_world
            || self.grew
            || !self.ct_fail_c.is_empty()
            || !self.ct_fail_m.is_empty()
            || self.ct_fail_world
    }

    /// A machine location still holds a load of the entry memory, but an arrival
    /// refuted the guess that it also holds a field as the source would read it now.
    fn lost_field_load(&self, ctx: &Ctx) -> bool {
        self.fail_m.iter().any(|&(i, n)| {
            let cands = &self.m_locs[i].cands;
            let Cand::Val(k, View::Same) = cands[n] else {
                return false;
            };
            matches!(&self.exprs[k].kind, EK::Load(x) if matches!(x.kind, EK::Member(..)))
                && cands.iter().enumerate().any(|(j, c)| {
                    matches!(c, Cand::Inv(v) if matches!(ctx.tm.node(*v), Node::Load(0, _)))
                        && !self.fail_m.contains(&(i, j))
                })
        })
    }

    /// What the arrivals of the current round refuted so far (see `restore_refutations`).
    fn refutations(&self) -> Refutations {
        Refutations {
            c: self.fail_c.clone(),
            m: self.fail_m.clone(),
            facts: self.fail_facts.clone(),
            vfacts: self.fail_vfacts.clone(),
            inputs: self.fail_inputs.clone(),
            pures: self.fail_pures.clone(),
            stable_cells: self.fail_stable_cells.clone(),
            pred: self.fail_pred,
            world: self.fail_world,
            ct_c: self.ct_fail_c.clone(),
            ct_m: self.ct_fail_m.clone(),
            ct_world: self.ct_fail_world,
        }
    }

    /// Did an arrival refute anything since `refutations` returned `r`?
    fn refuted_since(&self, r: &Refutations) -> bool {
        self.fail_c.len() > r.c.len()
            || self.fail_m.len() > r.m.len()
            || self.fail_facts.len() > r.facts.len()
            || self.fail_vfacts.len() > r.vfacts.len()
            || self.fail_inputs.len() > r.inputs.len()
            || self.fail_pures.len() > r.pures.len()
            || self.fail_stable_cells.len() > r.stable_cells.len()
            || self.fail_pred != r.pred
            || self.fail_world != r.world
            || self.ct_fail_c.len() > r.ct_c.len()
            || self.ct_fail_m.len() > r.ct_m.len()
            || self.ct_fail_world != r.ct_world
    }

    /// Forget what was refuted since `refutations` returned `r`.  (Only ever less is refuted:
    /// the relation stays at least as weak as the arrivals kept say.)
    fn restore_refutations(&mut self, r: Refutations) {
        self.fail_c = r.c;
        self.fail_m = r.m;
        self.fail_facts = r.facts;
        self.fail_vfacts = r.vfacts;
        self.fail_inputs = r.inputs;
        self.fail_pures = r.pures;
        self.fail_stable_cells = r.stable_cells;
        self.fail_pred = r.pred;
        self.fail_world = r.world;
        self.ct_fail_c = r.ct_c;
        self.ct_fail_m = r.ct_m;
        self.ct_fail_world = r.ct_world;
    }
}

/// The refutations of a round recorded in a `Cut`.
#[derive(Default)]
struct Refutations {
    c: BTreeSet<(usize, usize)>,
    m: BTreeSet<(usize, usize)>,
    facts: BTreeSet<usize>,
    vfacts: BTreeSet<usize>,
    inputs: BTreeSet<usize>,
    pures: BTreeSet<usize>,
    stable_cells: BTreeSet<usize>,
    pred: bool,
    world: bool,
    ct_c: BTreeSet<usize>,
    ct_m: BTreeSet<usize>,
    ct_world: bool,
}

fn fail(what: &str) -> Stop {
    cut_error(what)
}

/// The blocks a block's terminator may go to.  A branch on an integer constant goes one way
/// only (the source's execution never forks there), so the `do { ... } while (0)` of a macro
/// is not a loop: no path goes round it, and looking for one that does would be in vain.
fn successors(t: &Term) -> Vec<usize> {
    match t {
        Term::Jump(t) => vec![*t],
        Term::Br(c, t, f) => match crate::c::lower::const_truth(c) {
            Some(true) => vec![*t],
            Some(false) => vec![*f],
            None => vec![*t, *f],
        },
        Term::Switch(_, cases, d) => cases.iter().map(|c| c.2).chain([*d]).collect(),
        Term::Ret(_) | Term::Unreachable => Vec::new(),
    }
}

#[derive(Clone)]
struct CLoop {
    /// Candidate cut blocks: the blocks entered from the head inside the loop, then the head.
    cands: Vec<usize>,
    head: usize,
    inside: Vec<usize>,
}

impl CLoop {
    fn innermost(&self, loops: &[CLoop]) -> bool {
        !loops
            .iter()
            .any(|o| self.head != o.head && self.inside.contains(&o.head))
    }

    /// The same loop with the blocks of its function's body (see `Chains`).
    fn local(&self) -> CLoop {
        let b = |x: &usize| x & BLOCK_MASK;
        CLoop {
            cands: self.cands.iter().map(b).collect(),
            head: b(&self.head),
            inside: self.inside.iter().map(b).collect(),
        }
    }
}

/// Loops of this function with no body blocks in common.
fn disjoint_own_loops(loops: &[CLoop]) -> bool {
    let mut seen = HashSet::new();
    loops
        .iter()
        .all(|l| cut_chain(l.head) == 0 && l.inside.iter().all(|&b| seen.insert(b)))
}

/// Does the jump from block `b` back to `head` never go on into the loop?  The block ends by
/// setting a local to zero (a null pointer), the head tests nothing but that local against
/// zero, and the test fails for zero: `for (p = first; p != NULL; p = NULL)`, a loop over a
/// list of one element (MicroPython's heap areas without `MICROPY_GC_SPLIT_HEAP`).  The
/// local's address is never taken, so nothing else writes it between the two.
///
/// Such an edge closes no cycle that an execution can follow, and the compiler makes no loop
/// of it: it is not taken for a back edge, and the blocks are not a loop of the source to
/// pair with one of the binary.  (Which loops are found only decides where cut points are
/// tried: a cycle an execution does follow that is not found is gone round by the paths of
/// the attempts until their depth runs out, which fails them; nothing is concluded from it.)
fn dead_back(body: &Body, b: usize, head: usize) -> bool {
    use crate::c::ast::OpKind;
    let Term::Jump(t) = body.blocks[b].term else {
        return false;
    };
    let head_block = &body.blocks[head];
    let Term::Br(cond, ..) = &head_block.term else {
        return false;
    };
    if t != head || !head_block.ops.is_empty() {
        return false;
    }
    // (the local tested, without conversions, and the truth of the test when it is zero)
    fn local_of(e: &Expr) -> Option<u32> {
        match &e.kind {
            EK::Load(x) => match &x.kind {
                EK::Local(v) => Some(*v),
                _ => None,
            },
            EK::Cast(x) => local_of(x),
            _ => None,
        }
    }
    fn zero(e: &Expr) -> bool {
        match &e.kind {
            EK::Const(0) => true,
            EK::Cast(x) => zero(x),
            _ => false,
        }
    }
    let (v, holds) = match &cond.kind {
        EK::Bin(BinOp::Ne, a, z) if zero(z) => (local_of(a), false),
        EK::Bin(BinOp::Eq, a, z) if zero(z) => (local_of(a), true),
        _ => (local_of(cond), false),
    };
    let Some(v) = v else { return false };
    if holds {
        return false;
    }
    // The last write of the local in the block sets it to zero, and nothing after it uses it.
    fn mentions(e: &Expr, v: u32) -> bool {
        matches!(e.kind, EK::Local(w) if w == v) || e.children().into_iter().any(|c| mentions(c, v))
    }
    fn addr_taken(e: &Expr, v: u32) -> bool {
        match &e.kind {
            EK::Addr(a) if mentions(a, v) => true,
            _ => e.children().into_iter().any(|c| addr_taken(c, v)),
        }
    }
    fn sets_zero(e: &Expr, v: u32) -> bool {
        match &e.kind {
            EK::Assign(l, r) => matches!(l.kind, EK::Local(w) if w == v) && zero(r),
            // (`area = NULL, i = 0`)
            EK::Comma(a, c) => (sets_zero(a, v) && !mentions(c, v)) || (sets_zero(c, v) && !mentions(a, v)),
            EK::Cast(x) => sets_zero(x, v),
            _ => false,
        }
    }
    let Some(last) = body.blocks[b].ops.iter().rposition(|op| match &op.kind {
        OpKind::Eval(e) => mentions(e, v),
        OpKind::Init { var, items, .. } => *var == v || items.iter().any(|x| mentions(&x.1, v)),
    }) else {
        return false;
    };
    let OpKind::Eval(e) = &body.blocks[b].ops[last].kind else {
        return false;
    };
    if !sets_zero(e, v) {
        return false;
    }
    // (its address never taken anywhere in the function)
    let mut taken = false;
    for blk in &body.blocks {
        let mut look = |e: &Expr| taken |= addr_taken(e, v);
        for op in &blk.ops {
            match &op.kind {
                OpKind::Eval(e) => look(e),
                OpKind::Init { items, .. } => items.iter().for_each(|x| look(&x.1)),
            }
        }
        match &blk.term {
            Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => look(e),
            _ => {}
        }
    }
    !taken
}

/// Does the body have a loop of its own?
pub(super) fn has_loop(body: &Body) -> bool {
    !c_loops(body).is_empty()
}

/// A single loop with a test like `i < 4`. This is only a hint to
/// explore a few deeper paths before induction. The counter can start
/// anywhere or change in the body, so never assume a trip count.
pub(super) fn small_counter_test(body: &Body) -> bool {
    let loops = c_loops(body);
    let [l] = loops.as_slice() else { return false };
    let Term::Br(test, yes, no) = &body.blocks[l.head].term else {
        return false;
    };
    let EK::Bin(op @ (BinOp::Lt | BinOp::Le), i, bound) = &test.kind else {
        return false;
    };
    l.inside.contains(yes)
        && !l.inside.contains(no)
        && matches!(&i.kind, EK::Load(x) if matches!(x.kind, EK::Local(_)))
        && matches!(
            (op, const_operand(bound)),
            (BinOp::Lt, Some(1..=4)) | (BinOp::Le, Some(0..=3))
        )
}

/// A single source scan with a conditional exit, but multiple loop
/// heads in the binary. This only schedules the induction attempt.
pub(super) fn extra_machine_loop(job: &Job, sym: &crate::image::Symbol) -> bool {
    let Some(body) = &job.prog.funcs[job.fid as usize].body else {
        return false;
    };
    let loops = c_loops(body);
    let [scan] = loops.as_slice() else { return false };
    scan.cands[0] != scan.head
        && matches!(body.blocks[scan.cands[0]].term, Term::Br(..))
        && flow::loop_headers(job.image, Code::of_job(job, sym)).len() > 1
}

/// Natural loops of the control-flow graph, by head.
fn c_loops(body: &Body) -> Vec<CLoop> {
    let n = body.blocks.len();
    if n == 0 {
        return Vec::new();
    }
    let succ: Vec<Vec<usize>> = body.blocks.iter().map(|b| successors(&b.term)).collect();
    // Iterative depth-first search; an edge to a block on the current path is a back edge.
    let mut state = vec![0u8; n];
    let mut back: Vec<(usize, usize)> = Vec::new();
    let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
    state[0] = 1;
    while let Some(&mut (b, ref mut i)) = stack.last_mut() {
        if *i < succ[b].len() {
            let s = succ[b][*i];
            *i += 1;
            match state[s] {
                0 => {
                    state[s] = 1;
                    stack.push((s, 0));
                }
                1 if !dead_back(body, b, s) => back.push((b, s)),
                _ => {}
            }
        } else {
            state[b] = 2;
            stack.pop();
        }
    }
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (b, ss) in succ.iter().enumerate() {
        if state[b] != 0 {
            for &s in ss {
                preds[s].push(b);
            }
        }
    }
    let mut heads: Vec<usize> = back.iter().map(|e| e.1).collect();
    heads.sort_unstable();
    heads.dedup();
    let loops = heads
        .into_iter()
        .map(|head| {
            let mut inside: HashSet<usize> = HashSet::from([head]);
            let mut work: Vec<usize> = back.iter().filter(|e| e.1 == head).map(|e| e.0).collect();
            while let Some(b) = work.pop() {
                if inside.insert(b) {
                    work.extend(preds[b].iter().copied());
                }
            }
            let mut cands: Vec<usize> = Vec::new();
            if matches!(body.blocks[head].term, Term::Br(..)) {
                for &s in &succ[head] {
                    if s != head && inside.contains(&s) && !cands.contains(&s) {
                        cands.push(s);
                    }
                }
            }
            cands.push(head);
            (cands, inside)
        })
        .collect::<Vec<_>>();
    // Where the compiler rotated the loop or moved its test, the machine code's loop passes
    // its own block boundaries at other points of the source's loop: the blocks that end an
    // iteration, and those a branch inside the loop leads to.  Blocks of an inner loop are
    // left to that loop.
    let sets: Vec<HashSet<usize>> = loops.iter().map(|l| l.1.clone()).collect();
    loops
        .into_iter()
        .map(|(mut cands, inside)| {
            let head = *cands.last().expect("the head");
            let inner = |b: usize| {
                sets.iter()
                    .any(|o| o.len() < inside.len() && o.contains(&b) && o.is_subset(&inside))
            };
            let mut more: Vec<usize> = Vec::new();
            for &b in &inside {
                if cands.contains(&b) || inner(b) {
                    continue;
                }
                let latch = succ[b].contains(&head);
                let joined = preds[b].iter().filter(|q| inside.contains(q)).count() >= 2;
                let after_br = preds[b]
                    .iter()
                    .any(|&q| inside.contains(&q) && matches!(body.blocks[q].term, Term::Br(..)));
                if latch || joined || after_br {
                    more.push(b);
                }
            }
            more.sort_unstable();
            more.truncate(6);
            cands.extend(more);
            let mut inside: Vec<usize> = inside.into_iter().collect();
            inside.sort_unstable();
            CLoop { cands, head, inside }
        })
        .collect()
}

/// The conditions that hold when `e` evaluated to `want`, if evaluating them again has no effect.
fn pure_conditions(p: &Program, e: &Expr, want: bool, out: &mut Vec<(Expr, bool)>) -> bool {
    fn pure(p: &Program, e: &Expr) -> bool {
        match &e.kind {
            EK::Const(_) | EK::Local(_) | EK::Global(_) | EK::Func(_) | EK::Str(_) => true,
            EK::Load(x) => !p.is_volatile(x.ty) && pure(p, x),
            EK::Deref(x)
            | EK::Member(x, _)
            | EK::BitField(x, ..)
            | EK::Addr(x)
            | EK::Cast(x)
            | EK::Neg(x)
            | EK::BitNot(x)
            | EK::LogNot(x) => pure(p, x),
            EK::Bin(_, a, b) | EK::PtrAdd(a, b, _) | EK::PtrDiff(a, b, _) => pure(p, a) && pure(p, b),
            _ => false,
        }
    }
    match &e.kind {
        EK::LogNot(x) => pure_conditions(p, x, !want, out),
        EK::LogAnd(a, b) if want => pure_conditions(p, a, true, out) && pure_conditions(p, b, true, out),
        EK::LogOr(a, b) if !want => pure_conditions(p, a, false, out) && pure_conditions(p, b, false, out),
        _ => {
            if p.is_float(e.ty) || !pure(p, e) {
                return false;
            }
            out.push((e.clone(), want));
            true
        }
    }
}

/// Both polarities of comparisons between locals, constants and their unsigned
/// sums and differences. Evaluating one reads only locals and cannot overflow.
fn simple_facts(p: &Program, fid: u32, body: &Body) -> Vec<(Expr, bool)> {
    fn leaf(p: &Program, e: &Expr) -> bool {
        match &e.kind {
            EK::Const(_) => true,
            EK::Load(x) => matches!(x.kind, EK::Local(_)) && !p.is_volatile(x.ty) && !p.is_float(e.ty),
            EK::Cast(x) => !p.is_float(e.ty) && leaf(p, x),
            _ => false,
        }
    }
    // A bound computed from variables (`i < 1 + n + k`), in an unsigned type, where the
    // sum or difference wraps and is defined whatever the values.
    fn operand(p: &Program, e: &Expr) -> bool {
        use crate::c::ast::BinOp::*;
        match &e.kind {
            EK::Bin(Add | Sub, x, y) => {
                !p.is_float(e.ty) && !p.is_signed(e.ty) && p.is_scalar(e.ty) && operand(p, x) && operand(p, y)
            }
            _ => leaf(p, e),
        }
    }
    fn atoms<'e>(p: &Program, e: &'e Expr, out: &mut Vec<&'e Expr>) {
        use crate::c::ast::BinOp::*;
        match &e.kind {
            EK::LogNot(x) => atoms(p, x, out),
            EK::LogAnd(a, b) | EK::LogOr(a, b) => {
                atoms(p, a, out);
                atoms(p, b, out);
            }
            EK::Cast(x) if !leaf(p, e) => atoms(p, x, out),
            EK::Bin(Eq | Ne | Lt | Le, a, b) if operand(p, a) && operand(p, b) => out.push(e),
            // A bit of a flag word tested (`flags & 16`, `(flags & 16) != 0`).
            EK::Bin(And, a, k) if leaf(p, a) && const_operand(k).is_some() && !p.is_float(e.ty) => out.push(e),
            EK::Bin(Eq | Ne, a, z) if const_operand(z) == Some(0) && matches!(a.kind, EK::Bin(And, ..)) => {
                atoms(p, a, out)
            }
            _ if leaf(p, e) && !matches!(e.kind, EK::Const(_)) => out.push(e),
            _ => {}
        }
    }
    // Signed variables divided, shifted or offset in a comparison (`i < n / 2`, `i + 1 < n`):
    // the binary may compute the quotient as a shift, or compare unsigned, which is the same
    // only for a value that is not negative, and it knows that on the way into the loop.
    fn halved<'e>(p: &Program, e: &'e Expr, out: &mut Vec<&'e Expr>) {
        use crate::c::ast::BinOp::*;
        match &e.kind {
            EK::LogNot(x) | EK::Cast(x) => halved(p, x, out),
            EK::LogAnd(a, b) | EK::LogOr(a, b) | EK::Bin(Eq | Ne | Lt | Le, a, b) => {
                halved(p, a, out);
                halved(p, b, out);
            }
            EK::Bin(Div | Shr, x, k)
                if matches!(k.kind, EK::Const(_)) && leaf(p, x) && p.is_signed(x.ty) && !p.is_float(x.ty) =>
            {
                out.push(x)
            }
            EK::Bin(Add | Sub, x, k)
                if matches!(k.kind, EK::Const(_)) && leaf(p, x) && p.is_signed(x.ty) && !p.is_float(x.ty) =>
            {
                out.push(x)
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    let mut signed = Vec::new();
    for b in &body.blocks {
        if let Term::Br(e, ..) = &b.term {
            atoms(p, e, &mut found);
            halved(p, e, &mut signed);
        }
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    // A variable a `switch` selects on, as a state machine's state: it may stay within the
    // values the cases name (the compiler is free to treat the rest alike, and its code then
    // stores one of them where the source keeps whatever the variable held).
    for b in &body.blocks {
        if let Term::Switch(e, cases, _) = &b.term
            && leaf(p, e)
            && !matches!(e.kind, EK::Const(_))
            && !cases.is_empty()
            && out.len() < 8
        {
            let signed = p.is_signed(e.ty);
            let key = |v: u64| if signed { (v as i64) as i128 } else { v as i128 };
            let (Some(lo), Some(hi)) = (
                cases.iter().map(|c| c.0).min_by_key(|&v| key(v)),
                cases.iter().map(|c| c.1).max_by_key(|&v| key(v)),
            ) else {
                continue;
            };
            let konst = |v: u64| Expr {
                kind: EK::Const(v),
                ty: e.ty,
                loc: e.loc,
            };
            let cmp = |op: BinOp, a: Expr, b: Expr| Expr {
                kind: EK::Bin(op, Box::new(a), Box::new(b)),
                ty: crate::c::ast::INT,
                loc: e.loc,
            };
            out.push((cmp(BinOp::Le, e.clone(), konst(hi)), true));
            out.push((cmp(BinOp::Lt, e.clone(), konst(lo)), false));
        }
    }
    out.extend(constant_ranges(p, fid, body));
    out.extend(flag_masks(p, fid, body));
    for x in signed {
        if seen.insert(format!("sign {:?}", x.kind)) && out.len() < 56 {
            let zero = Expr {
                kind: EK::Const(0),
                ty: x.ty,
                loc: x.loc,
            };
            let neg = Expr {
                kind: EK::Bin(BinOp::Lt, Box::new(x.clone()), Box::new(zero)),
                ty: crate::c::ast::INT,
                loc: x.loc,
            };
            out.push((neg, false));
        }
    }
    // A test such as --cursor >= start compares the updated local. Guess
    // that comparison at the body without repeating the update. As for
    // any other fact, every incoming path has to prove it.
    for block in &body.blocks {
        if let Term::Br(test, ..) = &block.term
            && let EK::Bin(op @ (BinOp::Lt | BinOp::Le), a, b) = &test.kind
            && out.len() < 56
        {
            let right = leaf(p, a);
            let (update, other) = if right { (b, a) } else { (a, b) };
            if let EK::AssignOp(local, _, false) = &update.kind
                && matches!(local.kind, EK::Local(_))
                && !p.is_volatile(local.ty)
                && !p.is_float(local.ty)
                && leaf(p, other)
            {
                let value = Box::new(Expr {
                    kind: EK::Load(local.clone()),
                    ty: update.ty,
                    loc: update.loc,
                });
                let mut cmp = test.clone();
                cmp.kind = if right {
                    EK::Bin(*op, a.clone(), value)
                } else {
                    EK::Bin(*op, value, b.clone())
                };
                out.push((cmp.clone(), true));
                out.push((cmp, false));
            }
        }
    }
    for e in found {
        if seen.insert(format!("{:?}", e.kind)) && out.len() < 56 {
            out.push((e.clone(), true));
            out.push((e.clone(), false));
            // A loop counting up to a bound keeps `i <= n`, though it tests `i < n`.
            if let EK::Bin(op @ (BinOp::Lt | BinOp::Le), a, b) = &e.kind {
                let other = if *op == BinOp::Lt { BinOp::Le } else { BinOp::Lt };
                let mut weak = e.clone();
                weak.kind = EK::Bin(other, a.clone(), b.clone());
                out.push((weak.clone(), true));
                out.push((weak, false));
                // A signed loop counting down through zero can reach its test at
                // -1 but no lower. GCC can test for -1 instead of a negative
                // index. As for the counting-up bound, every arrival must prove it.
                if *op == BinOp::Le && matches!(a.kind, EK::Const(0)) && p.is_signed(a.ty) && p.is_signed(b.ty) {
                    let mut down = e.clone();
                    let mut min = a.clone();
                    min.kind = EK::Const(crate::term::mask(p.bits(a.ty)));
                    down.kind = EK::Bin(BinOp::Le, min, b.clone());
                    out.push((down, true));
                }
            }
        }
    }
    out
}

/// Both polarities of every comparison with a constant of what a local pointer points to
/// (`*p == '\''`, `p[1] == '"'`, a case of `switch (*p)`) that the function branches on: the
/// facts a copy of a loop head entered by jumps needs (see `Copies of a loop head entered by
/// jumps` in the module comment), where the binary goes on knowing what it tested of the next
/// character before its jump.  Evaluating one reads memory: an arrival at which that is not
/// defined already, with nothing more to assume, refutes it (see `arrive`).
fn deref_facts(p: &Program, body: &Body) -> Vec<(Expr, bool)> {
    fn pointed(p: &Program, e: &Expr) -> bool {
        match &e.kind {
            EK::Cast(x) => !p.is_float(e.ty) && pointed(p, x),
            EK::Load(x) if !p.is_volatile(x.ty) && !p.is_float(e.ty) => match &x.kind {
                EK::Deref(a) => match &a.kind {
                    EK::Load(l) => matches!(l.kind, EK::Local(_)),
                    EK::PtrAdd(b, k, _) => {
                        matches!(&b.kind, EK::Load(l) if matches!(l.kind, EK::Local(_)))
                            && matches!(k.kind, EK::Const(_))
                    }
                    _ => false,
                },
                _ => false,
            },
            _ => false,
        }
    }
    fn konst(e: &Expr) -> bool {
        match &e.kind {
            EK::Const(_) => true,
            EK::Cast(x) => konst(x),
            _ => false,
        }
    }
    fn atoms(p: &Program, e: &Expr, out: &mut Vec<Expr>) {
        match &e.kind {
            EK::LogNot(x) | EK::Cast(x) => atoms(p, x, out),
            EK::LogAnd(a, b) | EK::LogOr(a, b) => {
                atoms(p, a, out);
                atoms(p, b, out);
            }
            EK::Bin(BinOp::Eq | BinOp::Ne, a, b) if (pointed(p, a) && konst(b)) || (pointed(p, b) && konst(a)) => {
                out.push(e.clone())
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    for b in &body.blocks {
        match &b.term {
            Term::Br(e, ..) => atoms(p, e, &mut found),
            Term::Switch(e, cases, _) if pointed(p, e) && !p.is_float(e.ty) => {
                for &(lo, _, _) in cases.iter().filter(|c| c.0 == c.1) {
                    found.push(Expr {
                        kind: EK::Bin(
                            BinOp::Eq,
                            Box::new(e.clone()),
                            Box::new(Expr {
                                kind: EK::Const(lo),
                                ty: e.ty,
                                loc: e.loc,
                            }),
                        ),
                        ty: crate::c::ast::INT,
                        loc: e.loc,
                    });
                }
            }
            _ => {}
        }
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for e in found {
        if seen.insert(format!("{:?}", e.kind)) && out.len() < 32 {
            out.push((e.clone(), true));
            out.push((e, false));
        }
    }
    out
}

/// Locals that are only ever given constant values (the state of a state machine): each
/// stays between the least and the greatest of them, once it has been given one.  As every
/// fact these are guesses, proved or dropped with the rest of the relation.
///
/// A truth value (`q = !q`, `q = a < b`) is one of the constants 0 and 1.
///
/// Also a local given constants and otherwise only reflected about a constant (`q = 3 - q`,
/// a quote state toggled between "none" and one kind of quote under a test of its value)
/// or toggled by one (`q ^= 1`): it may stay between the least and the greatest of the
/// constants it is given or compared with for equality.  Whether it does depends on the tests
/// around those updates, which nothing here looks at: it is only a guess like the others.
///
/// Within a small range, the values the local can take neither given nor reached from them by
/// its reflections (staying in the range) are each guessed not to be its value: a quote state
/// given 0 and 3 and toggled by `q = 1 - q` between 0 and 1 is never 2, which gcc knows and
/// makes the toggle a `q ^ 1` that takes no account of 2 (where the source leaves a 2 alone).
/// Like the range, each is a fact of the relation, which the base case and every step must
/// prove; nothing is assumed of the tests that keep the reflections in the range.
fn constant_ranges(p: &Program, fid: u32, body: &Body) -> Vec<(Expr, bool)> {
    fn op_loc(items: &[(u32, Expr)]) -> crate::c::lex::Loc {
        items.first().map(|i| i.1.loc).unwrap_or_default()
    }
    // variable -> (its type and where, the constants assigned), None once anything else is done to it
    let mut vars: BTreeMap<u32, Option<(Expr, Vec<u64>)>> = BTreeMap::new();
    // Variables updated from their own value (see above), and the constants each is tested
    // for equality with.
    let mut moved: BTreeMap<u32, Vec<Refl>> = BTreeMap::new();
    let mut tested: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
    fn constant(e: &Expr) -> Option<u64> {
        match &e.kind {
            EK::Const(k) => Some(*k),
            EK::Cast(x) => constant(x),
            _ => None,
        }
    }
    fn local_read(e: &Expr) -> Option<u32> {
        match &e.kind {
            EK::Load(x) => match x.kind {
                EK::Local(v) => Some(v),
                _ => None,
            },
            EK::Cast(x) => local_read(x),
            _ => None,
        }
    }
    // `K - v` (K not zero: a negated variable has no range of that kind) or `v ^ K`, `K ^ v`
    // of the local `v`.
    fn reflected(e: &Expr, v: u32) -> Option<Refl> {
        match &e.kind {
            EK::Cast(x) => reflected(x, v),
            EK::Bin(BinOp::Sub, a, b) => constant(a)
                .filter(|&k| k != 0 && local_read(b) == Some(v))
                .map(Refl::Sub),
            EK::Bin(BinOp::Xor, a, b) => match (constant(a), constant(b)) {
                (Some(k), _) if local_read(b) == Some(v) => Some(Refl::Xor(k)),
                (_, Some(k)) if local_read(a) == Some(v) => Some(Refl::Xor(k)),
                _ => None,
            },
            _ => None,
        }
    }
    // A truth value (`!x`, a comparison, `&&`, `||`): 0 or 1, as a flag toggled by `q = !q`
    // is.
    fn truth(e: &Expr) -> bool {
        match &e.kind {
            EK::Cast(x) => truth(x),
            EK::LogNot(_) | EK::LogAnd(..) | EK::LogOr(..) => true,
            EK::Bin(BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le, ..) => true,
            _ => false,
        }
    }
    type Vars = BTreeMap<u32, Option<(Expr, Vec<u64>)>>;
    fn walk(e: &Expr, vars: &mut Vars, moved: &mut BTreeMap<u32, Vec<Refl>>, tested: &mut BTreeMap<u32, Vec<u64>>) {
        match &e.kind {
            EK::Assign(l, r) if matches!(l.kind, EK::Local(_)) => {
                let EK::Local(v) = l.kind else { unreachable!() };
                match (
                    constant(r),
                    vars.entry(v).or_insert_with(|| Some(((**l).clone(), Vec::new()))),
                ) {
                    (Some(k), Some((_, ks))) => ks.push(k),
                    (None, Some((_, ks))) if truth(r) => ks.extend([0, 1]),
                    (None, Some(_)) if let Some(f) = reflected(r, v) => {
                        moved.entry(v).or_default().push(f);
                    }
                    (_, slot) => *slot = None,
                }
                walk(r, vars, moved, tested);
            }
            EK::Bin(BinOp::Eq | BinOp::Ne, a, b) => {
                for (x, k) in [(a, b), (b, a)] {
                    if let (Some(v), Some(k)) = (local_read(x), constant(k)) {
                        tested.entry(v).or_default().push(k);
                    }
                }
                walk(a, vars, moved, tested);
                walk(b, vars, moved, tested);
            }
            // (read)
            EK::Load(x) if matches!(x.kind, EK::Local(_)) => {}
            // (anything else done with the variable: its address taken, modified in place)
            EK::Local(v) => {
                vars.insert(*v, None);
            }
            _ => e.children().into_iter().for_each(|c| walk(c, vars, moved, tested)),
        }
    }
    for b in &body.blocks {
        for op in &b.ops {
            match &op.kind {
                crate::c::ast::OpKind::Eval(e) => walk(e, &mut vars, &mut moved, &mut tested),
                crate::c::ast::OpKind::Init { var, items, zero } => {
                    let local = &p.funcs[fid as usize].locals[*var as usize];
                    let lv = Expr {
                        kind: EK::Local(*var),
                        ty: local.ty,
                        loc: op_loc(items),
                    };
                    let k = match &items[..] {
                        [] if *zero => Some(0),
                        [(0, e)] => constant(e),
                        _ => None,
                    };
                    match (k, vars.entry(*var).or_insert_with(|| Some((lv, Vec::new())))) {
                        (Some(k), Some((_, ks))) => ks.push(k),
                        (_, slot) => *slot = None,
                    }
                    items
                        .iter()
                        .for_each(|i| walk(&i.1, &mut vars, &mut moved, &mut tested));
                }
            }
        }
        match &b.term {
            Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => walk(e, &mut vars, &mut moved, &mut tested),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for (v, slot) in vars {
        let Some((lv, mut ks)) = slot else { continue };
        let refls = moved.get(&v).cloned().unwrap_or_default();
        let given = ks.clone();
        if !refls.is_empty() {
            ks.extend(tested.get(&v).into_iter().flatten());
        }
        let w = p.size_of(lv.ty).unwrap_or(0) * 8;
        if ks.len() < 2 || !(8..=32).contains(&w) || p.is_volatile(lv.ty) || p.is_float(lv.ty) || out.len() >= 8 {
            continue;
        }
        let signed = p.is_signed(lv.ty);
        let key = |v: u64| {
            let v = v & crate::term::mask(w as u8);
            if signed {
                crate::term::sext64(v, w as u8) as i128
            } else {
                v as i128
            }
        };
        let (lo, hi) = (
            ks.iter().copied().min_by_key(|&v| key(v)).expect("two constants"),
            ks.iter().copied().max_by_key(|&v| key(v)).expect("two constants"),
        );
        let ty = lv.ty;
        let loc = lv.loc;
        let load = Expr {
            kind: EK::Load(Box::new(lv)),
            ty,
            loc,
        };
        let cmp = |op: BinOp, k: u64| Expr {
            kind: EK::Bin(
                op,
                Box::new(load.clone()),
                Box::new(Expr {
                    kind: EK::Const(k),
                    ty,
                    loc,
                }),
            ),
            ty: crate::c::ast::INT,
            loc,
        };
        out.push((cmp(BinOp::Le, hi), true));
        out.push((cmp(BinOp::Lt, lo), false));
        // (the values of a small range it never takes, see above)
        let (klo, khi) = (key(lo), key(hi));
        if khi - klo < 16 {
            let m = crate::term::mask(w as u8);
            let mut vals: BTreeSet<i128> = given.iter().map(|&k| key(k)).collect();
            loop {
                let next: Vec<i128> = (vals.iter())
                    .flat_map(|&x| refls.iter().map(move |f| f.apply(x as u64)))
                    .map(|y| key(y & m))
                    .filter(|y| (klo..=khi).contains(y) && !vals.contains(y))
                    .collect();
                if next.is_empty() {
                    break;
                }
                vals.extend(next);
            }
            for k in (klo..=khi).filter(|k| !vals.contains(k)).take(4) {
                out.push((cmp(BinOp::Eq, k as u64 & m), false));
            }
        }
    }
    out
}

/// A local updated from its own value, as `constant_ranges` looks for: `v = K - v`, `v = v ^ K`.
#[derive(Clone, Copy)]
enum Refl {
    Sub(u64),
    Xor(u64),
}

impl Refl {
    fn apply(self, x: u64) -> u64 {
        match self {
            Refl::Sub(k) => k.wrapping_sub(x),
            Refl::Xor(k) => k ^ x,
        }
    }
}

/// Flag words: locals that are only ever given constants or have constant bits set in them
/// (`v |= K`, `v = v | K`) or cleared (`v &= K`), and are set at least once that way.  Such a
/// local has no bit outside those of the constants it is given or has set, once it has been
/// given one: the fact `(v & ~M) == 0`.  gcc relies on it: where `flags & 2` was tested clear,
/// only bit 0 may be set, so `flags |= 1` becomes `flags = 1` (`compile_trailer_paren_helper`'s
/// `star_flags`).  As every fact this is a guess, proved by the base case and every step or
/// dropped; a local that starts without a value fails the base case.
fn flag_masks(p: &Program, fid: u32, body: &Body) -> Vec<(Expr, bool)> {
    fn constant(e: &Expr) -> Option<u64> {
        match &e.kind {
            EK::Const(k) => Some(*k),
            EK::Cast(x) => constant(x),
            _ => None,
        }
    }
    fn is_prev(e: &Expr) -> bool {
        match &e.kind {
            EK::Prev => true,
            EK::Cast(x) => is_prev(x),
            _ => false,
        }
    }
    fn reads(e: &Expr, v: u32) -> bool {
        match &e.kind {
            EK::Load(x) => matches!(x.kind, EK::Local(u) if u == v),
            EK::Cast(x) => reads(x, v),
            _ => false,
        }
    }
    // The constant `K` of `old | K` or `old & K` (`old` is `Prev`, or a read of `v`): Some((K,
    // is an or)).
    fn update(e: &Expr, v: Option<u32>) -> Option<(u64, bool)> {
        let old = |x: &Expr| match v {
            None => is_prev(x),
            Some(v) => reads(x, v),
        };
        match &e.kind {
            EK::Cast(x) => update(x, v),
            EK::Bin(op @ (BinOp::Or | BinOp::And), a, b) => {
                let k = match (constant(a), constant(b)) {
                    (Some(k), _) if old(b) => k,
                    (_, Some(k)) if old(a) => k,
                    _ => return None,
                };
                Some((k, *op == BinOp::Or))
            }
            _ => None,
        }
    }
    // variable -> (its lvalue, the bits it may be given, whether a bit is set in place), None
    // once anything else is done to it
    type Vars = BTreeMap<u32, Option<(Expr, u64, bool)>>;
    fn walk(e: &Expr, vars: &mut Vars) {
        match &e.kind {
            EK::Assign(l, r) if matches!(l.kind, EK::Local(_)) => {
                let EK::Local(v) = l.kind else { unreachable!() };
                let slot = vars.entry(v).or_insert_with(|| Some(((**l).clone(), 0, false)));
                match (constant(r), update(r, Some(v)), slot) {
                    (Some(k), _, Some((_, m, _))) => *m |= k,
                    (None, Some((k, or)), Some((_, m, set))) => {
                        if or {
                            *m |= k;
                            *set = true;
                        }
                    }
                    (_, _, slot) => *slot = None,
                }
                walk(r, vars);
            }
            EK::AssignOp(l, r, _) if matches!(l.kind, EK::Local(_)) => {
                let EK::Local(v) = l.kind else { unreachable!() };
                let slot = vars.entry(v).or_insert_with(|| Some(((**l).clone(), 0, false)));
                match (update(r, None), slot) {
                    (Some((k, or)), Some((_, m, set))) => {
                        if or {
                            *m |= k;
                            *set = true;
                        }
                    }
                    (_, slot) => *slot = None,
                }
                walk(r, vars);
            }
            // (read)
            EK::Load(x) if matches!(x.kind, EK::Local(_)) => {}
            // (anything else done with the variable: its address taken)
            EK::Local(v) => {
                vars.insert(*v, None);
            }
            _ => e.children().into_iter().for_each(|c| walk(c, vars)),
        }
    }
    let mut vars: Vars = BTreeMap::new();
    for b in &body.blocks {
        for op in &b.ops {
            match &op.kind {
                crate::c::ast::OpKind::Eval(e) => walk(e, &mut vars),
                crate::c::ast::OpKind::Init { var, items, zero } => {
                    let local = &p.funcs[fid as usize].locals[*var as usize];
                    let k = match &items[..] {
                        [] if *zero => Some(0),
                        [(0, e)] => constant(e),
                        _ => None,
                    };
                    let lv = Expr {
                        kind: EK::Local(*var),
                        ty: local.ty,
                        loc: items.first().map(|i| i.1.loc).unwrap_or_default(),
                    };
                    match (k, vars.entry(*var).or_insert_with(|| Some((lv, 0, false)))) {
                        (Some(k), Some((_, m, _))) => *m |= k,
                        (_, slot) => *slot = None,
                    }
                    items.iter().for_each(|i| walk(&i.1, &mut vars));
                }
            }
        }
        match &b.term {
            Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => walk(e, &mut vars),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for (_, slot) in vars {
        let Some((lv, m, true)) = slot else { continue };
        let w = p.size_of(lv.ty).unwrap_or(0) * 8;
        if !(8..=32).contains(&w) || p.is_volatile(lv.ty) || p.is_float(lv.ty) || !p.is_scalar(lv.ty) {
            continue;
        }
        let rest = !m & crate::term::mask(w as u8);
        if rest == 0 || out.len() >= 4 {
            continue;
        }
        let (ty, loc) = (lv.ty, lv.loc);
        let load = Expr {
            kind: EK::Load(Box::new(lv)),
            ty,
            loc,
        };
        let k = Expr {
            kind: EK::Const(rest),
            ty,
            loc,
        };
        out.push((
            Expr {
                kind: EK::Bin(BinOp::And, Box::new(load), Box::new(k)),
                ty,
                loc,
            },
            false,
        ));
    }
    out
}

/// The value of a side-effect-free expression of the source in a given state of its memory.
/// This is a function of the state and nothing more: it assumes nothing about the pointers it
/// goes through, and need not be what the C semantics would give where that is undefined.  It
/// only serves to state candidate facts, which are proved before they are relied upon.
fn value_of(ctx: &mut Ctx, job: &Job, sc: &Frame, mem: &Mem, e: &Expr) -> Option<T> {
    let p = job.prog;
    fn addr(ctx: &mut Ctx, job: &Job, sc: &Frame, mem: &Mem, e: &Expr) -> Option<T> {
        match &e.kind {
            EK::Local(i) => local_base(ctx, job.prog, sc, *i as usize),
            EK::Global(g) => job.env.global_addr[*g as usize].map(|a| ctx.tm.konst(32, a as u64)),
            EK::Deref(x) => value_of(ctx, job, sc, mem, x),
            EK::Member(x, off) => {
                let a = addr(ctx, job, sc, mem, x)?;
                Some(ctx.tm.add_const(a, *off as u64))
            }
            _ => None,
        }
    }
    if p.is_float(e.ty) {
        return None;
    }
    let load = |ctx: &mut Ctx, a: T, size: u8| {
        // An expression elsewhere in the function can dereference a local
        // not initialized yet at this cut. Skip that candidate before the
        // symbolic load explores every possible alias of the pointer.
        if ctx.mentions_uninit(a) {
            return None;
        }
        let env = job.env;
        let epoch = mem.epoch;
        let mut init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, epoch);
        Some(ctx.mem_read(mem, a, size, &mut init))
    };
    match &e.kind {
        EK::Const(c) => Some(ctx.tm.konst(p.bits(e.ty), *c)),
        EK::Addr(x) => addr(ctx, job, sc, mem, x),
        // A bit-field, read as the source reads one (`CExec::bf_read`): the bytes that hold
        // it, the field's bits, converted to its type.
        EK::Load(x) if let EK::BitField(b, off, bit, w) = &x.kind => {
            let n = (*bit as u32 + *w as u32).div_ceil(8);
            if p.is_volatile(x.ty) || !p.is_scalar(e.ty) || !matches!(n, 1 | 2 | 4) || *w == 0 {
                return None;
            }
            let a = addr(ctx, job, sc, mem, b)?;
            let a = ctx.tm.add_const(a, *off as u64);
            let unit = load(ctx, a, n as u8)?;
            let f = ctx.tm.extract(unit, *bit, *w);
            Some(ctx.tm.resize(f, p.bits(e.ty), p.is_signed(e.ty)))
        }
        EK::Load(x) => {
            if p.is_volatile(x.ty) || !p.is_scalar(e.ty) {
                return None;
            }
            let size = p.size_of(e.ty).filter(|s| matches!(s, 1 | 2 | 4))?;
            let a = addr(ctx, job, sc, mem, x)?;
            load(ctx, a, size as u8)
        }
        EK::Cast(x) => {
            if p.is_float(x.ty) || !p.is_scalar(e.ty) || !p.is_scalar(x.ty) || matches!(p.ty(e.ty), Type::Bool) {
                return None;
            }
            let v = value_of(ctx, job, sc, mem, x)?;
            Some(ctx.tm.resize(v, p.bits(e.ty), p.is_signed(x.ty)))
        }
        EK::Bin(op, a, b) => {
            let (x, y) = (value_of(ctx, job, sc, mem, a)?, value_of(ctx, job, sc, mem, b)?);
            if ctx.tm.width(x) != ctx.tm.width(y) {
                return None;
            }
            let w = ctx.tm.width(x) as u64;
            let signed = p.is_signed(a.ty);
            Some(match op {
                BinOp::Add => ctx.tm.add(x, y),
                BinOp::Sub => ctx.tm.sub(x, y),
                BinOp::Mul => ctx.tm.mul(x, y),
                BinOp::And => ctx.tm.and(x, y),
                BinOp::Or => ctx.tm.or(x, y),
                BinOp::Xor => ctx.tm.xor(x, y),
                // (by a constant the operation is defined for, as `simple` admits them)
                BinOp::Div if !signed && ctx.tm.as_const(y).is_some_and(|c| c != 0) => ctx.tm.udiv(x, y),
                BinOp::Rem if !signed && ctx.tm.as_const(y).is_some_and(u64::is_power_of_two) => ctx.tm.urem(x, y),
                BinOp::Shl if ctx.tm.as_const(y).is_some_and(|c| c < w) => ctx.tm.shl(x, y),
                BinOp::Shr if ctx.tm.as_const(y).is_some_and(|c| c < w) => {
                    if signed {
                        ctx.tm.ashr(x, y)
                    } else {
                        ctx.tm.lshr(x, y)
                    }
                }
                _ => return None,
            })
        }
        EK::LogNot(x) if !p.is_float(x.ty) && p.is_scalar(x.ty) && p.is_scalar(e.ty) => {
            let v = value_of(ctx, job, sc, mem, x)?;
            let zero = ctx.tm.konst(ctx.tm.width(v), 0);
            let z = ctx.tm.eq(v, zero);
            Some(ctx.tm.zext(z, p.bits(e.ty)))
        }
        EK::PtrAdd(a, i, size) => {
            let (x, y) = (value_of(ctx, job, sc, mem, a)?, value_of(ctx, job, sc, mem, i)?);
            if ctx.tm.width(x) != 32 {
                return None;
            }
            let y = ctx.tm.resize(y, 32, p.is_signed(i.ty));
            let scaled = ctx.tm.scale(y, *size as u64);
            Some(ctx.tm.add(x, scaled))
        }
        _ => None,
    }
}

/// The value of a constant operand, through conversions.
fn const_operand(e: &Expr) -> Option<u64> {
    match &e.kind {
        EK::Const(c) => Some(*c),
        EK::Cast(x) => const_operand(x),
        _ => None,
    }
}

/// Expressions of the function whose value the machine code may keep in a register or a stack
/// slot across the iterations of a loop: every side-effect-free subexpression that is more than
/// a variable or a constant, and the address of whatever is read through a pointer.
fn value_exprs(p: &Program, body: &Body, at: usize, exposed: bool, caller: bool, scan: bool) -> Vec<Expr> {
    fn simple(p: &Program, e: &Expr) -> bool {
        match &e.kind {
            EK::Const(_) | EK::Local(_) | EK::Global(_) => true,
            EK::Load(x) => !p.is_volatile(x.ty) && simple(p, x),
            EK::Deref(x) | EK::Member(x, _) | EK::Addr(x) | EK::Cast(x) => simple(p, x),
            // (a bit-field read: `Load` of it, see `value_of`; never its address)
            EK::BitField(x, ..) => simple(p, x),
            EK::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::And | BinOp::Or | BinOp::Xor, a, b) => {
                simple(p, a) && simple(p, b)
            }
            // An index into a packed table can stay in registers as
            // both the byte index and the position within that byte.
            EK::Bin(BinOp::Rem, a, b) => {
                !p.is_signed(a.ty) && simple(p, a) && const_operand(b).is_some_and(u64::is_power_of_two)
            }
            EK::Bin(BinOp::Div | BinOp::Shl | BinOp::Shr, a, b) => simple(p, a) && const_operand(b).is_some(),
            EK::PtrAdd(a, b, _) => simple(p, a) && simple(p, b),
            // (`!flag` passed on, as a tail call that turns into a loop does with a negated
            // parameter: the machine code keeps the negation in a register)
            EK::LogNot(x) => simple(p, x),
            _ => false,
        }
    }
    fn walk(p: &Program, e: &Expr, out: &mut Vec<Expr>) {
        let children: Vec<&Expr> = match &e.kind {
            EK::Deref(x)
            | EK::Member(x, _)
            | EK::BitField(x, ..)
            | EK::Addr(x)
            | EK::Load(x)
            | EK::Cast(x)
            | EK::Neg(x)
            | EK::BitNot(x)
            | EK::LogNot(x) => vec![x],
            EK::Bin(_, a, b)
            | EK::PtrAdd(a, b, _)
            | EK::PtrDiff(a, b, _)
            | EK::LogAnd(a, b)
            | EK::LogOr(a, b)
            | EK::Comma(a, b)
            | EK::Assign(a, b)
            | EK::AssignOp(a, b, _) => vec![a, b],
            EK::Cond(a, b, c) => vec![a, b, c],
            EK::Call(f, args) => std::iter::once(&**f).chain(args.iter()).collect(),
            _ => Vec::new(),
        };
        for c in children {
            walk(p, c, out);
        }
        // (The value a member the function stores to has in memory: `emit->pass = pass`, the
        // member read again by the code after each store through a pointer that may point
        // at it, where the source reads it inside a callee it follows.)
        if let EK::Assign(a, _) = &e.kind
            && matches!(a.kind, EK::Member(..) | EK::Deref(_))
            && simple(p, a)
            && p.is_scalar(a.ty)
            && !p.is_float(a.ty)
            && !p.is_volatile(a.ty)
        {
            out.push(Expr {
                kind: EK::Load(Box::new((**a).clone())),
                ty: a.ty,
                loc: a.loc,
            });
        }
        if !simple(p, e) || p.is_float(e.ty) {
            return;
        }
        match &e.kind {
            // The address of what is accessed, and what is read through a pointer.
            EK::Deref(_) | EK::Member(..) => {
                let mut a = e.clone();
                a.kind = EK::Addr(Box::new(e.clone()));
                out.push(a);
            }
            EK::Load(x) if !matches!(x.kind, EK::Local(_)) => out.push(e.clone()),
            EK::Bin(..) | EK::PtrAdd(..) | EK::LogNot(_) => out.push(e.clone()),
            EK::Cast(x) if !matches!(x.kind, EK::Const(_)) && p.is_scalar(e.ty) && p.bits(e.ty) != p.bits(x.ty) => {
                out.push(e.clone())
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    for b in &body.blocks {
        for op in &b.ops {
            match &op.kind {
                crate::c::ast::OpKind::Eval(e) => walk(p, e, &mut found),
                crate::c::ast::OpKind::Init { items, .. } => {
                    for (_, e) in items {
                        walk(p, e, &mut found);
                    }
                }
            }
        }
        match &b.term {
            Term::Br(e, ..) | Term::Switch(e, ..) => walk(p, e, &mut found),
            Term::Ret(Some(e)) => walk(p, e, &mut found),
            _ => {}
        }
    }
    // With exposed objects, a speculative read through a pointer loaded
    // from memory (p->q->x) can build a choice over many possible aliases
    // at every cut, even in unrelated arms of a switch. In a crowded list
    // skip these guesses outside the loop tests. This limits discovery
    // only. Every relation still has to pass the base and step checks.
    fn indirect(e: &Expr, through: bool) -> bool {
        if through && matches!(&e.kind, EK::Load(x) if !matches!(x.kind, EK::Local(_))) {
            return true;
        }
        let through = through || matches!(e.kind, EK::Deref(_));
        e.children().into_iter().any(|child| indirect(child, through))
    }
    // Give the bound tested at this cut priority when space is tight.
    // An enclosing loop's bound can also be live at an inner cut.
    const LIMIT: usize = 96;
    let n = found.len();
    if n > LIMIT {
        if let Some(b) = body.blocks.get(at)
            && let Term::Br(e, ..) = &b.term
        {
            walk(p, e, &mut found);
            // A masked index used for the load at the head can
            // still be in a register for the next test in the body.
            for next in successors(&b.term) {
                if let Term::Br(ref test, ..) = body.blocks[next].term
                    && matches!(test.kind, EK::Bin(BinOp::And, ..))
                {
                    walk(p, test, &mut found);
                }
            }
        }
        if exposed {
            for l in c_loops(body) {
                // Only grouped scans use the initialized element pointer as a candidate.
                // Extra expressions can displace relations on ordinary guard loops.
                if scan
                    && l.inside.contains(&at)
                    && let Some(&first) = l.cands.first()
                {
                    for op in &body.blocks[first].ops {
                        if let crate::c::ast::OpKind::Init { items, .. } = &op.kind {
                            for (_, e) in items
                                .iter()
                                .filter(|(_, e)| matches!(&e.kind, EK::Addr(_) | EK::PtrAdd(..)))
                            {
                                walk(p, e, &mut found);
                            }
                        }
                    }
                }
                if l.head != at
                    && l.inside.contains(&at)
                    && let Term::Br(e, ..) = &body.blocks[l.head].term
                {
                    walk(p, e, &mut found);
                }
            }
            // A bound of the following loop can be computed before this
            // one. Give nearby tests the same chance as enclosing tests.
            if caller {
                for b in body.blocks.iter().skip(at.saturating_sub(6)).take(12) {
                    for op in &b.ops {
                        match &op.kind {
                            crate::c::ast::OpKind::Eval(e) => walk(p, e, &mut found),
                            crate::c::ast::OpKind::Init { items, .. } => {
                                for (_, e) in items {
                                    walk(p, e, &mut found);
                                }
                            }
                        }
                    }
                }
            }
            for b in body.blocks.iter().skip(at + 1).take(10) {
                if let Term::Br(e, ..) = &b.term {
                    walk(p, e, &mut found);
                }
            }
        }
        found.rotate_left(n);
    }
    let tests = found.len() - n;
    let mut seen = HashSet::new();
    found
        .into_iter()
        .enumerate()
        .filter(|(_, e)| seen.insert(format!("{:?}", e.kind)))
        .take(LIMIT)
        .filter_map(|(i, e)| (!exposed || n <= LIMIT || i < tests || !indirect(&e, false)).then_some(e))
        .collect()
}

/// Expressions `*(uintN_t *)((char *)p + d)`, `p` a pointer local of the innermost activation
/// of a cut point, for the loads of memory the machine code has in a location at the first
/// arrival (`mv1`) whose address is `p`'s value there plus a constant: a member read through a
/// parameter in a function the source calls inline (`lex->chr0` in `is_end(lex)`), which the
/// machine code keeps in a register across the loop and reads again after each call that may
/// change it.  The function's own expressions (`value_exprs`) do not name it.  Like every
/// expression of `Cut::exprs`, only where to look: a `Cand::Val` of one is a guess that the
/// base case and the step check at every arrival, the value read from the source's memory
/// there.
fn member_loads(
    ctx: &mut Ctx,
    job: &Job,
    frames: &[Frame],
    named: &HashMap<T, (usize, usize)>,
    (c_locs, cv1): (&[Loc], &[T]),
    mv1: &[T],
    have: &[Expr],
) -> Vec<Expr> {
    let p = job.prog;
    let inner = frames.len() - 1;
    let fid = frames[inner].fid as usize;
    let mut out: Vec<Expr> = Vec::new();
    let loc = crate::c::lex::Loc { file: 0, line: 0 };
    let e = |kind: EK, ty| Expr { kind, ty, loc };
    // (And the loads among the terms of a sum: a count read from memory that the machine
    // code keeps less one, or scaled and added to a pointer, see `Cand::LinE`.)
    let mut vals: Vec<T> = Vec::new();
    for &v in mv1 {
        vals.push(v);
        if let Node::Sum(ts, _) = ctx.tm.node(v) {
            vals.extend(ts.iter().map(|&(t, _)| t).filter(|t| !mv1.contains(t)));
        }
    }
    for v in vals {
        let (load, ty) = match *ctx.tm.node(v) {
            Node::ZExt(x) if matches!(ctx.tm.node(x), Node::Load(..)) => match ctx.tm.width(x) {
                8 => (x, crate::c::ast::UCHAR),
                16 => (x, crate::c::ast::USHORT),
                _ => continue,
            },
            Node::Load(..) if ctx.tm.width(v) == 32 => (v, crate::c::ast::UINT),
            _ => continue,
        };
        let Node::Load(_, addr) = *ctx.tm.node(load) else {
            continue;
        };
        for (j, l) in c_locs.iter().enumerate() {
            let Place::Mem { base, off: 0, size: 4 } = l.place else {
                continue;
            };
            let Some(&(k, i)) = named.get(&base) else { continue };
            if k != inner || !matches!(p.ty(p.funcs[fid].locals[i].ty), Type::Ptr(_)) {
                continue;
            }
            let Some(d) = ctx.tm.const_diff(addr, cv1[j]) else {
                continue;
            };
            if crate::term::sext64(d, 32).unsigned_abs() >= 4096 {
                continue;
            }
            let ptr = e(
                EK::Load(Box::new(e(EK::Local(i as u32), p.funcs[fid].locals[i].ty))),
                p.funcs[fid].locals[i].ty,
            );
            let at = e(
                EK::Bin(
                    BinOp::Add,
                    Box::new(ptr),
                    Box::new(e(EK::Const(d & 0xffff_ffff), crate::c::ast::UINT)),
                ),
                crate::c::ast::UINT,
            );
            let x = e(EK::Load(Box::new(e(EK::Deref(Box::new(at)), ty))), ty);
            let key = format!("{:?}", x.kind);
            if !have.iter().chain(&out).any(|h| format!("{:?}", h.kind) == key) && out.len() < 8 {
                out.push(x);
            }
        }
    }
    out
}

/// Could `t` be the address of (part of) a private object?  Indeterminate contents of private
/// memory are values, not addresses.
pub(super) fn may_point_private(ctx: &Ctx, t: T) -> bool {
    may_point_private_besides(ctx, t, &[])
}

/// Could the value of `t` be the address of (part of) a private object, judged only by the
/// subterms whose value can become part of `t`'s: like `may_point_private`, but a private
/// address that only decides something does not count.
///
/// Sound: the value of an if-then-else is that of one of its arms, whatever its condition
/// mentions; a comparison is 0 or 1, never an address; and a load from memory whose contents
/// are not known (`Node::Load`) yields what the memory holds, not its address, so its
/// address does not count either.  (What unknown contents may hold is the memory model's
/// concern, as anywhere else: they are values of unknown origin, which may point only into
/// the objects visible to external code, and a fresh value in a state a step starts from
/// counts as such, see `start_state`.)  Every other operation is walked into as before, so
/// a value computed from a private address in any other way (a sum, a mask, a shift) still
/// counts.
/// Whether a path of the step from a cut point may have read one of the cut's stale frame
/// cells (`Cut::stale_mem`) before writing it, or let a callee read it.  The path's accesses
/// to the frame (`Machine::trace`, kept for such steps: `SegInit::trace`) are gone through in
/// order; a byte of a stale cell is no longer stale once a store at a known offset covers it.
///
/// Why such a cell may start the step with any value (the relation says nothing of it): the
/// step's behaviour does not depend on what the cell holds when no instruction reads it before
/// writing it and nothing else reads it.  A read at an offset that is not a constant may be of
/// one of those cells and counts as a read of it; so does any event (a call; the driver's
/// reads on the code's behalf, such as a stack argument read with `Machine::read32`, are not
/// traced) while a stale byte is left, and so does a path without the trace.  The cells are
/// below the stack pointer of the loop head, where a callee followed in the loop (a nested
/// function GCC keeps apart, called with the frame in r12) leaves the registers it saved, a
/// stack address among them.
fn stale_cell_read(m: &crate::thumb::exec::Machine, cells: &[(i64, u8)]) -> bool {
    let Some(trace) = &m.trace else {
        return true;
    };
    let mut stale: BTreeSet<i64> = BTreeSet::new();
    for &(off, size) in cells {
        stale.extend(off..off + size as i64);
    }
    let mut ev = 0;
    for a in trace {
        if a.ev != ev && !stale.is_empty() {
            return true;
        }
        ev = a.ev;
        // (A frame released by a call that may return twice: no access, see `record_rt`.)
        if a.size == 0 {
            continue;
        }
        match (a.write, a.off) {
            (false, None) => return true,
            (false, Some(o)) => {
                if stale.range(o..o + a.size as i64).next().is_some() {
                    return true;
                }
            }
            (true, Some(o)) => {
                for b in o..o + a.size as i64 {
                    stale.remove(&b);
                }
            }
            (true, None) => {}
        }
    }
    m.nev != ev && !stale.is_empty()
}

fn may_hold_private(ctx: &Ctx, t: T) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![t];
    while let Some(x) = stack.pop() {
        if !seen.insert(x) {
            continue;
        }
        if ctx.private_bases.contains(&x) {
            return true;
        }
        match ctx.tm.node(x) {
            Node::Load(..) | Node::Eq(..) | Node::Ult(..) | Node::Slt(..) => {}
            &Node::Ite(_, a, b) => {
                stack.push(a);
                stack.push(b);
            }
            n => crate::bv::Prover::push_children(n, &mut stack),
        }
    }
    false
}

/// The same, for private objects other than those listed.
fn may_point_private_besides(ctx: &Ctx, t: T, allowed: &[T]) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![t];
    while let Some(x) = stack.pop() {
        if !seen.insert(x) {
            continue;
        }
        if ctx.private_bases.contains(&x) && !allowed.contains(&x) {
            return true;
        }
        if let Node::Load(m, _) = ctx.tm.node(x)
            && *m >= crate::sym::UNINIT_EPOCH
        {
            continue;
        }
        crate::bv::Prover::push_children(ctx.tm.node(x), &mut stack);
    }
    false
}

fn apply_view(ctx: &mut Ctx, v: T, view: View, w: u8) -> Option<T> {
    let vw = ctx.tm.width(v);
    match view {
        View::Same => (vw == w).then_some(v),
        View::Zext => (vw < w).then(|| ctx.tm.resize(v, w, false)),
        View::Sext => (vw < w).then(|| ctx.tm.resize(v, w, true)),
        View::Part(lo) => (lo as u32 + w as u32 <= vw as u32 && vw > w).then(|| ctx.tm.extract(v, lo, w)),
        View::Low(bits) => (vw > bits && w >= bits).then(|| {
            let lo = ctx.tm.extract(v, 0, bits);
            ctx.tm.resize(lo, w, false)
        }),
        View::Masked(_) | View::Flag(_) => None,
    }
}

/// For a machine location related by `Cand::Rel(j, View::Masked(mask))`: the source value's
/// bits of the mask, with the others taken from `rest` (what the location holds at an
/// arrival, to compare the bits of the mask only; an unknown in the start state).
///
/// For `View::Flag(b)`: bit `b` of the location is the source value and the others are from
/// `rest`, where the source value is 0 or 1; where it is not, `rest + 1`, which differs from
/// `rest` (an arrival, which compares the location with what this gives for `rest` the value
/// it holds, refutes the relation there; the start state assumes the source value is 0 or 1,
/// see `flag_range`).
fn masked_value(ctx: &mut Ctx, cand: &Cand, cvals: &[T], rest: T) -> Option<T> {
    if let &Cand::Rel(j, View::Flag(b)) = cand {
        let v = *cvals.get(j)?;
        if ctx.tm.width(v) > 32 || ctx.tm.width(rest) != 32 || b >= 32 {
            return None;
        }
        let v = ctx.tm.resize(v, 32, false);
        let ok = flag_range(ctx, cand, cvals)?;
        let other = ctx.tm.konst(32, !(1u64 << b) & 0xffff_ffff);
        let keep = ctx.tm.and(rest, other);
        let sh = ctx.tm.konst(32, b as u64);
        let bit = ctx.tm.shl(v, sh);
        let set = ctx.tm.or(keep, bit);
        let one = ctx.tm.konst(32, 1);
        let bad = ctx.tm.add(rest, one);
        return Some(ctx.tm.ite(ok, set, bad));
    }
    let &Cand::Rel(j, View::Masked(mask)) = cand else {
        return None;
    };
    let v = *cvals.get(j)?;
    // (A narrower source value is zero-extended, its mask within its bits: an 8-bit counter
    // whose low byte the binary keeps in a word it counts on without wrapping.)
    let vw = ctx.tm.width(v);
    if vw > 32 || (vw < 32 && u64::from(mask) >> vw != 0) || ctx.tm.width(rest) != 32 {
        return None;
    }
    let v = ctx.tm.resize(v, 32, false);
    let keep = ctx.tm.konst(32, mask as u64);
    let other = ctx.tm.konst(32, !mask as u64);
    let a = ctx.tm.and(v, keep);
    let b = ctx.tm.and(rest, other);
    Some(ctx.tm.or(a, b))
}

/// For `View::Flag`: the source value is 0 or 1.
fn flag_range(ctx: &mut Ctx, cand: &Cand, cvals: &[T]) -> Option<T> {
    let &Cand::Rel(j, View::Flag(_)) = cand else {
        return None;
    };
    let v = *cvals.get(j)?;
    let w = ctx.tm.width(v);
    let one = ctx.tm.konst(w, 1);
    Some(ctx.tm.ule(v, one))
}

fn views(vw: u8, w: u8) -> Vec<View> {
    if vw == w {
        vec![View::Same]
    } else if vw < w {
        vec![View::Zext, View::Sext]
    } else if vw.is_multiple_of(w) {
        (0..vw / w).map(|i| View::Part(i * w)).collect()
    } else {
        Vec::new()
    }
}

fn c_read(ctx: &mut Ctx, job: &Job, mem: &Mem, place: Place) -> T {
    let Place::Mem { base, off, size } = place else {
        unreachable!("source locations are memory")
    };
    let addr = ctx.tm.add_const(base, off as u64);
    let env = job.env;
    let epoch = mem.epoch;
    let mut init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, epoch);
    ctx.mem_read(mem, addr, size, &mut init)
}

fn m_read(ctx: &mut Ctx, job: &Job, (regs, fregs): (&[T; 16], &[T; 32]), mem: &Mem, place: Place) -> T {
    match place {
        Place::Reg(r) => regs[r as usize],
        Place::FReg(r) => fregs[r as usize],
        Place::Mem { base, off, size } => {
            let addr = ctx.tm.add_const(base, off as u64);
            let mut init = image_init(job.image, mem.epoch, None);
            ctx.mem_read(mem, addr, size, &mut init)
        }
    }
}

/// Bytes of private objects covered by locations, per side.
#[derive(Clone, Default)]
struct Cover(HashMap<T, BTreeSet<i64>>);

impl Cover {
    /// Add locations for the uncovered bytes of `[off, off + size)`.  Returns whether any were added.
    fn add(&mut self, locs: &mut Vec<Loc>, base: T, off: i64, size: u32) -> bool {
        let set = self.0.entry(base).or_default();
        let whole = (0..size as i64).all(|i| !set.contains(&(off + i)));
        let mut push = |off: i64, size: u8| {
            locs.push(Loc {
                place: Place::Mem { base, off, size },
                cands: Vec::new(),
                active: 0,
                refined: false,
            })
        };
        if whole && matches!(size, 1 | 2 | 4 | 8) {
            push(off, size as u8);
            set.extend(off..off + size as i64);
            return true;
        }
        let mut any = false;
        let mut i = 0i64;
        while i < size as i64 {
            let o = off + i;
            if set.contains(&o) {
                i += 1;
                continue;
            }
            // Whole aligned words where possible, single bytes otherwise.
            let word = o & 3 == 0 && i + 4 <= size as i64 && (0..4).all(|k| !set.contains(&(o + k)));
            let n = if word { 4 } else { 1 };
            push(o, n as u8);
            set.extend(o..o + n);
            any = true;
            i += n;
        }
        any
    }
}

/// Written extents of the private objects of `mem`: (base, offset, size).  None if some write is
/// at a non-constant offset of an object not listed in `full`.
fn extents(ctx: &mut Ctx, mem: &Mem, full: &HashSet<T>) -> Option<Vec<(T, i64, u32)>> {
    extents_besides(ctx, mem, full, &[], None)
}

/// The entry stack pointer and the locations of locals bound to the frame.
type FrameObjects<'a> = (T, &'a [(T, i64, u32)]);

/// `extents`, leaving out the stores (and unknown contents) that lie wholly inside one of the
/// `blocks` (address, size): the binary's blocks already covered by the cut relation.
fn extents_besides(
    ctx: &mut Ctx,
    mem: &Mem,
    full: &HashSet<T>,
    blocks: &[(T, T)],
    frame: Option<FrameObjects<'_>>,
) -> Option<Vec<(T, i64, u32)>> {
    let mut out = Vec::new();
    let mut bases: Vec<&T> = mem.private.keys().collect();
    bases.sort_unstable();
    for &base in bases {
        if full.contains(&base) {
            continue;
        }
        for e in &mem.private[&base] {
            // A store through a pointer of unknown target that may land in an exposed object:
            // somewhere in that object, all of whose bytes are then locations.
            if let Some((g, size)) = e.guard
                && size != crate::sym::DYN_GUARD
                && let Some(d) = ctx.tm.const_diff(g, base)
            {
                out.push((base, d as u32 as i32 as i64, size));
                continue;
            }
            if !blocks.is_empty() && (e.havoc.is_some() || ctx.tm.const_diff(e.addr, base).is_none()) {
                let n = ctx.tm.konst(32, e.size as u64);
                let within = blocks.iter().any(|&(at, bsize)| {
                    if let Some(h) = &e.havoc {
                        return e.addr == at && h.size == bsize;
                    }
                    if e.guard.is_some() {
                        return false;
                    }
                    let off = ctx.tm.sub(e.addr, at);
                    let fits = ctx.tm.ule(n, bsize);
                    let room = ctx.tm.sub(bsize, n);
                    let low = ctx.tm.ule(off, room);
                    let inside = ctx.tm.and(fits, low);
                    ctx.implied(inside)
                });
                if within {
                    continue;
                }
            }
            if let Some(d) = ctx.tm.const_diff(e.addr, base) {
                out.push((base, d as u32 as i32 as i64, e.size as u32));
                continue;
            }
            // A computed store in a bound local is covered by the extent of the whole
            // local, including when it is out of scope at the destination cut.
            let (sp0, locals) = frame.filter(|(sp0, _)| base == *sp0 && e.havoc.is_none() && e.guard.is_none())?;
            let extent = locals.iter().find_map(|&(_, off, size)| {
                let remaining = size.checked_sub(u32::from(e.size))?;
                let addr = ctx.tm.add_const(sp0, off as u64);
                let index = ctx.tm.sub(e.addr, addr);
                let limit = ctx.tm.konst(32, u64::from(remaining));
                let inside = ctx.tm.ule(index, limit);
                (ctx.tm.is_true(inside) || ctx.implied(inside)).then_some((base, off, size))
            })?;
            if !out.contains(&extent) {
                out.push(extent);
            }
        }
    }
    Some(out)
}

fn same_log(a: &[Write], b: &[Write]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.addr == y.addr && x.size == y.size && x.val == y.val && x.guard == y.guard && x.havoc == y.havoc
        })
}

/// A candidate pairing of a source cut block with a machine address.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pair {
    block: usize,
    pc: u32,
    lead: usize,
    ratio: usize,
    sync: bool,
}

struct Explored {
    c: Vec<CutSnap>,
    m: Vec<MachSnap>,
    /// The binary's conditional branches on the path, in order: condition and whether taken
    /// (see `MachSnap::lits`); empty where not kept.
    m_lits: Vec<(T, bool)>,
    /// How many of `known`, from the start, are the source's decisions (the binary's come
    /// after them); 0 where not kept.
    c_known: usize,
    /// A model of the path's condition (where to read the values the facts about values of
    /// `VFact` are guessed from).
    env: Option<Box<crate::term::Env>>,
    /// Targets of the machine code's backward jumps.
    back: Vec<u32>,
    /// What held on the explored path (path condition and assumptions), to compare the values
    /// seen along it.
    known: Vec<T>,
    /// How many of `known`, from the start, are the path condition (the rest are the
    /// assumptions the source's operations make, such as the alignment of what it reads).
    pc_len: usize,
    /// Those of the assumptions that hold in the compilers' model of the language (see
    /// `Ctx::model`).
    model: Vec<T>,
    /// Where the binary kept the locals external code could reach on that path.
    bound: Vec<(T, i64, u32)>,
    /// The same for objects of dynamic size: (object, address, size).
    bound_dyn: Vec<(T, T, T)>,
    /// Equalities between values of that path already put to the prover.
    asked: std::cell::RefCell<HashMap<(T, T), bool>>,
    /// For each loop (index in the loops explored) that this path does not go round twice,
    /// a path found on the way that does, if any: its branch decisions, the targets of the
    /// binary's backward jumps on it, the block boundaries it passed and the seed of a
    /// steered path's input (see `explore_paths`, `replay`).
    #[allow(clippy::type_complexity)]
    others: Vec<(usize, Vec<bool>, Vec<u32>, Vec<u32>, Option<u64>)>,
    /// The best path of the other part of the search (the steered paths where this one was
    /// found blindly, or the other way round), if it found one round a loop: its branch
    /// decisions, the targets of the binary's backward jumps on it, the block boundaries it
    /// passed and the seed of a steered path's input (see `prove_loops`).
    alt: Option<LoopPath>,
}

/// A path found round a loop, to be run again (`replay`): its branch decisions, the targets
/// of the binary's backward jumps on it, the block boundaries it passed and the seed of a
/// steered path's input.
type LoopPath = (Vec<bool>, Vec<u32>, Vec<u32>, Option<u64>);

/// Where the blind search of `explore` stopped: the index of its depth, the decisions of the
/// path to run next, the paths run at that depth, whether one was cut short by the depth, and
/// whether there is nothing more to search.
#[derive(Default)]
struct BlindAt {
    depth: usize,
    path: Vec<bool>,
    n: usize,
    deeper: bool,
    over: bool,
}

/// The usual fraction of the remaining budget for the blind search before
/// trying steered paths, expressed as a divisor.
const BLIND_SHARE: u64 = 8;

/// What `explore` says where it found no path.
const NO_PATH: &str = "no explored path goes round a loop of the source twice";

/// How often the binary arrived, at most, at the target of one of its backward jumps inside
/// `range` on the path that ended in `end`: twice or more where it went round a loop of its
/// own.  And at how many of those targets it arrived twice or more: how many loops of its own
/// it went round.  0 where its arrivals were not counted (`SegCtl::visits`: on a long path
/// only).
fn machine_rounds(end: &SegEnd, range: Code) -> (usize, usize) {
    let Some(visits) = end.m.visits.as_ref() else {
        return (0, 0);
    };
    let at = (end.m.back_targets.iter())
        .filter(|t| range.contains(**t))
        .map(|t| visits.get(t).map_or(0, |&n| n as usize));
    (at.clone().max().unwrap_or(0), at.filter(|&n| n >= 2).count())
}

/// One complete path of the function on which the loops iterate, with the state of both sides
/// at every arrival at a candidate cut point.
#[allow(clippy::too_many_arguments)]
fn explore(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    loops: &[CLoop],
    range: Code,
    depths: &[usize],
    avoid: &[u32],
    long: bool,
) -> Result<Explored, Failure> {
    // (Its paths are only looked at: the two sides' values are not compared.)
    ctx.no_compare = true;
    let r = explore_paths(ctx, job, chains, pre, loops, range, depths, avoid, long);
    ctx.no_compare = false;
    r
}

#[allow(clippy::too_many_arguments)]
fn explore_paths(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    loops: &[CLoop],
    range: Code,
    depths: &[usize],
    avoid: &[u32],
    long: bool,
) -> Result<Explored, Failure> {
    let mut watch: Vec<usize> = loops.iter().flat_map(|l| l.cands.iter().copied()).collect();
    let want = if loops.iter().any(|l| l.head >> CHAIN_SHIFT != 0) {
        loops.len()
    } else {
        1
    };
    // (score, branch decisions, targets of backward jumps, block boundaries passed, the seed
    // of a steered path's input: see `search::sampled`)
    #[allow(clippy::type_complexity)]
    let mut best: Option<(usize, Vec<bool>, Vec<u32>, Vec<u32>, Option<u64>)> = None;
    // (the best of the blind search's paths and the best of the steered ones, apart: see
    // `Explored::alt`)
    #[allow(clippy::type_complexity)]
    let mut best_by: [Option<(usize, LoopPath)>; 2] = [None, None];
    // (each with how often the binary went round on it, see `machine_rounds`)
    #[allow(clippy::type_complexity)]
    let mut per_loop: Vec<Option<(usize, Vec<bool>, Vec<u32>, Vec<u32>, Option<u64>)>> = vec![None; loops.len()];
    // A path that went to its end: kept if it is the best so far; true once it is all that
    // is wanted.
    let any = std::cell::Cell::new(false);
    let mut consider = |ctx: &mut Ctx, end: &SegEnd, seed: Option<u64>| -> bool {
        // (kept for the path prefixes of the loops it goes round, see `Chains::looping`)
        let mut round: Vec<usize> = Vec::new();
        for s in &end.cx.cut_snaps {
            if !round.contains(&s.block) && end.cx.cut_snaps.iter().filter(|x| x.block == s.block).count() >= 2 {
                round.push(s.block);
            }
        }
        let mut kept = chains.looping.borrow_mut();
        if !round.is_empty() && kept.len() < LOOPING {
            kept.push((ctx.decisions[..ctx.pos].to_vec(), seed, round));
        }
        drop(kept);
        let round_l: Vec<usize> = (0..loops.len())
            .filter(|&i| {
                // (a loop whose head branches two ways inside the loop, as one
                // made with `goto` does, need not pass the first of them)
                // (counted in one stay in the loop: arrivals at the head of an inner loop
                // entered twice, gone round once the first time and not at all the second,
                // are three without a second round, and a binary that tests at the bottom
                // jumps back in neither: the path pairs the loop with nothing.  A block of
                // the loop's function outside the loop ends a stay; one of a callee does not)
                let l = &loops[i];
                let at = |b: usize| end.cx.cut_snaps.iter().filter(|s| s.block == b).count();
                let stay = || {
                    let (mut n, mut most) = (0, 0);
                    for s in &end.cx.cut_snaps {
                        if s.block == l.head {
                            n += 1;
                            most = most.max(n);
                        } else if s.block >> CHAIN_SHIFT == l.head >> CHAIN_SHIFT && !l.inside.contains(&s.block) {
                            n = 0;
                        }
                    }
                    most
                };
                at(l.cands[0]) >= 2 || stay() >= 3
            })
            .collect();
        let twice = round_l.len();
        let within = |a: &u32| range.contains(*a);
        let targets: Vec<u32> = end.m.back_targets.iter().copied().filter(within).collect();
        let leaders: Vec<u32> = end.m.leaders.iter().copied().filter(within).collect();
        let (rounds, gone) = machine_rounds(end, range);
        // (the first path that goes round each loop, kept for a loop the best path does not
        // go round: see `Explored::others`)
        // (On a long path, the first on which the binary went round a loop of its own as
        // well, where one is found: the pairings of an unrolled loop are read off the
        // binary's arrivals at the address it jumps back to (`loop_pairs_scored`), and a path
        // on which it only jumped backwards on its way out, as gcc's code does from a block it
        // placed after the function's return, pairs the loop with that address.)
        if !targets.is_empty() {
            for &i in &round_l {
                if per_loop[i].as_ref().is_none_or(|p| long && p.0 < 2 && rounds >= 2) {
                    per_loop[i] = Some((
                        rounds,
                        ctx.decisions[..ctx.pos].to_vec(),
                        targets.clone(),
                        leaders.clone(),
                        seed,
                    ));
                }
            }
        }
        // Prefer a path on which the machine code looped too (at a loop head other
        // than those of `avoid`, when looking for another copy of a loop).
        // (With loops inside callees, which are often inside the function's own,
        // a path on which the binary goes round as many loops.)  On a long path,
        // one on which it went round a loop more than once (an unrolled loop
        // entered in the middle jumps backwards once before it loops).
        let new = avoid.is_empty() || targets.iter().any(|t| !avoid.contains(t));
        // (And before that, one on which it went round as many loops of its own as the
        // source did of its loops: on a path round two loops one after the other that leaves
        // the second after two rounds, the binary's second loop, unrolled, is not gone round
        // at all, and that loop is paired with whatever address was passed as often.)
        let score = if long {
            (twice * (loops.len() + 1) + gone.min(twice)) * 4 + rounds.min(3)
        } else {
            twice * 2 + targets.len().min(want)
        };
        let by = &mut best_by[usize::from(seed.is_some())];
        if twice > 0 && new && by.as_ref().is_none_or(|b| score > b.0) {
            *by = Some((
                score,
                (
                    ctx.decisions[..ctx.pos].to_vec(),
                    targets.clone(),
                    leaders.clone(),
                    seed,
                ),
            ));
        }
        if twice > 0 && new && best.as_ref().is_none_or(|b| score > b.0) {
            let done = twice == loops.len() && if long { rounds >= 3 } else { targets.len() >= want };
            best = Some((score, ctx.decisions[..ctx.pos].to_vec(), targets, leaders, seed));
            any.set(true);
            return done;
        }
        false
    };
    // The blind search, at most `cap` work (when that runs out: what it found so far).  Ok
    // with whether a path that is all that is wanted was found.  It goes on where it stopped
    // the time before (`at`: the depth, the path and the paths run at that depth), the path
    // its allowance ran out on run again: a search in parts runs the paths one search would.
    let whole = ctx.work_limit;
    let mut at = BlindAt::default();
    let blind = |ctx: &mut Ctx,
                 consider: &mut dyn FnMut(&mut Ctx, &SegEnd, Option<u64>) -> bool,
                 cap: u64,
                 at: &mut BlindAt| {
        if at.over {
            return Ok(false);
        }
        if whole != u64::MAX {
            ctx.set_budget(whole.min(ctx.work().saturating_add(cap)), ctx.max_terms, ctx.deadline);
        }
        let mut out = Ok(false);
        'search: while let Some(&depth) = depths.get(at.depth) {
            ctx.limits.max_depth = depth;
            ctx.decisions = std::mem::take(&mut at.path);
            while at.n < 48 {
                let path = ctx.decisions.clone();
                ctx.restart(pre);
                let ctl = SegCtl {
                    chains: &chains.sites,
                    c_cuts: &watch,
                    visits: long,
                    ..Default::default()
                };
                match run_seg(ctx, job, &ctl) {
                    Ok(end) => {
                        if consider(ctx, &end, None) {
                            out = Ok(true);
                            at.over = true;
                            break 'search;
                        }
                    }
                    Err(Stop::Truncated(why)) if why != "branch depth limit" => {
                        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                            eprintln!("explore: {why}");
                        }
                        // (only this search's allowance gone: what it found is used, and the
                        // search goes on from this path the next time)
                        // A step limit is local to this path. Stop the blind
                        // search without replaying it, but still try directed
                        // samples. Only the subsequent proof checks the paths.
                        if why.starts_with("step limit") {
                            at.over = true;
                        } else if why != "work limit" || ctx.work() > whole {
                            out = Err(why);
                            at.over = true;
                        }
                        at.path = path;
                        break 'search;
                    }
                    Err(e) => {
                        at.deeper |= matches!(&e, Stop::Truncated(_));
                        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                            eprintln!("explore path: {e:?}");
                        }
                    }
                }
                at.n += 1;
                if !ctx.next_path() {
                    // Every path within this depth was seen: a deeper search finds more where
                    // some were cut short, and a long path may still need more.
                    if at.deeper || long {
                        break;
                    }
                    at.over = true;
                    break 'search;
                }
            }
            // (on to the next depth, from its first path)
            at.depth += 1;
            at.n = 0;
            at.deeper = false;
            at.path.clear();
        }
        if at.depth >= depths.len() {
            at.over = true;
        }
        if ctx.work_limit != whole {
            ctx.set_budget(whole, ctx.max_terms, ctx.deadline);
            ctx.prover.forget_unknown();
        }
        out
    };
    let budget = |why: String| Failure::new("budget", format!("{why} while looking for a path through the loop"), 1);
    // The blind search first, usually with an eighth of what is left: where the path wanted is near
    // the entry it finds it in a few hundred units of work.  Then paths steered round the
    // loops (`search::steered`): a handful of paths where the blind search may run hundreds.
    // Then, if neither found a path round a loop, the blind search goes on with all that is
    // left (from the path it stopped at: one it has run is not run again).  (With half, a
    // blind search that went down the wrong subtree, round a loop of a callee where the
    // function's own goes round on the other branch, took a quarter of the budget of the
    // whole induction before the steered paths found in a thousand what it was looking for.)
    let left = |ctx: &Ctx| whole.saturating_sub(ctx.work());
    // With several disjoint loops in this function, the path steered to
    // a later loop can skip all the earlier ones. Give the initial search
    // longer to find paths through several loops. The prefix proof can
    // then use the state left by the preceding iterations.
    let disjoint = !long && avoid.is_empty() && loops.len() >= 4 && disjoint_own_loops(loops);
    let share = left(ctx) / if disjoint { 3 } else { BLIND_SHARE };
    let w0 = ctx.work();
    ctx.prof_enter(|| "blind".into());
    let done = blind(ctx, &mut consider, share, &mut at).map_err(budget);
    ctx.prof_exit();
    let done = done?;
    let w1 = ctx.work();
    let from_blind = any.get();
    if !done {
        ctx.prof_enter(|| "steered".into());
        let steered = search::steered(
            ctx,
            job,
            chains,
            pre,
            &watch,
            (loops, range),
            long,
            &mut |ctx, end, seed| consider(ctx, end, Some(seed)),
        );
        ctx.prof_exit();
        if let Err(why) = steered {
            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                eprintln!("explore: {why} (steered)");
            }
            return Err(budget(why));
        }
        if !any.get() {
            let all = left(ctx);
            ctx.prof_enter(|| "blind2".into());
            let r = blind(ctx, &mut consider, all, &mut at).map_err(budget);
            ctx.prof_exit();
            r?;
        }
    }
    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
        eprintln!("explore: best {best:x?}");
    }
    crate::workprof::note(|| {
        format!(
            "x{}:b{}{}+s{}={}{}",
            u8::from(long),
            w1 - w0,
            if done {
                "!"
            } else if from_blind {
                "~"
            } else {
                ""
            },
            ctx.work() - w1,
            match &best {
                None => "none".to_string(),
                Some(b) => format!("{}{}", if b.4.is_some() { "S" } else { "B" }, b.0),
            },
            if share > 0 { format!("/h{share}") } else { String::new() }
        )
    });
    let Some((_, decisions, back, mut targets, seed)) = best else {
        return Err(Failure::new("no-looping-path", NO_PATH, 0));
    };
    #[allow(clippy::type_complexity)]
    let others: Vec<(usize, Vec<bool>, Vec<u32>, Vec<u32>, Option<u64>)> = (per_loop.into_iter().enumerate())
        .filter_map(|(i, p)| {
            let (_, d, back, leaders, seed) = p?;
            (d != decisions).then_some((i, d, back, leaders, seed))
        })
        .collect();
    // (the other part's best, where it is another path: see `prove_loops`)
    let alt = best_by[usize::from(seed.is_none())]
        .take()
        .map(|b| b.1)
        .filter(|b| b.0 != decisions);
    if job.joins && !long {
        let mut seeds = chains.join_seeds.borrow_mut();
        if seeds.len() < 4 && !seeds.iter().any(|(d, _)| *d == decisions) {
            seeds.push((decisions.clone(), seed));
        }
    }
    // The chosen path can enter the join by falling through from
    // straight-line code, without a branch to mark the boundary.
    if let Some((join, _)) = &chains.between {
        watch.push(join.block);
        if !targets.contains(&join.pc) {
            targets.push(join.pc);
        }
    }
    let mut ex = replay(ctx, job, chains, pre, &watch, decisions, back, &mut targets, seed)?;
    ex.others = others;
    ex.alt = alt;
    Ok(ex)
}

/// Run the path of branch `decisions` again (with the input of `seed` for a steered path),
/// watching the source's arrivals at the cut blocks of `watch` and the binary's at `targets`
/// (block boundaries it passed) and at `back` (the targets of its backward jumps, which are
/// added to `targets`, with the places after a load of a next pointer just after them): the
/// states of both sides at each, as `explore` returns them.
#[allow(clippy::too_many_arguments)]
fn replay(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    watch: &[usize],
    decisions: Vec<bool>,
    mut back: Vec<u32>,
    targets: &mut Vec<u32>,
    seed: Option<u64>,
) -> Result<Explored, Failure> {
    if back.is_empty() {
        return Err(Failure::new(
            "no-looping-path",
            "the binary takes no backward jump where the source loops",
            0,
        ));
    }
    for &a in &back {
        if !targets.contains(&a) {
            targets.push(a);
        }
    }
    // A loop head where the binary holds the address of the cell with the next pointer and
    // loads it just after (`p = &head; while (...) p = *p`, the head before the load): the
    // place after each such load in the straight run from a loop head, as a place to cut too.
    // (Only where to try: the base case and the step are checked there as anywhere.)
    {
        use crate::thumb::decode::{Addr, Op, decode};
        for &a in &back {
            let mut pc = a;
            for _ in 0..16 {
                let Some(b) = job.image.read(pc, 4).or_else(|| job.image.read(pc, 2)) else {
                    break;
                };
                let Some(insn) = decode(b, pc, false) else { break };
                match insn.op {
                    Op::Load {
                        rt,
                        addr: Addr::Base { rn, .. },
                        ..
                    } if rt == rn => {
                        let n = pc + u32::from(insn.len);
                        if !targets.contains(&n) {
                            targets.push(n);
                        }
                    }
                    Op::B { .. }
                    | Op::Bl { .. }
                    | Op::Bx { .. }
                    | Op::Blx { .. }
                    | Op::Cbz { .. }
                    | Op::TableBranch { .. }
                    | Op::It { .. } => break,
                    _ => {}
                }
                pc += u32::from(insn.len);
            }
        }
    }
    // Replay the same path, now watching the block boundaries the machine code passed.
    ctx.limits.max_depth = decisions.len();
    ctx.decisions = decisions;
    ctx.restart(pre);
    let ctl = SegCtl {
        chains: &chains.sites,
        c_cuts: watch,
        m_cuts: targets,
        ..Default::default()
    };
    // (a steered path is run again as it was found, as a sample from the same input)
    let mut model = None;
    let mut r = match seed {
        None => run_seg(ctx, job, &ctl),
        Some(seed) => {
            let (r, m) = search::sampled(ctx, seed, u64::MAX, |ctx| run_seg(ctx, job, &ctl));
            model = m;
            r
        }
    };
    // Watching the inside of a merged region can split it back into
    // branches for which the sample has no decisions. Try the same
    // decisions watching only the entry to the cycle. A rotated loop
    // may enter by a forward jump, with its backward jump landing in
    // the middle of the last conditional store. Treat that entry as a
    // loop head for pairing. Every pairing still needs a base and step.
    if ctx.merge
        && seed.is_none()
        && matches!(&r, Err(Stop::Truncated(why)) if why == "branch depth limit")
        && let Some(acyclic) = job.acyclic.get()
        && let Some(entry) = flow::sole_loop_entry(job.image, chains.range, acyclic)
        && targets.contains(&entry)
    {
        back.clear();
        back.push(entry);
        ctx.restart(pre);
        r = run_seg(ctx, job, &SegCtl { m_cuts: &back, ..ctl });
    }
    let end = r.map_err(|e| {
        Failure::new(
            "unsupported-shape",
            format!("the looping path cannot be replayed: {e:?}"),
            1,
        )
    })?;
    let mut known = ctx.pc.clone();
    let pc_len = known.len();
    known.extend_from_slice(&ctx.ub);
    let f = ctx.tm.fals();
    let mut memo = HashMap::new();
    let env = match model {
        Some(env) if known.iter().all(|&c| ctx.tm.eval(c, &env, &mut memo) == 1) => Some(env),
        _ => match ctx.check(f) {
            Err(Some(env)) => Some(env),
            _ => None,
        },
    };
    Ok(Explored {
        c: end.cx.cut_snaps,
        m: end.m.cut_snaps,
        c_known: end.m.src_known,
        m_lits: end.m.branch_lits,
        env,
        back,
        known,
        pc_len,
        bound: end.bound,
        bound_dyn: end.bound_dyn,
        model: ctx.ub.iter().filter(|u| ctx.model.contains(u)).copied().collect(),
        asked: Default::default(),
        others: Vec::new(),
        alt: None,
    })
}

/// The start of a path on which the source arrives twice at the first block of loop `li`,
/// with the machine code followed until the first backward jump it takes after the source's
/// calls of that stretch.  Unlike `explore` this needs no path through the whole function,
/// which a function with a large loop body (an interpreter's dispatch loop) does not yield
/// within any budget: the path stops as soon as the loop has gone round once.  Like `explore`
/// it proves nothing; what it shows are places to cut and facts to try there.  The machine
/// code does not stop at the addresses of `avoid` (loops already cut, gone round on the way).
#[allow(clippy::too_many_arguments)]
fn explore_prefix(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    loops: &[CLoop],
    li: usize,
    range: Code,
    avoid: &[u32],
) -> Option<Explored> {
    // (Its paths are only looked at: the two sides' values are not compared.)
    ctx.no_compare = true;
    let r = explore_prefix_paths(ctx, job, chains, pre, loops, li, range, avoid);
    ctx.no_compare = false;
    r
}

#[allow(clippy::too_many_arguments)]
fn explore_prefix_paths(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    loops: &[CLoop],
    li: usize,
    range: Code,
    avoid: &[u32],
) -> Option<Explored> {
    let mut watch: Vec<usize> = loops.iter().flat_map(|l| l.cands.iter().copied()).collect();
    watch.extend(chains.helpers.values().map(|p| p.1));
    let target = loops[li].cands[0];
    // Also sample straight-line blocks between scans, for a checkpoint
    // before a call shared by several of the paths to later loops.
    if chains.nested_scans()
        && li > 1
        && let Some((_, body)) = chains.body(job.prog, target)
    {
        let x = cut_chain(target) << CHAIN_SHIFT;
        watch.extend((0..body.blocks.len()).map(|i| x | i));
        watch.sort_unstable();
        watch.dedup();
    }
    let within = |a: &u32| range.contains(*a);
    // A jump back from one arm to the common continuation can precede
    // the scan. Sample up to an address actually revisited (Halt::Revisit).
    let halt_graph = (!chains.guard_headers.is_empty()).then(Default::default);
    // (branch decisions, targets of backward jumps, block boundaries passed, the seed of a
    // steered path's input: see `search::sampled`)
    #[allow(clippy::type_complexity)]
    let mut found: Option<(Vec<bool>, Vec<u32>, Vec<u32>, Option<u64>)> = None;
    // A path steered there first (`search::steered_prefix`), then the blind search.
    let ctl = SegCtl {
        chains: &chains.sites,
        c_cuts: &watch,
        stop: 2,
        prefix: Some(target),
        halt_avoid: avoid,
        halt_graph: halt_graph.clone(),
        ..Default::default()
    };
    // (a path explored before that went round the loop: its start, run again)
    let known: Vec<Looping> = (chains.looping.borrow().iter())
        .filter(|l| l.2.contains(&target))
        .take(2)
        .cloned()
        .collect();
    for (decisions, seed, _) in known {
        ctx.limits.max_depth = decisions.len();
        ctx.decisions = decisions;
        ctx.restart(pre);
        let r = match seed {
            None => run_seg(ctx, job, &ctl),
            Some(seed) => search::sampled(ctx, seed, u64::MAX, |ctx| run_seg(ctx, job, &ctl)).0,
        };
        if let Ok(end) = r {
            let back: Vec<u32> = end.m.back_targets.iter().copied().filter(within).collect();
            let leaders: Vec<u32> = end.m.leaders.iter().copied().filter(within).collect();
            if end.cut.is_some() && !back.is_empty() {
                found = Some((ctx.decisions[..ctx.pos].to_vec(), back, leaders, seed));
                break;
            }
        }
    }
    let steered = if found.is_some() {
        Some(true)
    } else {
        let at = (&loops[li], target);
        search::steered_prefix(ctx, job, chains, pre, at, &ctl, &mut |ctx, end, seed| {
            let back: Vec<u32> = end.m.back_targets.iter().copied().filter(within).collect();
            let leaders: Vec<u32> = end.m.leaders.iter().copied().filter(within).collect();
            if end.cut.is_none() || back.is_empty() {
                return false;
            }
            found = Some((ctx.decisions[..ctx.pos].to_vec(), back, leaders, Some(seed)));
            true
        })
    };
    // Avoid blind unrolling of all the earlier scans to sample a later
    // one. The attempt can add its cut on the path that reaches it.
    if chains.nested_scans() && li > 1 && found.is_none() {
        return None;
    }
    'search: for depth in [4usize, 8, 14, 24] {
        if steered == Some(true) {
            break;
        }
        ctx.limits.max_depth = depth;
        ctx.decisions.clear();
        let mut deeper = false;
        for _ in 0..40 {
            ctx.restart(pre);
            let ctl = SegCtl {
                chains: &chains.sites,
                c_cuts: &watch,
                stop: 2,
                prefix: Some(target),
                halt_avoid: avoid,
                halt_graph: halt_graph.clone(),
                ..Default::default()
            };
            match run_seg(ctx, job, &ctl) {
                Ok(end) if end.cut.is_some() => {
                    let back: Vec<u32> = end.m.back_targets.iter().copied().filter(within).collect();
                    let leaders: Vec<u32> = end.m.leaders.iter().copied().filter(within).collect();
                    if !back.is_empty() {
                        found = Some((ctx.decisions[..ctx.pos].to_vec(), back, leaders, None));
                        break 'search;
                    }
                }
                Ok(_) => {}
                Err(Stop::Truncated(why)) if why != "branch depth limit" => return None,
                Err(e) => deeper |= matches!(&e, Stop::Truncated(_)),
            }
            if !ctx.next_path() {
                if deeper {
                    break;
                }
                break 'search;
            }
        }
    }
    let (decisions, mut back, mut targets, seed) = found?;
    for &a in &back {
        if !targets.contains(&a) {
            targets.push(a);
        }
    }
    ctx.limits.max_depth = decisions.len();
    ctx.decisions = decisions;
    // The machine code's first backward jump may come before it is back at the loop head:
    // where the arms of a dispatch loop lie before the dispatch, an arm jumps back to a
    // block of its own that then jumps forward to the dispatch.  Where no address is then
    // seen arrived at twice with the source's block (`best_pair`), the path is run on as far
    // as the machine code goes without doing more than the source did and without a branch
    // the prefix did not decide (`SegCtl::sample`), once to find the block boundaries it
    // passes there, once more to watch them.
    let mut halted: Option<Explored> = None;
    for run in 0..3 {
        let sample = run > 0;
        ctx.restart(pre);
        let ctl = SegCtl {
            chains: &chains.sites,
            c_cuts: &watch,
            m_cuts: &targets,
            stop: 2,
            prefix: Some(target),
            sample,
            halt_avoid: avoid,
            halt_graph: halt_graph.clone(),
            ..Default::default()
        };
        // (a steered path is run again as it was found, as a sample from the same input)
        let r = match seed {
            None => run_seg(ctx, job, &ctl),
            Some(seed) => search::sampled(ctx, seed, u64::MAX, |ctx| run_seg(ctx, job, &ctl)).0,
        };
        let Ok(end) = r else {
            if run == 0 {
                return None;
            }
            break;
        };
        if run == 1 {
            for &a in end.m.leaders.iter().chain(&end.m.back_targets).filter(|a| within(a)) {
                if !targets.contains(&a) {
                    targets.push(a);
                }
            }
            for &a in end.m.back_targets.iter().filter(|a| within(a)) {
                if !back.contains(&a) {
                    back.push(a);
                }
            }
            continue;
        }
        let twice = end.cx.cut_snaps.iter().filter(|s| s.block == target).count() >= 2;
        if !twice || (!sample && end.cut.is_none()) {
            if run == 0 {
                return None;
            }
            break;
        }
        let mut known = ctx.pc.clone();
        let pc_len = known.len();
        known.extend_from_slice(&ctx.ub);
        let ex = Explored {
            c: end.cx.cut_snaps,
            m: end.m.cut_snaps,
            c_known: end.m.src_known,
            m_lits: end.m.branch_lits,
            env: None,
            back: back.clone(),
            known,
            pc_len,
            bound: end.bound,
            bound_dyn: end.bound_dyn,
            model: ctx.ub.iter().filter(|u| ctx.model.contains(u)).copied().collect(),
            asked: Default::default(),
            others: Vec::new(),
            alt: None,
        };
        if sample || best_pair(&ex, &loops[li].cands, 1, true, &|_, _| false).is_some_and(|b| b.0.0 >= 2) {
            return Some(ex);
        }
        halted = Some(ex);
    }
    halted
}

/// What a path prefix shows of a loop besides its first cut point (`prefix_plan`).
struct PrefixMore {
    /// The paths explored, by loop.
    exs: Vec<(usize, Explored)>,
    /// Other pairings of a loop already cut: (index of its cut, index into `exs`, pairing).
    alts: Vec<(usize, usize, Pair)>,
    /// Loops whose prefix stopped at an address already cut.
    later: Vec<usize>,
}

/// A short sample from another arm may go round an unconditional loop
/// once and leave at a guard in the body on the next iteration. The
/// compiler can duplicate that guard, so the binary's loop header is
/// reached just once. A backward branch taken on the sample may then be
/// to an ordinary arm. Prefer the first block inside the guard with the
/// same arrivals as a unique loop header on the sample.
fn guarded_iteration(job: &Job, chains: &Chains, l: &CLoop, ex: &Explored) -> Option<Pair> {
    if l.cands.first() != Some(&l.head) || ex.c.iter().filter(|s| s.block == l.head).count() != 2 {
        return None;
    }
    let headers = flow::loop_headers(job.image, chains.range);
    let mut found = ex.m.iter().filter(|m| headers.contains(&m.pc));
    let m = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let c = ex.c.iter().find(|c| c.block != l.head && l.cands.contains(&c.block))?;
    if c.nev != m.nev || ex.c.iter().filter(|s| s.block == c.block).count() != 1 {
        return None;
    }
    Some(Pair {
        block: c.block,
        pc: m.pc,
        lead: 1,
        ratio: 1,
        sync: false,
    })
}

/// The pairings of loop `l`'s blocks with the address `pc` the prefix `ex` ended at, the
/// first block inside the loop first, then the head (a loop the binary enters at its test,
/// where the source's first block is not reached when it runs no round), then the others.
fn prefix_pairs(ex: &Explored, l: &CLoop, pc: u32, taken: &[usize]) -> Vec<Pair> {
    let m_ev: Vec<u32> = ex.m.iter().filter(|s| s.pc == pc).map(|s| s.nev).collect();
    let mut blocks: Vec<usize> = Vec::new();
    for b in [l.cands[0], l.head].into_iter().chain(l.cands.iter().copied()) {
        if !blocks.contains(&b) && !taken.contains(&b) {
            blocks.push(b);
        }
    }
    let mut out = Vec::new();
    for block in blocks {
        let c_ev: Vec<u32> = ex.c.iter().filter(|s| s.block == block).map(|s| s.nev).collect();
        if let Some(lead) =
            (1..=2usize).find(|&lead| c_ev.len() >= lead && c_ev[lead - 1..].iter().zip(&m_ev).all(|(a, b)| a == b))
        {
            out.push(Pair {
                block,
                pc,
                lead,
                ratio: 1,
                sync: false,
            });
        }
    }
    out.truncate(3);
    out
}

/// In a series of inlined loops, the sampled jump back may target
/// only one of several copies of the increment. Try the source body
/// at the last natural header reached with the same calls made. Where
/// a call in the test separates it from the body, the test itself can
/// be the repeated address even if the backward jump targets a block
/// before it. The attempt still checks every arrival on every path.
fn inline_pair(chains: &Chains, l: &CLoop, ex: &Explored, taken: &dyn Fn(usize, u32) -> bool) -> Option<Pair> {
    if l.cands.len() < 3 || chains.inline_headers.is_empty() || l.cands.get(1) != Some(&l.head) {
        return None;
    }
    let block = l.cands[0];
    let free = |b, pc| !taken(b, pc) && same_calls(ex, b, pc);
    let body =
        ex.m.iter()
            .rev()
            .find(|m| chains.inline_headers.contains(&m.pc) && free(block, m.pc));
    let (block, pc) = if let Some(m) = body {
        (block, m.pc)
    } else {
        let first = |b| ex.c.iter().find(|s| s.block == b).map(|s| s.nev);
        if first(l.head) == first(block) {
            return None;
        }
        let mut seen = BTreeSet::new();
        let m = ex.m.iter().find(|m| !seen.insert(m.pc) && free(l.head, m.pc))?;
        (l.head, m.pc)
    };
    Some(Pair {
        block,
        pc,
        lead: 1,
        ratio: 1,
        sync: false,
    })
}

/// A copied branch may skip the equality test at the original
/// header. Guess that its fallthrough condition still holds.
fn cmp_gate(job: &Job, head: u32, pc: u32) -> Option<(u8, u64)> {
    use crate::thumb::decode::{Cond, DpOp, Op, Operand, decode};
    let cmp = decode(job.image.read(head, 4)?, head, false)?;
    let Op::Dp {
        op: DpOp::Sub,
        s: true,
        rd: None,
        rn: Some(r),
        src: Operand::Imm { value, .. },
    } = cmp.op
    else {
        return None;
    };
    let next = head.checked_add(cmp.len as u32)?;
    let b = decode(job.image.read(next, 4)?, next, false)?;
    (matches!(b.op, Op::B { cond: Cond::Ne, .. }) && next.checked_add(b.len as u32)? == pc).then_some((r, value as u64))
}

fn parent_loop(job: &Job, chains: &Chains, k: usize) -> Option<(usize, usize)> {
    let (site, prev) = chains.sites.get(k)?.split_last()?;
    let idx = chains.sites.iter().position(|s| s == prev)?;
    let block = (idx << CHAIN_SHIFT) | site.block;
    let (_, body) = chains.body(job.prog, block)?;
    let l = c_loops(body)
        .into_iter()
        .find(|l| l.cands[0] == site.block && l.head != site.block)?;
    let exit = successors(&body.blocks[l.head].term)
        .into_iter()
        .find(|s| !l.inside.contains(s))?;
    Some((block, (idx << CHAIN_SHIFT) | exit))
}

/// A conditional jump to the exit can leave the back edge as
/// fallthrough. Accept that edge if its target dominates the branch.
fn rotated_headers(job: &Job, chains: &Chains) -> BTreeSet<u32> {
    let mut h = flow::loop_headers(job.image, chains.range);
    let Some(g) = flow::successors(job.image, chains.range) else {
        return h;
    };
    for (&from, edges) in &g {
        if edges.len() != 2 {
            continue;
        }
        for &to in edges {
            if !matches!(to.wrapping_sub(from), 2 | 4) || !g.iter().any(|(&a, e)| a < from && e.contains(&to)) {
                continue;
            }
            let mut seen = BTreeSet::from([to]);
            let mut todo = vec![chains.range.start()];
            while let Some(a) = todo.pop() {
                if seen.insert(a) {
                    todo.extend(g.get(&a).into_iter().flatten().copied());
                }
            }
            if !seen.contains(&from) {
                h.insert(to);
                if let Some([next]) = g.get(&to).map(|x| x.as_slice())
                    && let Some([a, b]) = g.get(next).map(|x| x.as_slice())
                    && (*a < to || *b < to)
                {
                    h.remove(&(*a).max(*b));
                }
            }
        }
    }
    let snap = h.clone();
    h.retain(|a| {
        !g.get(a)
            .is_some_and(|e| e.len() == 1 && snap.contains(&e[0]) && e[0] == a.wrapping_add(2))
    });
    h
}

/// One cut point per loop of the source, each from its own path prefix (`explore_prefix`):
/// a block of the loop and an address of the binary that the two sides arrive at with the
/// same calls made (`best_pair`).  A loop no prefix reaches twice gets none and has to be
/// unrolled by the paths of the proof, or cut while the attempt runs (`Lazy`).
///
/// A loop every cycle of which goes through the head of a loop inside it gets no prefix of
/// its own (`cycles_cut`), and loops are cut best first (those where two arrivals of each side
/// agree before those where only one does), skipping those whose cycles all go through the
/// block of a cut point already chosen: two nested loops whose heads the compiler made one
/// (the `for (;;)` around a label jumped back to) are then cut once, at the pairing both
/// sides agree on, and not also at the place one prefix happened to stop at.  This only
/// chooses where to cut: every path of the attempt still has to arrive at the cut points.
///
/// What else the prefixes show is kept for `prefix_more`: the other pairings of each loop
/// cut with the address its prefix ended at, and the loops whose best pairing is at an
/// address already cut.
fn prefix_plan(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    loops: &[CLoop],
    range: Code,
    debug: bool,
) -> Option<(Vec<Cut>, PrefixMore)> {
    if debug {
        for (li, l) in loops.iter().enumerate() {
            let outer = loops
                .iter()
                .filter(|o| o.head != l.head && o.inside.contains(&l.head))
                .count();
            let inner = loops
                .iter()
                .filter(|o| o.head != l.head && l.inside.contains(&o.head))
                .count();
            eprintln!("loop {li}: head {:x}, inside {outer}, around {inner}", l.head);
        }
    }
    let mut more = PrefixMore {
        exs: Vec::new(),
        alts: Vec::new(),
        later: Vec::new(),
    };
    // (key, loop, pair, its path prefix)
    // (with what the path of its prefix left known, which the relation is guessed under)
    #[allow(clippy::type_complexity)]
    let mut found: Vec<(PairKey, usize, Pair, Explored, (Vec<T>, Vec<T>, HashSet<T>))> = Vec::new();
    let nested = |a: &CLoop, b: &CLoop| a.head != b.head && b.inside.contains(&a.head);
    // An innermost loop inside another gets its cut point when a path of the attempt goes
    // round it (see `Lazy`), and looking for a prefix that does is costly where there are
    // many (an interpreter's loops decoding the operands of its opcodes).

    let lazy =
        |l: &CLoop| lazy_ok(job, chains) && loops.iter().any(|o| nested(l, o)) && !loops.iter().any(|o| nested(o, l));
    for li in 0..loops.len() {
        // Once past the first call, let Lazy add cuts from the steps.
        if chains.nested_scans()
            && found.len() >= 2
            && found
                .iter()
                .any(|(_, _, _, ex, _)| ex.c.last().is_some_and(|c| c.nev > 0))
        {
            break;
        }
        ctx.check_deadline().ok()?;
        let l = &loops[li];

        if !found.is_empty()
            && lazy_ok(job, chains)
            && (chains.helpers.contains_key(&cut_chain(l.head)) || chains.helpers.values().any(|c| c.0 == l.cands[0]))
        {
            continue;
        }
        if lazy(l) {
            continue;
        }
        // A loop all of whose cycles go through the head of a loop inside it (the `for (;;)`
        // around a label jumped back to) is left to that one.
        if loops
            .iter()
            .any(|o| nested(o, l) && !lazy(o) && cycles_cut(job, chains, l, &[o.head]))
        {
            if debug {
                eprintln!("loop {li}: every cycle goes through the head of a loop inside it");
            }
            continue;
        }
        ctx.prof_enter(|| "prefix".into());
        // A prefix of the following nested loop can cover the preceding
        // scan twice on both sides, including a peeled first iteration.
        let longer = !chains.call_copies.is_empty()
            && l.innermost(loops)
            && loops.get(li + 1).is_some_and(|n| !n.innermost(loops));
        let ex = explore_prefix(ctx, job, chains, pre, loops, li + usize::from(longer), range, &[]);
        ctx.prof_exit();
        let Some(ex) = ex else {
            if debug {
                eprintln!("no path prefix goes round loop {li}");
            }
            continue;
        };
        if debug {
            let ms: Vec<String> = ex.m.iter().map(|s| format!("{:x}@{}", s.pc, s.nev)).collect();
            let cs: Vec<String> = ex.c.iter().map(|s| format!("{:x}@{}", s.block, s.nev)).collect();
            eprintln!(
                "prefix of loop {li}: source {} machine {} back {:x?} (work {})",
                cs.join(" "),
                ms.join(" "),
                ex.back,
                ctx.work()
            );
        }
        // (A block that some cycle of the loop avoids leaves that cycle uncut: the block a
        // test right after the head leads to, where the other side of the test goes round.)
        let whole: Vec<usize> = (l.cands.iter().copied())
            .filter(|&b| cycles_cut(job, chains, l, &[b]))
            .collect();
        let cands = if whole.is_empty() { &l.cands } else { &whole };
        // In a series of inlined loops, a prefix that went around a
        // multi-block loop can show both the test and the start of its
        // body twice. Prefer the test at the backward jump, including
        // the first visit where the body might be skipped altogether.
        let back_first = inline_loops(loops)
            && ex.m.split_last().is_some_and(|(last, rest)| {
                rest.last().is_some_and(|m| m.pc != last.pc) && rest.iter().any(|m| m.pc == last.pc)
            });
        let Some((key, pair)) = best_pair(&ex, cands, 2, !back_first, &|_, _| false) else {
            continue;
        };
        let state = (ctx.pc.clone(), ctx.ub.clone(), ctx.bound.clone());
        // A scan inside this loop can be empty. Pair the first call
        // outside the scan when every cycle of the outer loop makes it.
        let mut pair = inline_pair(chains, l, &ex, &|_, _| false).unwrap_or(pair);
        // A do-while whose test the compiler peeled can enter the
        // repeated code at the increment, just before the next test.
        if chains.nested_scans()
            && l.cands.len() == 3
            && l.cands[0] == l.head
            && pair.block == l.head
            && chains.inline_headers.contains(&pair.pc)
            && same_calls(&ex, l.cands[1], pair.pc)
        {
            pair.block = l.cands[1];
        }

        if (!chains.call_copies.is_empty() || !chains.helpers.is_empty())
            && !l.innermost(loops)
            && let Some(c) =
                ex.c.windows(2)
                    .find(|c| c[1].nev > c[0].nev && cands.contains(&c[0].block))
            && let Some(m) = ex.m.windows(2).find(|m| m[0].nev == c[0].nev && m[1].nev > m[0].nev)
        {
            pair = Pair {
                block: c[0].block,
                pc: m[0].pc,
                lead: 1,
                ..pair
            };
        }
        if !chains.helpers.is_empty() {
            if l.cands.len() == 2 && ex.m.len() == 2 && ex.m[0].pc == ex.m[1].pc {
                pair.block = l.head;
            } else if let Some(last) = ex.m.last()
                && peeled_store(&ex, l.cands[0], last.pc)
            {
                pair.block = l.cands[0];
                pair.pc = last.pc;
                pair.lead = 2;
            } else if pair.block == l.head && size_assumption(job, chains, l).is_some() {
                pair.block = l.cands[0];
            }
        }
        found.push((key, li, pair, ex, state));
    }
    // (chosen best first, numbered in the order of the loops)
    let mut best: Vec<usize> = (0..found.len()).collect();
    best.sort_by(|&a, &b| found[b].0.cmp(&found[a].0).then(a.cmp(&b)));
    let mut chosen: Vec<usize> = Vec::new();
    for i in best {
        let (_, li, pair, ..) = &found[i];
        if (chosen.iter().map(|&j| &found[j].2)).any(|p| p.pc == pair.pc || p.block == pair.block) {
            continue;
        }
        let blocks: Vec<usize> = chosen.iter().map(|&j| found[j].2.block).collect();
        if cycles_cut(job, chains, &loops[*li], &blocks) {
            if debug {
                eprintln!("loop {li}: every cycle goes through a cut block");
            }
            continue;
        }
        chosen.push(i);
    }
    // (a loop whose prefix ended at an address already cut: see `prefix_more`)
    for (i, (_, li, _, ex, _)) in found.iter().enumerate() {
        let end = ex.m.last().map(|s| s.pc);
        if !chosen.contains(&i) && (chosen.iter()).any(|&j| Some(found[j].2.pc) == end) {
            more.later.push(*li);
        }
    }
    chosen.sort_unstable();
    let mut cuts: Vec<Cut> = Vec::new();
    let mut taken: Vec<usize> = Vec::new();
    let chosen: Vec<_> = (found.into_iter().enumerate())
        .filter(|(i, _)| chosen.contains(i))
        .map(|f| f.1)
        .collect();
    for (_, li, pair, ex, state) in chosen {
        let (li, pair) = (&li, &pair);
        (ctx.pc, ctx.ub, ctx.bound) = state;
        if debug {
            eprintln!(
                "path prefix: loop {li} cut at block {:x}, {:#x}, lead {}",
                pair.block, pair.pc, pair.lead
            );
        }
        // Two scans can take different paths to a shared call. A
        // checkpoint there keeps each later scan from replaying them.
        if chains.nested_scans()
            && cuts.len() >= 2
            && let Some(c) = ex.c.windows(2).find(|s| s[0].nev < s[1].nev)
            && let Some(m) = ex.m.windows(2).find(|s| s[0].nev < s[1].nev)
            && c[0].nev == m[0].nev
            && !taken.contains(&c[0].block)
            && !cuts.iter().any(|cut: &Cut| cut.m_pc == m[0].pc)
        {
            let join = Pair {
                block: c[0].block,
                pc: m[0].pc,
                lead: 1,
                ratio: 1,
                sync: false,
            };
            if let Some(cut) = build_cut(ctx, job, chains, &ex, cuts.len(), join, &[]) {
                taken.push(join.block);
                cuts.push(cut);
            }
        }
        if let Some(cut) = build_cut(ctx, job, chains, &ex, cuts.len(), *pair, &[]) {
            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                show_cut(ctx, &cut);
            }
            // (the other pairings with the address the prefix ended at, see `prefix_more`)
            if let Some(end) = ex.m.last().map(|s| s.pc) {
                taken.push(pair.block);
                let others = prefix_pairs(&ex, &loops[*li], end, &taken);
                let k = more.exs.len();
                (more.alts).extend(
                    others
                        .iter()
                        .filter(|p| p.block != pair.block || p.pc != pair.pc)
                        .map(|&p| (cuts.len(), k, p)),
                );
            }
            let mut cut = cut;
            if let Some(a) = size_assumption(job, chains, &loops[*li]) {
                cut.assumed.push(a);
            }
            cuts.push(cut);
            if !chains.helpers.is_empty() {
                let mut extra = vec![];
                let l = &loops[*li];
                for &(_, b) in chains.helpers.values() {
                    if !cuts.iter().any(|c| c.c_block == b)
                        && let Some(c) = ex.c.iter().find(|c| c.block == b)
                        && let Some(m) = ex.m.iter().rev().find(|m| m.nev == c.nev)
                        && !cuts.iter().any(|x| x.m_pc == m.pc)
                    {
                        extra.push((b, m.pc))
                    }
                }
                for inner in loops.iter().filter(|i| i.head != l.head && l.inside.contains(&i.head)) {
                    if let Some(i) = ex.c.iter().position(|c| c.block == inner.head)
                        && let Some(next) = ex.c.get(i + 1)
                        && !inner.inside.contains(&next.block)
                        && l.inside.contains(&next.block)
                        && let Some(last) = ex.m.last()
                        && let Some(m) = ex.m.iter().rev().nth(1)
                        && last.pc < pair.pc
                        && m.pc > pair.pc
                        && m.nev == next.nev
                        && extra.is_empty()
                    {
                        extra.push((next.block, m.pc))
                    }
                }
                for inner in loops.iter().filter(|i| i.head != l.head && l.inside.contains(&i.head)) {
                    if inner.cands.len() == 2
                        && let Some(c) =
                            ex.c.windows(2)
                                .find(|c| c[0].block == inner.head && c[1].nev > c[0].nev)
                        && let Some(m) = ex
                            .m
                            .iter()
                            .find(|m| m.nev == c[0].nev && flow::loop_headers(job.image, chains.range).contains(&m.pc))
                    {
                        extra.push((inner.head, m.pc));
                    }
                }
                for (b, pc) in extra {
                    if let Some(cut) = build_cut(ctx, job, chains, &ex, cuts.len(), Pair { block: b, pc, ..*pair }, &[])
                    {
                        cuts.push(cut);
                    }
                }
            }
            more.exs.push((*li, ex));
        }
    }
    (!cuts.is_empty()).then_some((cuts, more))
}

/// The plans to attempt when the cut points of `prefix_plan` give no proof, in order: with cut
/// points for the loops whose prefix stopped at a loop already cut, from a prefix that goes on
/// past it; with the next block of every loop paired with the same address; with the next
/// block of one loop.
#[allow(clippy::too_many_arguments)]
fn prefix_more(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    loops: &[CLoop],
    range: Code,
    cuts: &[Cut],
    more: PrefixMore,
) -> Vec<Vec<Cut>> {
    let mut plans = Vec::new();
    let avoid: Vec<u32> = cuts.iter().map(|c| c.m_pc).collect();
    let mut extra: Vec<Cut> = Vec::new();
    let (mut exs, mut alts) = (more.exs, more.alts);
    for li in more.later {
        if ctx.check_deadline().is_err() {
            return plans;
        }
        let Some(ex) = explore_prefix(ctx, job, chains, pre, loops, li, range, &avoid) else {
            continue;
        };
        let Some(pc) = ex.m.last().map(|s| s.pc) else { continue };
        if cuts.iter().chain(&extra).any(|c| c.m_pc == pc) {
            continue;
        }
        let taken: Vec<usize> = cuts.iter().chain(&extra).map(|c| c.c_block).collect();
        let pairs = prefix_pairs(&ex, &loops[li], pc, &taken);
        let at = cuts.len() + extra.len();
        if let Some(&pair) = pairs.first()
            && let Some(cut) = build_cut(ctx, job, chains, &ex, at, pair, &[])
        {
            alts.extend(pairs[1..].iter().map(|&p| (at, exs.len(), p)));
            exs.push((li, ex));
            extra.push(cut);
        }
    }
    let cuts: Vec<Cut> = cuts.iter().chain(&extra).cloned().collect();
    if !extra.is_empty() {
        plans.push(cuts.clone());
    }
    let mut built: Vec<(usize, Cut)> = Vec::new();
    for (k, x, pair) in alts {
        if ctx.check_deadline().is_err() {
            break;
        }
        if let Some(cut) = build_cut(ctx, job, chains, &exs[x].1, k, pair, &[]) {
            built.push((k, cut));
        }
    }
    let mut next = cuts.to_vec();
    let mut seen = Vec::new();
    for (k, alt) in &built {
        if !seen.contains(k) {
            seen.push(*k);
            next[*k] = alt.clone();
        }
    }
    if seen.len() >= 2 {
        plans.push(next);
    }
    for (k, alt) in built {
        let mut all = cuts.to_vec();
        all[k] = alt;
        plans.push(all);
    }
    plans
}

/// How good a pairing of a block of the source with an address of the binary is, from one
/// path: the number of arrivals that agree (at most 2), the first arrivals of both sides
/// agreeing, then the address one the binary jumped back to, how soon after the last call both
/// arrive (an arrival's rank is the number of arrivals at other places since the last call:
/// where a call returns into the loop, the two sides then stand at the same point of it,
/// before any test that may leave it), the address the path ended at and the block's place
/// among the candidates; or, for a path prefix (see `best_pair`), the block's place first,
/// then how soon, the jump back and the end.  Greater is better.
type PairKey = (usize, bool, usize, usize, usize, usize);

/// The best pairing of one of the blocks `cands` with an address of the binary on the path
/// `ex`: both sides arrive there with the same calls made each time, the source's arrivals
/// counted from its `lead`-th (at most `max_lead`).  `taken` rules pairs out.  With
/// `soon_first` (a path prefix, see `PairKey`), how soon both sides arrive counts before
/// whether the binary jumped back there: a path prefix that ran on past the machine code's
/// first backward jump (see `explore_prefix`) shows the backward branches of the dispatch to
/// an arm as well.
fn best_pair(
    ex: &Explored,
    cands: &[usize],
    max_lead: usize,
    soon_first: bool,
    taken: &dyn Fn(usize, u32) -> bool,
) -> Option<(PairKey, Pair)> {
    fn ranks(nevs: impl Iterator<Item = u32>) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        let mut prev = None;
        for nev in nevs {
            let r = if prev == Some(nev) {
                out.last().map_or(0, |r| r + 1)
            } else {
                0
            };
            out.push(r);
            prev = Some(nev);
        }
        out
    }
    let c_rank = ranks(ex.c.iter().map(|s| s.nev));
    let m_rank = ranks(ex.m.iter().map(|s| s.nev));
    let last = ex.m.last().map(|m| m.pc);
    let mut pcs: Vec<u32> = ex.m.iter().map(|m| m.pc).collect();
    pcs.sort_unstable();
    pcs.dedup();
    let mut best: Option<(PairKey, Pair)> = None;
    for (order, &b) in cands.iter().enumerate() {
        let all: Vec<usize> = (0..ex.c.len()).filter(|&i| ex.c[i].block == b).collect();
        for &pc in &pcs {
            if taken(b, pc) {
                continue;
            }
            let ms: Vec<usize> = (0..ex.m.len()).filter(|&i| ex.m[i].pc == pc).collect();
            for lead in 1..=max_lead {
                let Some(cs) = all.get(lead - 1..) else { break };
                let n = cs.len().min(ms.len());
                if n == 0 || cs[..n].iter().zip(&ms[..n]).any(|(&i, &j)| ex.c[i].nev != ex.m[j].nev) {
                    continue;
                }
                let late: usize = cs[..n].iter().zip(&ms[..n]).map(|(&i, &j)| c_rank[i] + m_rank[j]).sum();
                let (back, soon) = (ex.back.contains(&pc), usize::MAX - late);
                let (back, last, order) = (usize::from(back), usize::from(Some(pc) == last), usize::MAX - order);
                let key = if soon_first {
                    (n.min(2), lead == 1, order, soon, back, last)
                } else {
                    (n.min(2), lead == 1, back, soon, last, order)
                };
                if best.as_ref().is_none_or(|x| key > x.0) {
                    let pair = Pair {
                        block: b,
                        pc,
                        lead,
                        ratio: 1,
                        sync: false,
                    };
                    best = Some((key, pair));
                }
            }
        }
    }
    best
}

/// Does every cycle of the source through the head of loop `l` go through one of `blocks`?
/// (Only for loops of the function itself, with plain blocks as cut blocks.)
fn cycles_cut(job: &Job, chains: &Chains, l: &CLoop, blocks: &[usize]) -> bool {
    if l.head >> CHAIN_SHIFT != 0 || blocks.is_empty() {
        return false;
    }
    let Some((_, body)) = chains.body(job.prog, l.head) else {
        return false;
    };
    if blocks.contains(&l.head) {
        return true;
    }
    let mut seen: HashSet<usize> = HashSet::new();
    let mut work: Vec<usize> = successors(&body.blocks[l.head].term);
    while let Some(b) = work.pop() {
        if b == l.head {
            return false;
        }
        if !l.inside.contains(&b) || blocks.contains(&b) || !seen.insert(b) {
            continue;
        }
        work.extend(successors(&body.blocks[b].term));
    }
    true
}

/// Does the test of the function's own loop `l` call a function the source follows into (one
/// the binary has inline) with a loop among `inlined`, as its first call?  Every cycle of `l`
/// then goes round the callee's loop where the callee reaches it.  Only a guess of where to
/// cut (see `prove_all`): whether the callee's loop is reached on every call is not asked.
fn tests_by_callee_loop(chains: &Chains, l: &CLoop, inlined: &[CLoop]) -> bool {
    l.head >> CHAIN_SHIFT == 0
        && inlined.iter().any(|c| {
            (chains.sites.get(c.head >> CHAIN_SHIFT).and_then(|s| s.first()))
                .is_some_and(|site| site.block == l.head && site.op == 0 && site.call == 0)
        })
}

/// Guess a constant difference in searches over pairs of source locations.
/// Fall back to no guess when the linear forms alone do not settle it.
/// Building a subtraction for each pair can intern cubically many terms
/// for a loop with many live sums of narrow values.
fn guess_diff(ctx: &Ctx, a: T, b: T) -> Option<u64> {
    ctx.tm.const_diff_by_forms(a, b).ok().flatten()
}

/// Candidates `t = a * c_j + s * c_k + d` for a 32-bit value `t` that changed by `dt` between
/// the two arrivals seen, over the first `n` source locations (values at the first arrival
/// and their change; None where the change is not a constant).
fn two_term(ctx: &mut Ctx, t: T, dt: i64, cv: &[T], dc: &[Option<i64>], n: usize) -> Vec<Cand> {
    let mut out = Vec::new();
    let mut tried = 0;
    for j in 0..n {
        let Some(dj) = dc[j].filter(|&d| d != 0) else { continue };
        for k in 0..n {
            let Some(dk) = dc[k] else { continue };
            if k == j || ctx.tm.as_const(cv[k]).is_some() {
                continue;
            }
            for neg in [false, true] {
                // (a fixed base added is the one-variable form with a base)
                if dk == 0 && !neg {
                    continue;
                }
                let rest = dt - if neg { -dk } else { dk };
                if rest == 0 || rest % dj != 0 || !(-16..=16).contains(&(rest / dj)) || tried >= 48 {
                    continue;
                }
                tried += 1;
                let a = (rest / dj) as u64 & 0xffff_ffff;
                let scaled = ctx.tm.scale(cv[j], a);
                let part = if neg {
                    ctx.tm.sub(scaled, cv[k])
                } else {
                    ctx.tm.add(scaled, cv[k])
                };
                let rest = ctx.tm.sub(t, part);
                if let Some(d) = ctx.tm.as_const(rest) {
                    out.push(Cand::Two(j, a, k, neg, None, d));
                } else if let Some((x, d)) = (0..n).find_map(|x| {
                    let fixed = x != j && x != k && dc[x] == Some(0) && ctx.tm.as_const(cv[x]).is_none();
                    let d = if fixed { guess_diff(ctx, rest, cv[x]) } else { None };
                    d.map(|d| (x, d))
                }) {
                    out.push(Cand::Two(j, a, k, neg, Some(x), d));
                }
            }
        }
    }
    out.truncate(3);
    out
}

/// Cover the binary's cells of an exposed local with locations that hold the object's bytes.
/// Returns the locations whose candidates were replaced.
fn expose(m_locs: &mut Vec<Loc>, m_cover: &mut Cover, sp0: T, e: &ExposedLocal) -> Vec<usize> {
    m_cover.add(m_locs, sp0, e.at, e.size);
    let mut replaced = Vec::new();
    for (i, l) in m_locs.iter_mut().enumerate() {
        if let Place::Mem { base, off, size } = l.place
            && base == sp0
            && off >= e.at
            && off + size as i64 <= e.at + e.size as i64
        {
            l.cands = vec![Cand::Obj(e.base, off - e.at)];
            l.active = 0;
            replaced.push(i);
        }
    }
    replaced
}

/// Carry one more local object across the cut point as visible to external code, found at an
/// arrival (`expose`): the relation grows, so every segment is explored again.
///
/// The refutations this round recorded for the binary's locations whose candidates `expose`
/// replaced are dropped: they name candidates by their index in the list that was replaced, and
/// applied to the new list they would remove the wrong ones or ones that do not exist (#41: an
/// internal error).  Sound: what the dropped refutations said was about candidates that are
/// gone; the new candidate was not checked at the arrivals before this one, but a relation that
/// grew has every segment explored again from it (`grew`), and each arrival there checks it.
fn expose_at_arrival(cut: &mut Cut, sp0: T, e: ExposedLocal) {
    let mut m_cover = Cover::default();
    for l in &cut.m_locs {
        if let Place::Mem { base, off, size } = l.place {
            m_cover.0.entry(base).or_default().extend(off..off + size as i64);
        }
    }
    let replaced = expose(&mut cut.m_locs, &mut m_cover, sp0, &e);
    cut.fail_m.retain(|(i, _)| !replaced.contains(i));
    cut.exposed.push(e);
    cut.grew = true;
}

/// A location of the source that holds the address of a local no external code has seen yet
/// (`p = &fill` on one way into the loop, handed to a callee in the loop): the place of the
/// binary's frame that a machine location paired with it holds at this arrival is noted.
/// Where the location is then left without a fact, and its unknown value would have to
/// point to that local, the local is carried across the cut point as visible to external
/// code (`ExposedLocal`) at that place instead.  Only the choice of a place, as at a call: the
/// place is checked to be aligned and consistent with what the source assumed of the address
/// at every arrival and at the start of every step, the frame cells there are checked to hold
/// the object's bytes, and a wrong place fails the proof.
fn note_pointed(ctx: &mut Ctx, job: &Job, cut: &mut Cut, end: &SegEnd, cvals: &[T]) {
    let sp0 = job.regs[13];
    let top = job.frame_top() as i64;
    let depth = *job.frame_depth.get_or_init(|| super::frame_depth(job.image, job.entry));
    for (i, &v) in cvals.iter().enumerate() {
        let Some((base, off)) = ctx.private_split(v) else {
            continue;
        };
        let Some(d) = ctx.tm.as_const(off) else { continue };
        if cut
            .exposed
            .iter()
            .chain(cut.pointed.iter().map(|p| &p.0))
            .any(|e| e.base == base)
            || !cut.c_full.contains(&base)
        {
            continue;
        }
        let Some((size, align, name)) = end.cx.object(base) else {
            continue;
        };
        let frame_delta = ctx.tm.sub(sp0, base);
        // (the machine location the explored path showed holding this one's value, or this
        // one's value moved by a multiple of another source location and a constant: a
        // pointer `items + 4 * i - 4` that walks the array `items` points to, where `items`
        // is `&classinfo` on one way into the loop.  The place is what the machine location
        // holds less the part the candidate adds, at this arrival.)
        let at = (0..cut.m_locs.len()).find_map(|mi| {
            let m = &cut.m_locs[mi];
            let cand = m.cands.iter().find_map(|c| match c {
                Cand::Rel(j, View::Same) if *j == i => Some(c.clone()),
                Cand::Lin2(_, _, _, Base::Loc(k), _) if *k == i => Some(c.clone()),
                Cand::Lin(j, View::Same, 1, delta) if *j == i && ctx.tm.const_diff(*delta, frame_delta).is_some() => {
                    // The same offset into a local or into its place in the machine frame.
                    Some(c.clone())
                }
                _ => None,
            })?;
            let place = m.place;
            let v = m_read(ctx, job, (&end.m.regs, &end.m.fregs), &end.m.mem, place);
            let v = match &cand {
                Cand::Lin2(j, view, a, _, dd) => {
                    let w = ctx.tm.width(v);
                    let x = apply_view(ctx, cvals[*j], *view, w)?;
                    let s = ctx.tm.scale(x, *a);
                    let s = ctx.tm.add(s, *dd);
                    ctx.tm.sub(v, s)
                }
                _ => v,
            };
            ctx.tm
                .const_diff(v, sp0)
                .map(|k| ((k as u32 as i32 as i64) - (d as u32 as i32 as i64), mi, cand))
        });
        let Some((at, mi, cand)) = at else { continue };
        let clash = cut
            .exposed
            .iter()
            .any(|e| at < e.at + e.size as i64 && e.at < at + size as i64);
        if at < -depth || at + size as i64 > top || at.rem_euclid(align.max(1) as i64) != 0 || clash {
            continue;
        }
        let e = ExposedLocal {
            base,
            at,
            size,
            align: align.clamp(1, 8),
            name,
        };
        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
            eprintln!("    pointed: source {i} at frame {at} by machine {mi}");
        }
        cut.pointed.push((e, mi, i, cand));
    }
}

/// Build the cut point (block, address) with the facts suggested by the explored path.
///
/// `group` lists the addresses of the binary paired with the same block of the source in the
/// plan, where there are several (the compiler made several copies of the loop's head): the
/// arrivals of the source at its block are then paired in order with the arrivals of the
/// binary at any of them, and those at `plan.pc` are what the facts are guessed from.
fn build_cut(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    ex: &Explored,
    id: usize,
    plan: Pair,
    group: &[u32],
) -> Option<Cut> {
    ctx.prof_enter(|| "build-cut".into());
    let r = build_cut_in(ctx, job, chains, ex, id, plan, group);
    ctx.prof_exit();
    r
}

fn build_cut_in(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    ex: &Explored,
    id: usize,
    plan: Pair,
    group: &[u32],
) -> Option<Cut> {
    let p = job.prog;
    let (c_block, m_pc) = (plan.block, plan.pc);
    let frames = chains.frames.get(cut_chain(c_block))?.clone();
    let (_, body) = chains.body(p, c_block)?;
    let inner = frames.last()?.clone();
    let all: Vec<&CutSnap> = ex.c.iter().filter(|s| s.block == c_block).collect();
    let (cs, ms): (Vec<&CutSnap>, Vec<&MachSnap>) = if group.len() > 1 {
        let mut cs = Vec::new();
        let mut ms = Vec::new();
        for (i, m) in ex.m.iter().filter(|s| group.contains(&s.pc)).enumerate() {
            let Some(&c) = all.get(plan.lead - 1 + i) else { break };
            if c.nev != m.nev {
                return None;
            }
            if m.pc == m_pc && ms.len() < 2 {
                cs.push(c);
                ms.push(m);
            }
        }
        (cs, ms)
    } else {
        (
            [plan.lead - 1, plan.lead - 1 + plan.ratio]
                .into_iter()
                .filter_map(|i| all.get(i).copied())
                .collect(),
            ex.m.iter().filter(|s| s.pc == m_pc).take(2).collect(),
        )
    };
    let (c1, m1) = (*cs.first()?, *ms.first()?);
    let second = match (cs.get(1), ms.get(1)) {
        (Some(c), Some(m)) => Some((*c, *m)),
        _ => None,
    };
    // Source locations: every local of the function (and of the functions it is inside, at a
    // cut point inside a followed function), the objects of structure arguments, and
    // whatever else is private and written.
    let mut c_locs = Vec::new();
    let mut c_cover = Cover::default();
    let mut c_full = HashSet::new();
    // (base -> activation, local)
    let mut named: HashMap<T, (usize, usize)> = HashMap::new();
    for (k, fr) in frames.iter().enumerate() {
        for (i, l) in p.funcs[fr.fid as usize].locals.iter().enumerate() {
            let base = local_base(ctx, p, fr, i)?;
            named.insert(base, (k, i));
            let size = p.size_of(l.ty).unwrap_or(0);
            if size == 0 {
                continue;
            }
            // (Too large to track byte by byte.  Firmware hands buffers of a few hundred
            // bytes to calls in a loop, `protob_ios_t` in Trezor's bootloader workflows; a
            // limit only on cost, every byte tracked being a location of the relation.)
            if size > 1024 {
                return None;
            }
            c_cover.add(&mut c_locs, base, 0, size);
            c_full.insert(base);
        }
    }
    for (base, words) in &job.struct_args {
        c_cover.add(&mut c_locs, *base, 0, 4 * words.len() as u32);
        c_full.insert(*base);
    }
    // (Not the floating-point registers of a core that has none: constants that nothing
    // changes or reads, see `Machine::set_core`, which every path starts with.)
    let fregs = if crate::thumb::exec::fp_absent(job.image) {
        0
    } else {
        32
    };
    let mut m_locs: Vec<Loc> = (0..15)
        .map(Place::Reg)
        .chain((0..fregs).map(Place::FReg))
        .map(|place| Loc {
            place,
            cands: Vec::new(),
            active: 0,
            refined: false,
        })
        .collect();
    let mut m_cover = Cover::default();
    let none = HashSet::new();
    // Objects of dynamic size: the same at both arrivals, each with the place of the binary's
    // frame it is guessed to be at (where the explored path handed it to a callee, or else
    // the stack pointer at the arrival: the block a moved stack pointer leaves above it).
    let mut dyns: Vec<DynCut> = Vec::new();
    if !c1.dyns.is_empty() {
        if job.ct.is_some() || job.rt_fn || second.is_some_and(|(c2, _)| c2.dyns != c1.dyns) {
            return None;
        }
        let sp0 = job.regs[13];
        for d in &c1.dyns {
            let at = match ex.bound_dyn.iter().find(|b| b.0 == d.base) {
                Some(b) => b.1,
                None => m1.regs[13],
            };
            if !matches!(ctx.private_split(at), Some((b, _)) if b == sp0) {
                return None;
            }
            let exposed = all.iter().any(|c| c.mem.exposed.iter().any(|e| e.base == d.base));
            let sp_off = ctx.tm.const_diff(at, m1.regs[13]).map(|d| d as u32 as i32 as i64);
            dyns.push(DynCut {
                obj: d.clone(),
                at,
                sp_off,
                size_inv: true,
                size_loc: None,
                at_inv: true,
                exposed,
            });
        }
    }
    let mut c_skip = c_full.clone();
    c_skip.extend(dyns.iter().map(|d| d.obj.base));
    let blocks: Vec<(T, T)> = dyns.iter().map(|d| (d.at, d.obj.size)).collect();
    let frame = Some((job.regs[13], &ex.bound[..]));
    for (c, m) in [Some((c1, m1)), second].into_iter().flatten() {
        for (base, off, size) in extents(ctx, &c.mem, &c_skip)? {
            c_cover.add(&mut c_locs, base, off, size);
        }
        for (base, off, size) in extents_besides(ctx, &m.mem, &none, &blocks, frame)? {
            m_cover.add(&mut m_locs, base, off, size);
        }
    }
    // Locals external code can reach at an arrival seen, with the binary's cells for them.
    let mut exposed: Vec<ExposedLocal> = Vec::new();
    for c in &all {
        for e in &c.mem.exposed {
            if exposed.iter().any(|x| x.base == e.base) {
                continue;
            }
            if dyns.iter().any(|d| d.obj.base == e.base) {
                continue;
            }
            let (_, at, size) = *ex.bound.iter().find(|b| b.0 == e.base)?;
            let &(k, i) = named.get(&e.base)?;
            if e.dyn_size.is_some() || !c_full.contains(&e.base) {
                return None;
            }
            let g = &p.funcs[frames[k].fid as usize];
            exposed.push(ExposedLocal {
                base: e.base,
                at,
                size,
                align: p.align_of(g.locals[i].ty).clamp(1, 8),
                name: format!("&{}.{}#{i}@{}", g.name, g.locals[i].name, frames[k].suffix),
            });
        }
    }
    for e in &exposed {
        let _ = expose(&mut m_locs, &mut m_cover, job.regs[13], e);
    }
    // Values at the first and second arrival.
    let cv1: Vec<T> = c_locs.iter().map(|l| c_read(ctx, job, &c1.mem, l.place)).collect();
    // A cursor sampled in a read-only object may move within that object. Keep
    // those bounds and consider a fixed offset to the binary's cursor.
    let rom_cursors: Vec<Option<(u32, u32)>> = c_locs
        .iter()
        .zip(&cv1)
        .map(|(l, &v)| {
            let Place::Mem { base, off: 0, size: 4 } = l.place else {
                return None;
            };
            let &(frame, local) = named.get(&base)?;
            if !p.is_ptr(p.funcs[frames[frame].fid as usize].locals[local].ty) {
                return None;
            }
            let addr = ctx.tm.as_const(v)? as u32;
            let i = job.env.rom_ranges.partition_point(|&(a, _)| a <= addr);
            if i == 0 || addr >= job.env.rom_ranges[i - 1].1 {
                return None;
            }
            job.env
                .rom
                .iter()
                .filter(|(a, bytes)| addr.wrapping_sub(*a) < bytes.len() as u32)
                .min_by_key(|(_, bytes)| bytes.len())
                .map(|(start, bytes)| (*start, bytes.len() as u32))
        })
        .collect();
    let mv1: Vec<T> = m_locs
        .iter()
        .map(|l| m_read(ctx, job, (&m1.regs, &m1.fregs), &m1.mem, l.place))
        .collect();
    let (cv2, mv2) = match second {
        Some((c2, m2)) => (
            Some(
                c_locs
                    .iter()
                    .map(|l| c_read(ctx, job, &c2.mem, l.place))
                    .collect::<Vec<T>>(),
            ),
            Some(
                m_locs
                    .iter()
                    .map(|l| m_read(ctx, job, (&m2.regs, &m2.fregs), &m2.mem, l.place))
                    .collect::<Vec<T>>(),
            ),
        ),
        None => (None, None),
    };
    let mut found = value_exprs(
        p,
        body,
        c_block & BLOCK_MASK,
        !exposed.is_empty(),
        false,
        !chains.helpers.is_empty(),
    );
    found.extend(member_loads(ctx, job, &frames, &named, (&c_locs, &cv1), &mv1, &found));
    let mut history = Vec::new();
    // An allocator may set two table pointers from one allocation.
    // Recover the element count kept by the binary as their distance.
    // Guess both rounded quotients so the relation captures alignment.
    if !chains.helpers.is_empty() && !c1.mem.world.is_empty() && frames.len() > 1 && !exposed.is_empty() {
        let terms: Vec<_> = found
            .iter()
            .filter(|e| p.is_ptr(e.ty) && matches!(&e.kind, EK::Load(x) if matches!(x.kind,EK::Member(..))))
            .filter_map(|e| Some((e.clone(), value_of(ctx, job, &inner, &c1.mem, e)?)))
            .collect();
        'diff: for (e, t) in &terms {
            let Node::Sum(ts, 0) = ctx.tm.node(*t).clone() else {
                continue;
            };
            if ts.len() != 2 {
                continue;
            }
            for &(m, k) in ts.iter() {
                if !matches!(k, 2 | 4 | 8) || !mv1.contains(&m) {
                    continue;
                }
                let Some((a, base)) = terms.iter().find(|(_, a)| ts.contains(&(*a, 1))) else {
                    continue;
                };
                let at = |t| {
                    c1.mem
                        .world
                        .iter()
                        .rev()
                        .take(12)
                        .find(|w| w.size == 4 && w.guard.is_none() && w.havoc.is_none() && w.val == t)
                        .map(|w| w.addr)
                };
                let (Some(_), Some(_)) = (at(*t), at(*base)) else {
                    continue;
                };
                let (EK::Load(v), EK::Load(w)) = (&e.kind, &a.kind) else {
                    continue;
                };
                history.extend([v.as_ref().clone(), w.as_ref().clone()]);

                let int = |kind| {
                    Box::new(Expr {
                        kind,
                        ty: crate::c::ast::UINT,
                        loc: e.loc,
                    })
                };
                let d = int(EK::Bin(BinOp::Sub, Box::new(e.clone()), Box::new(a.clone())));
                let shift = int(EK::Const(k.trailing_zeros() as u64));
                found.push(*int(EK::Bin(BinOp::Shr, d.clone(), shift.clone())));
                let up = int(EK::Bin(BinOp::Add, d, int(EK::Const(k - 1))));
                found.push(*int(EK::Bin(BinOp::Shr, up, shift)));
                break 'diff;
            }
        }
    }
    let caller_begin = found.len();
    if chains.nested_scans() && frames.len() > 2 {
        let caller = &frames[frames.len() - 2];
        let at = chains.sites[cut_chain(c_block)].last()?.block;
        let b = p.funcs[caller.fid as usize].body.as_ref()?;
        let mut rest = value_exprs(p, b, at, true, true, false);
        rest.retain(|e| {
            matches!(
                e.kind,
                EK::Bin(BinOp::Add | BinOp::Sub | BinOp::And, ..) | EK::PtrAdd(..) | EK::Addr(..) | EK::Load(..)
            )
        });
        found.extend(rest);
    }
    let exprs = std::rc::Rc::new(found);
    // (Reading them where the memory has a long history builds many terms: a cut whose
    // values ran out of budget is not set up, as one whose attempt would stop at once.)
    let values = |ctx: &mut Ctx, mem: &Mem| -> Option<Vec<Option<T>>> {
        let mut out = Vec::with_capacity(exprs.len());
        for e in exprs.iter() {
            if ctx.check_deadline().is_err() {
                chains.cut_short.set(true);
                return None;
            }
            let fr = if out.len() < caller_begin {
                &inner
            } else {
                &frames[frames.len() - 2]
            };
            out.push(value_of(ctx, job, fr, mem, e));
        }
        Some(out)
    };
    let ev1: Vec<Option<T>> = values(ctx, &c1.mem)?;
    let ev2: Option<Vec<Option<T>>> = match second {
        Some((c2, _)) => Some(values(ctx, &c2.mem)?),
        None => None,
    };
    // How much each 32-bit source location changed between the two arrivals, where that is a constant.
    let dc: Vec<Option<i64>> = (0..c_locs.len())
        .map(|i| {
            let c2 = cv2.as_ref()?;
            if ctx.tm.width(cv1[i]) != 32 {
                return None;
            }
            ctx.tm.const_diff(c2[i], cv1[i]).map(|d| crate::term::sext64(d, 32))
        })
        .collect();
    // (Source locations that do not move, with a value that is not a constant: candidates for
    // the sums and differences of two of them below.)
    let fixed: Vec<usize> = (0..c_locs.len())
        .filter(|&j| {
            ctx.tm.width(cv1[j]) == 32
                && ctx.tm.as_const(cv1[j]).is_none()
                && cv2.as_ref().is_none_or(|v| v[j] == cv1[j])
                && !ctx.mentions_uninit(cv1[j])
        })
        .collect();
    let negs: Vec<T> = fixed.iter().map(|&k| ctx.tm.neg(cv1[k])).collect();
    for i in 0..c_locs.len() {
        if cv2.as_ref().is_none_or(|v| v[i] == cv1[i]) {
            c_locs[i].cands.push(Cand::Inv(cv1[i]));
            // The sum or the difference of two other variables that do not move either (and a
            // constant): the bound of a loop of a function the binary has inline, computed
            // from its arguments, `str_index_end = hlen - nlen`, where the arguments are not
            // the same on every way into the loop.  (Found by term, among the variables before
            // this one, as the other relations between source variables.)
            if fixed.contains(&i) && matches!(ctx.tm.node(cv1[i]), Node::Sum(..)) {
                let mut more = Vec::new();
                for (x, &j) in fixed.iter().enumerate() {
                    if j >= i || more.len() >= 2 {
                        continue;
                    }
                    let r = ctx.tm.sub(cv1[i], cv1[j]);
                    for (y, &k) in fixed.iter().enumerate() {
                        if k >= i || y == x || cv1[k] == cv1[j] {
                            continue;
                        }
                        // (a sum once, with the two in order; a difference either way round)
                        let ways: &[(bool, T)] = if y > x {
                            &[(false, cv1[k]), (true, negs[y])]
                        } else {
                            &[(true, negs[y])]
                        };
                        for &(neg, t) in ways {
                            if let Some(d) = guess_diff(ctx, r, t) {
                                more.push(Cand::Two(j, 1, k, neg, None, d));
                            }
                        }
                    }
                }
                more.truncate(2);
                c_locs[i].cands.extend(more);
            }
            continue;
        }
        // Moving in step with an earlier source variable: c_i = a * c_j + b.
        let Some(c2) = &cv2 else { continue };
        let w = c_locs[i].width();
        let Some(di) = ctx.tm.const_diff(c2[i], cv1[i]) else {
            continue;
        };
        for j in 0..i {
            if ctx.tm.width(cv1[j]) != w || c_locs[j].cands.iter().any(|c| matches!(c, Cand::Inv(_))) {
                continue;
            }
            let Some(dj) = ctx.tm.const_diff(c2[j], cv1[j]) else {
                continue;
            };
            let (di, dj) = (crate::term::sext64(di, w), crate::term::sext64(dj, w));
            if dj == 0 || di % dj != 0 {
                continue;
            }
            let a = (di / dj) as u64 & crate::term::mask(w);
            let scaled = ctx.tm.scale(cv1[j], a);
            let b = ctx.tm.sub(cv1[i], scaled);
            c_locs[i].cands.push(Cand::Lin(j, View::Same, a, b));
        }
        if w == 32 {
            let more = two_term(ctx, cv1[i], crate::term::sext64(di, 32), &cv1, &dc, i);
            c_locs[i].cands.extend(more);
        }
    }
    // Across an inlined call, a parameter passed by value can stay equal to the
    // caller's local even when both have different values on different paths
    // into the loop. The compiler can keep the two in one location.
    for (depth, site) in chains.sites[cut_chain(c_block)].iter().enumerate() {
        let (caller, callee) = (&frames[depth], &frames[depth + 1]);
        let Some((call, _)) = crate::c::exec::resumable(p, caller.fid, site) else {
            continue;
        };
        let EK::Call(_, args) = &call.kind else { continue };
        let f = &p.funcs[callee.fid as usize];
        for (i, arg) in args.iter().take(f.nparams).enumerate() {
            let EK::Load(v) = &arg.kind else { continue };
            let EK::Local(j) = v.kind else { continue };
            let ty = f.locals[i].ty;
            if p.unqual(arg.ty) != p.unqual(ty) || !p.is_scalar(ty) || p.is_float(ty) {
                continue;
            }
            let Some(size) = p.size_of(ty).and_then(|n| u8::try_from(n).ok()) else {
                continue;
            };
            let Some(dst) = local_base(ctx, p, callee, i) else {
                continue;
            };
            let Some(src) = local_base(ctx, p, caller, j as usize) else {
                continue;
            };
            let loc = |base| c_locs.iter().position(|l| l.place == Place::Mem { base, off: 0, size });
            if let (Some(from), Some(to)) = (loc(src), loc(dst))
                && from < to
                && cv1[from] == cv1[to]
                && cv2.as_ref().is_none_or(|v| v[from] == v[to])
            {
                c_locs[to].cands.push(Cand::Rel(from, View::Same));
            }
        }
    }
    // A later loop in a caller tests a difference such as i < n - skipped.
    // If the sample enters this inlined loop with skipped = 0, a register
    // holding the difference looks like a copy of n. When n is zero too,
    // even the register holding skipped can look like that copy.
    let mut diffs = Vec::new();
    for (fr, frame) in frames.iter().enumerate().take(frames.len() - 1) {
        let Some(b) = &p.funcs[frame.fid as usize].body else {
            continue;
        };
        let loc = |v: &Expr| {
            let EK::Load(x) = &v.kind else { return None };
            let EK::Local(q) = x.kind else { return None };
            c_locs.iter().position(
                |l| matches!(l.place, Place::Mem { base, off: 0, size: 4 } if named.get(&base) == Some(&(fr, q as usize))),
            )
        };
        for block in &b.blocks {
            let Term::Br(test, ..) = &block.term else { continue };
            for e in test.children() {
                if let EK::Bin(BinOp::Sub, a, z) = &e.kind
                    && let (Some(j), Some(k)) = (loc(a), loc(z))
                    && ctx.tm.as_const(cv1[k]) == Some(0)
                    && !diffs.contains(&(j, k))
                {
                    diffs.push((j, k));
                }
            }
        }
    }
    let mut asks = 0;
    // (questions asked for the constants a path pins a location to, apart: the questions of
    // the other kinds about the locations before, a pointer walking an array, may use up
    // `asks`)
    let mut pin_asks = 0;
    let mut rel_asks = 0;
    let mut pinned_asks = 0;
    let mut const_asks = 0;
    let guarded = !chains.guarded_dispatch.is_empty();
    let mut mask_asks = 0;
    let mut spill_asks = 0;
    let spill_limit = if guarded { 96 } else { 32 };
    let mut table_asks = 0;
    let mut cat_asks = 0;
    let mut val_asks = 0;
    let mut load_asks = 0;
    let mut index_asks = 0;
    let mut sum_asks = 0;
    // (questions asked for `Cand::LinE` facts not found as terms, and for those found as
    // terms at the first arrival but not at the second)
    let mut line_asks = 0;
    let mut line_checks = 0;
    for (i, l) in m_locs.iter_mut().enumerate() {
        let w = l.width();
        let steady = mv2.as_ref().is_none_or(|v| v[i] == mv1[i]);
        if matches!(l.cands.first(), Some(Cand::Obj(..))) {
            continue;
        }
        // (A register holding at each arrival seen the result of another call, which the path
        // pins to the same constant each time: the `true` of the call a loop's test follows,
        // `while (pb_read(s, &b, 1) && (b & 0x80))` with the cut after the call, the binary
        // returning that register where the source returns `true`.  The constant is a guess
        // like every candidate, checked at every arrival.)
        if !steady
            && let (Some(m2), Some(env)) = (&mv2, &ex.env)
            && matches!(l.place, Place::Reg(0..=12))
            && pin_asks < 32
        {
            // (a call's result, or a narrower one widened: a `bool`)
            let ret = |ctx: &Ctx, t: T| {
                let t = match ctx.tm.node(t) {
                    Node::ZExt(x) => *x,
                    _ => t,
                };
                matches!(ctx.tm.node(t), Node::Sym(id) if ctx.tm.sym_name(*id).starts_with("ret"))
            };
            if ret(ctx, mv1[i]) && ret(ctx, m2[i]) {
                let k1 = ctx.tm.eval(mv1[i], env, &mut HashMap::new());
                let k2 = ctx.tm.eval(m2[i], env, &mut HashMap::new());
                if k1 == k2 {
                    let k = ctx.tm.konst(w, k1);
                    pin_asks += 1;
                    if same_on_path(ctx, ex, mv1[i], k) && same_on_path(ctx, ex, m2[i], k) {
                        l.cands.push(Cand::Inv(k));
                    }
                }
            }
        }
        if steady {
            l.cands.push(Cand::Inv(mv1[i]));
            // (A term the path pins to a constant: the result of a test kept to be returned
            // later, `false` on the way into the loop.  The term itself is a value of the path
            // explored, an event's result, which the next arrival does not have.  That
            // result may be the whole value: gcc -O2 enters a loop straight from the exit of
            // the one before, a register still holding the volatile read whose test left it,
            // `0` on that way, and stores that register in the loop as the source's `0`.
            // Symbols the function was entered with are not asked about: a test pinning one
            // is rare, and there are many of them.  The constant is a guess like every
            // candidate, which the base case and the step check at every arrival.)
            let event = match ctx.tm.node(mv1[i]) {
                Node::Sym(id) => {
                    let n = ctx.tm.sym_name(*id);
                    n.starts_with("vol") || n.starts_with("ret")
                }
                _ => true,
            };
            if ctx.tm.as_const(mv1[i]).is_none()
                && pin_asks < 32
                && let Some(env) = &ex.env
                && event
            {
                let k = ctx.tm.eval(mv1[i], env, &mut HashMap::new());
                let k = ctx.tm.konst(w, k);
                pin_asks += 1;
                if same_on_path(ctx, ex, mv1[i], k) {
                    l.cands.push(Cand::Inv(k));
                }
            } else if ctx.tm.as_const(mv1[i]).is_none()
                && pin_asks < 32
                && ex.env.is_none()
                && ctx.tm.ubound(mv1[i], 0) <= 0xff
            {
                // (Without a model of the path, a value of a byte at most that the path pins to
                // 0 or 1: a `_Bool` the code before tested, the flag a first loop computed,
                // which the binary keeps in a register through a second loop to return it.)
                for k in [1, 0] {
                    let k = ctx.tm.konst(w, k);
                    pin_asks += 1;
                    if same_on_path(ctx, ex, mv1[i], k) {
                        l.cands.push(Cand::Inv(k));
                        break;
                    }
                }
            }
        } else if let Some(m2) = &mv2 {
            // (A constant at one arrival and, at the other, a term the path pins to it: a
            // register that holds the character a test found to be zero.)
            for (k, t) in [(mv1[i], m2[i]), (m2[i], mv1[i])] {
                if ctx.tm.as_const(k).is_some() && asks < 64 {
                    asks += 1;
                    if same_on_path(ctx, ex, t, k) {
                        l.cands.push(Cand::Inv(k));
                        break;
                    }
                }
            }
        }
        // A cell of the frame equal to a source variable at the second arrival seen, the
        // variable not written yet at the first (see `never_written`).
        if let (Place::Mem { .. }, Some(c2), Some(m2)) = (l.place, &cv2, &mv2) {
            for (j, &c) in cv1.iter().enumerate() {
                if ctx.tm.width(c) == w
                    && ctx.tm.width(c2[j]) == w
                    && !ctx.mentions_uninit(c2[j])
                    && c2[j] == m2[i]
                    && never_written(ctx, c_locs[j].place, c)
                {
                    l.cands.push(Cand::Rel(j, View::Same));
                }
            }
        }
        // Equal to a source variable at every arrival seen.
        for (j, &c) in cv1.iter().enumerate() {
            for view in views(ctx.tm.width(c), w) {
                let Some(t1) = apply_view(ctx, c, view, w) else {
                    continue;
                };
                if t1 != mv1[i] {
                    continue;
                }
                let also = match (&cv2, &mv2) {
                    (Some(c2), Some(m2)) => match apply_view(ctx, c2[j], view, w) {
                        Some(t2) => same_on_path(ctx, ex, t2, m2[i]),
                        None => false,
                    },
                    _ => true,
                };
                if also {
                    l.cands.push(Cand::Rel(j, view));
                }
            }
        }
        // A word of the frame whose low byte or half-word is a narrower source variable at
        // every arrival seen, its other bits not related to anything (`View::Masked`): a
        // `uint8_t` local handed to a callee that fills it (`pb_read(stream, &byte, 1)` in a
        // loop), its slot in the frame the word GCC's `push {r0, r1, ...}` made for it.  The
        // two sides compare the byte at each call, so the step needs it related.  A guess
        // like every candidate, checked at every arrival.
        if let (Place::Mem { .. }, 32) = (l.place, w)
            && !l.cands.iter().any(|c| matches!(c, Cand::Rel(_, View::Masked(_))))
        {
            for (j, &c) in cv1.iter().enumerate() {
                let cw = ctx.tm.width(c);
                if !matches!(cw, 8 | 16)
                    || ctx.tm.as_const(c).is_some()
                    || ctx.mentions_uninit(c)
                    || l.cands.iter().any(|x| matches!(x, Cand::Rel(m, _) if *m == j))
                {
                    continue;
                }
                let low = |ctx: &mut Ctx, t: T| ctx.tm.extract(t, 0, cw);
                if low(ctx, mv1[i]) != c {
                    continue;
                }
                let also = match (&cv2, &mv2) {
                    (Some(c2), Some(m2)) => {
                        let l2 = low(ctx, m2[i]);
                        ctx.tm.width(c2[j]) == cw && same_on_path(ctx, ex, c2[j], l2)
                    }
                    _ => true,
                };
                // (one such candidate per location, as where an arrival guesses it: `lows`)
                if also {
                    l.cands.push(Cand::Rel(j, View::Masked(crate::term::mask(cw) as u32)));
                    break;
                }
            }
        }
        if matches!(l.place, Place::Reg(0..=12 | 14)) {
            for &(j, k) in &diffs {
                if mv1[i] == cv1[j] {
                    l.cands.push(Cand::Rel(k, View::Same));
                    l.cands.push(Cand::Two(j, 1, k, true, None, 0));
                }
            }
        }
        if chains.direct_only {
            continue;
        }
        // A second scan can recover a cursor from the first scan's
        // base and length. If it advances by the same step as a local,
        // try direct equality too, even for a scratch register.
        if !chains.guard_headers.is_empty()
            && w == 32
            && matches!(l.place, Place::Reg(0..=3 | 12))
            && let Some(m2) = &mv2
            && let Some(delta) = ctx.tm.const_diff(m2[i], mv1[i])
            && delta != 0
        {
            let step = crate::term::sext64(delta, 32);
            for (j, &d) in dc.iter().enumerate() {
                if d == Some(step) && ctx.tm.width(cv1[j]) == 32 && cv1[j] != mv1[i] {
                    l.cands.push(Cand::Rel(j, View::Same));
                }
            }
        }
        // Equal to a source variable without being the same term: the two sides computed the
        // value in different ways (a minimum as a conditional move, say), or the path
        // explored makes two variables equal that are not on other paths.
        // (also a register that holds the same value at both arrivals, not an address in the
        // frame: a bound the paths into the loop compute differently, such as a clamped index)
        // (and, guessed from a single arrival, any register: an induction variable the
        // binary keeps in a scratch register, a term the path explored pins to the source
        // variable's value)
        let single = mv2.is_none() && matches!(l.place, Place::Reg(0..=12));
        let kept = matches!(l.place, Place::Reg(4..=11) | Place::Mem { .. })
            || (mv2.is_some()
                && steady
                && matches!(l.place, Place::Reg(_))
                && !may_point_private_besides(ctx, mv1[i], &[]))
            || single;
        // (Also either half of a 64-bit variable, in any register: a `long long` the code
        // keeps in two, as an accumulator shifted by a byte at a time.)
        let halves = mv2.is_some() && w == 32 && matches!(l.place, Place::Reg(0..=12));
        // (And a narrower variable zero-extended: a `bool` the source made `x != 0` of a
        // callee's `bool` result, which the binary keeps as the result itself, `zext(x)`: equal
        // where the path knows `x < 2`, never as terms.  gcc -O2's
        // `mp_repl_continue_with_input` keeps `starts_with_compound_keyword` in r7 so.  A
        // guess like the others, asked of the path and checked at every arrival and by the
        // step.)
        // (Not a location that holds what a callee-saved register or the return address held
        // at the entry, as the registers themselves and the frame cells the prologue saved them
        // in do: no source variable is computed from those, and the asks they would take, one
        // per source variable, are the budget of the frame cells after them.  A guess not made,
        // never a fact assumed.)
        // (A location already equal to a source variable as a term asks from a budget of its
        // own: the frame cells that keep a parameter come before the one that keeps a value
        // the two sides computed in different ways.)
        let saved = saved_register(job, mv1[i]);
        // On the sampled path a spill may equal two different locals.
        // Include the equality already asserted on that path as a guess.
        if w == 32
            && matches!(l.place, Place::Mem { .. })
            && matches!(ctx.tm.node(mv1[i]), Node::Sym(_))
            && cut_chain(c_block) != 0
        {
            for (j, &v) in cv1.iter().enumerate() {
                if v != mv1[i]
                    && ctx.tm.width(v) == w
                    && matches!(ctx.tm.node(v), Node::Sym(_))
                    && !ctx.mentions_uninit(v)
                    && ex.known.contains(&ctx.tm.eq(v, mv1[i]))
                {
                    l.cands.push(Cand::Rel(j, View::Same));
                }
            }
        }
        // Two pre-indexed loads in a byte comparison. At the first
        // arrival the index may be zero, hiding p + i - 1 as p - 1.
        // The step checks which index (if any) the pointer follows.
        if w == 32 && single && matches!(ctx.tm.node(mv1[i]), Node::Sum(_, 0xffffffff)) && paired_reads(job.image, m_pc)
        {
            for (k, &v) in cv1.iter().enumerate() {
                if ctx.tm.width(v) == w && ctx.tm.const_diff(mv1[i], v) == Some(0xffffffff) && !ctx.mentions_uninit(v) {
                    let d = ctx.tm.konst(32, 0xffffffff);
                    // Start with the innermost, most recently declared locals.
                    // Using the loop index before a caller's equal value
                    // makes the addresses of both reads match as terms.
                    for (j, &u) in cv1.iter().enumerate().rev() {
                        if ctx.tm.width(u) == w && ctx.tm.as_const(u) == Some(0) {
                            l.cands.push(Cand::Lin2(j, View::Same, 1, Base::Loc(k), d));
                        }
                    }
                }
            }
        }
        let related = l.cands.iter().any(|x| matches!(x, Cand::Rel(..)));
        // A signed variable-length operand starts at 0 or -1 according to a bit
        // in the first byte. GCC can sign-extend that bit into a scratch register
        // (sbfx), while the source branches to choose the initial constant. Try
        // relating a changing accumulator at both arrivals on the explored path.
        // Also try an index that starts at zero and moves by the same constant
        // as the register. GCC can reuse a status word the path tested for zero.
        // The word can also initialize a pointer to null, with both sides
        // assigning it the same address on the path to the next arrival.
        // Keep the direct equality even if the offset inferred from that word
        // will be refuted on a later iteration.
        if !related
            && !steady
            && matches!(l.place, Place::Reg(0..=12))
            && ctx.tm.as_const(mv1[i]).is_none()
            && let (Some(c2), Some(m2)) = (&cv2, &mv2)
        {
            for (j, &c) in cv1.iter().enumerate() {
                if ctx.tm.width(c) == w
                    && matches!(ctx.tm.as_const(c), Some(0 | 0xffff_ffff))
                    && c2[j] != c
                    && (c2[j] == m2[i]
                        || matches!(ctx.tm.node(mv1[i]), Node::SExt(bit) if ctx.tm.width(*bit) == 1)
                        || (ctx.tm.as_const(c) == Some(0)
                            && ctx
                                .tm
                                .const_diff(c2[j], c)
                                .is_some_and(|d| ctx.tm.const_diff(m2[i], mv1[i]) == Some(d))))
                    && !ctx.mentions_uninit(c2[j])
                    && pin_asks < 32
                {
                    pin_asks += 1;
                    if same_on_path(ctx, ex, c, mv1[i]) && same_on_path(ctx, ex, c2[j], m2[i]) {
                        l.cands.push(Cand::Rel(j, View::Same));
                        break;
                    }
                }
            }
        }
        // An inner loop can keep the outer index as it was
        // before the increment or decrement at the dispatch.
        if guarded
            && let Some(c2) = &cv2
            && !related
            && w == 32
            && steady
            && matches!(l.place, Place::Reg(0..=12))
            && ctx.tm.as_const(mv1[i]).is_none()
        {
            for (j, &c) in cv1.iter().enumerate() {
                if ctx.tm.width(c) == 32
                    && c2[j] == c
                    && let Some(d) = ctx.tm.const_diff(mv1[i], c)
                    && (d == 1 || d == u32::MAX as u64)
                {
                    l.cands.push(Cand::Lin(j, View::Same, 1, ctx.tm.konst(32, d)));
                }
            }
        }
        // A table pointer or a narrow field spilled to the stack can have
        // a different term on each side: a load from a read-only table
        // before and after a call, or a byte extracted from a wider load.
        // Give these a few questions of their own, even when the registers
        // before the spills used up the ordinary budget. Also try
        // registers for a nested dispatch, even on prefixes with
        // only one arrival at the selected body.
        if !related
            && w == 32
            && steady
            && (matches!(l.place, Place::Mem { .. }) && (cv2.is_some() || guarded)
                || guarded && matches!(l.place, Place::Reg(0..=12)))
            && ctx.tm.as_const(mv1[i]).is_none()
        {
            let base = ctx.tm.offset(mv1[i]);
            let table = job.image.read_const(base as u32, 1).is_some();
            let narrow = matches!(ctx.tm.node(mv1[i]), Node::ZExt(_));
            for (j, &c) in cv1.iter().enumerate() {
                if spill_asks >= spill_limit || (!table && !narrow) {
                    break;
                }
                if ctx.tm.width(c) <= w
                    && cv2.as_ref().is_none_or(|c2| c == c2[j])
                    && (table && ctx.tm.width(c) == w && ctx.tm.offset(c) == base
                        || narrow && ctx.tm.ubound(c, 0) == ctx.tm.ubound(mv1[i], 0))
                    && !ctx.mentions_uninit(c)
                {
                    spill_asks += 1;
                    let v = ctx.tm.zext(c, w);
                    if same_on_path(ctx, ex, v, mv1[i]) {
                        l.cands
                            .push(Cand::Rel(j, if ctx.tm.width(c) == w { View::Same } else { View::Zext }));
                    }
                }
            }
        }
        // An inner loop can keep a pointer into the outer loop's array.
        // The two computations of its base can differ by an alias condition
        // already settled on this path. Try the same local when a scaled
        // index and offset match, even if earlier registers used up the
        // ordinary comparisons.
        if !related
            && steady
            && matches!(l.place, Place::Reg(0..=12))
            && let Node::Sum(mt, mc) = ctx.tm.node(mv1[i]).clone()
        {
            for (j, &c) in cv1.iter().enumerate() {
                if ctx.tm.width(c) == w
                    && let Node::Sum(ct, cc) = ctx.tm.node(c)
                    && *cc == mc
                    && ct.iter().any(|x| x.1 != 1 && mt.contains(x))
                    && cv2.as_ref().is_none_or(|v| v[j] == c)
                    && !ctx.mentions_uninit(c)
                    && index_asks < 8
                {
                    index_asks += 1;
                    if same_on_path(ctx, ex, c, mv1[i]) {
                        l.cands.push(Cand::Rel(j, View::Same));
                        break;
                    }
                }
            }
        }
        let n = if related { &mut rel_asks } else { &mut asks };
        if (kept || halves) && !saved && ctx.tm.as_const(mv1[i]).is_none() && *n < 64 {
            for (j, &c) in cv1.iter().enumerate() {
                let views: &[View] = if ctx.tm.width(c) == w && kept {
                    &[View::Same]
                } else if ctx.tm.width(c) < w && kept && ctx.tm.as_const(c).is_none() {
                    &[View::Zext]
                } else if halves && ctx.tm.width(c) == 64 {
                    &[View::Part(0), View::Part(32)]
                } else if halves
                    && ctx.tm.width(c) < w
                    && ctx.tm.as_const(c).is_none()
                    && cv2.as_ref().is_some_and(|c2| c2[j] != c)
                {
                    // (a `uint8_t` that changes from round to round, which the code computes
                    // in a scratch register a round ahead, by masks of wider values rather
                    // than as the byte the source builds)
                    &[View::Zext]
                } else {
                    &[]
                };
                for &view in views {
                    // (a constant in the source at the first arrival may be an input in the
                    // binary that the path condition pins)
                    let Some(t1) = apply_view(ctx, c, view, w) else {
                        continue;
                    };
                    let t2 = (cv2.as_ref()).and_then(|c2| apply_view(ctx, c2[j], view, w));
                    // (A constant of the source and a term of the binary that does not move,
                    // which the path pins to that constant: a length the source stored as
                    // zero on the branch the path took, which the binary computed as a
                    // clamped difference and keeps in a callee-saved register.  Not asked where
                    // the model of the path, if there is one, gives the term another value.)
                    let pinned = ctx.tm.as_const(t1).is_some()
                        && steady
                        && t2.is_none_or(|t2| t2 == t1)
                        && matches!(l.place, Place::Reg(4..=11))
                        && ex.env.as_ref().is_none_or(|env| {
                            Some(ctx.tm.eval(mv1[i], env, &mut HashMap::new())) == ctx.tm.as_const(t1)
                        });
                    if ctx.mentions_uninit(c)
                        || l.cands.iter().any(|x| matches!(x, Cand::Rel(k, _) if *k == j))
                        || (ctx.tm.as_const(t1).is_some()
                            && !single
                            && !pinned
                            && view == View::Same
                            && !matches!((t2, &mv2), (Some(t2), Some(m2)) if t2 == m2[i] && t2 != t1)
                            && !counts_on(ctx, t1, t2, mv1[i], mv2.as_ref().map(|m2| m2[i])))
                        || *n >= 64
                    {
                        continue;
                    }
                    *n += 1;
                    if !same_on_path(ctx, ex, t1, mv1[i]) {
                        continue;
                    }
                    let also = match (t2, &mv2) {
                        (Some(t2), Some(m2)) => same_on_path(ctx, ex, t2, m2[i]),
                        (None, Some(_)) => false,
                        _ => true,
                    };
                    if also {
                        l.cands.push(Cand::Rel(j, view));
                    }
                }
            }
        }
        // A register (or a cell of the frame) that holds, at every arrival seen, the
        // constant a source variable has there: the path explored is one on which the
        // variable does not change (a count that is zero, so that shifting it leaves it
        // zero), and on which the location, a term of the inputs or a constant, is pinned to
        // that constant.  On other paths the location keeps the variable as it changes.
        // (Only a guess, of each such variable, checked like the others; without it the
        // location is free in the step, and what the binary computes from it differs from
        // what the source does.)
        if matches!(l.place, Place::Reg(0..=12) | Place::Mem { .. })
            && const_asks < 24
            && let Some(env) = &ex.env
        {
            let k = ctx.tm.eval(mv1[i], env, &mut HashMap::new());
            let k2 = mv2.as_ref().map(|m2| ctx.tm.eval(m2[i], env, &mut HashMap::new()));
            let mut here = 0;
            for (j, &c) in cv1.iter().enumerate() {
                if here >= 4 || const_asks >= 24 || k2.is_some_and(|k2| k2 != k) {
                    break;
                }
                let view = if ctx.tm.width(c) == w { View::Same } else { View::Zext };
                if ctx.tm.width(c) > w
                    || cv2.as_ref().is_some_and(|c2| c2[j] != c)
                    || l.cands.iter().any(|x| matches!(x, Cand::Rel(m, _) if *m == j))
                {
                    continue;
                }
                let Some(t) = apply_view(ctx, c, view, w) else {
                    continue;
                };
                if ctx.tm.as_const(t) != Some(k) || t == mv1[i] {
                    continue;
                }
                here += 1;
                const_asks += 1;
                if !same_on_path(ctx, ex, t, mv1[i]) {
                    continue;
                }
                if let Some(m2) = &mv2
                    && !same_on_path(ctx, ex, t, m2[i])
                {
                    continue;
                }
                l.cands.push(Cand::Rel(j, view));
            }
        }
        // A packed table index can change while its quotient still
        // has the same value at both arrivals. Prefer the exact match
        // to expressions pinned to that value only on the sampled path.
        // The other slots remain available for fields stored by the loop.
        let quotient = if steady && matches!(l.place, Place::Reg(0..=12 | 14)) && ctx.tm.as_const(mv1[i]).is_some() {
            ev2.as_ref().and_then(|e2| {
                (0..ev1.len()).find(|&k| {
                    matches!(exprs[k].kind, EK::Bin(BinOp::Div, ..)) && ev1[k] == Some(mv1[i]) && e2[k] == Some(mv1[i])
                })
            })
        } else {
            None
        };
        // A frame cell that holds a constant at every arrival seen, which a variable (or an
        // expression) of the source has on the path explored only because the path's
        // conditions pin it: a flag the compiler spilled where the path had tested it, and
        // that other paths into the loop store another value of.  (Or a register the code
        // keeps across calls: the bound of a second loop, `n - k` with `k` 0 and `n` the count
        // the first loop ran to on the path explored.  Or a low register a loop that makes
        // no call of its own keeps it in, or the cell of `!flag` next to the one of `flag`:
        // clang's c_if_cond, a tail call that negates the flag made a loop, and loops inside
        // it that pass the flag on, where every cell of the frame and every register holds a
        // constant the path pinned, so that a few asks for each of the first ones leave none
        // for the last.)  Only guesses: each is checked at every arrival like any other.
        if let Some(k) = quotient {
            l.cands.push(Cand::Val(k, View::Same));
        } else if steady
            && matches!(l.place, Place::Mem { .. } | Place::Reg(0..=12))
            && ctx.tm.as_const(mv1[i]).is_some()
            && pinned_asks < 48
        {
            let vals: Vec<(bool, usize, T)> = (cv1.iter().enumerate().map(|(j, &c)| (true, j, c)))
                .chain(ev1.iter().enumerate().filter_map(|(k, e)| e.map(|e| (false, k, e))))
                .collect();
            for (loc, j, c) in vals {
                if ctx.tm.as_const(c).is_some()
                    || ctx.tm.width(c) > w
                    || ctx.mentions_uninit(c)
                    || pinned_asks >= 48
                    || cv2.as_ref().is_some_and(|c2| loc && c2[j] != c)
                {
                    continue;
                }
                let view = if ctx.tm.width(c) == w { View::Same } else { View::Zext };
                let Some(t) = apply_view(ctx, c, view, w) else {
                    continue;
                };
                // (not the constant in the model of the path explored: not pinned to it)
                if let Some(env) = &ex.env
                    && Some(ctx.tm.eval(t, env, &mut HashMap::new())) != ctx.tm.as_const(mv1[i])
                {
                    continue;
                }
                pinned_asks += 1;
                if same_on_path(ctx, ex, t, mv1[i]) {
                    l.cands.push(if loc { Cand::Rel(j, view) } else { Cand::Val(j, view) });
                }
            }
        }
        // In an inlined loop a spill can be zero only on the path
        // sampled, e.g. the false flag reused for an optional pointer
        // or an empty count reused for the size of a later copy. Try
        // the local and scaled sizes that also vanish on that path.
        if !chains.inline_headers.is_empty()
            && steady
            && w == 32
            && matches!(l.place, Place::Mem { .. })
            && ctx.tm.as_const(mv1[i]).is_none()
            && l.cands
                .iter()
                .any(|q| matches!(q, Cand::Inv(v) if ctx.tm.as_const(*v) == Some(0)))
        {
            for (j, &c) in cv1.iter().enumerate() {
                if ctx.tm.width(c) == w
                    && ctx.tm.as_const(c) == Some(0)
                    && cv2.as_ref().is_none_or(|v| v[j] == c)
                    && !l.cands.iter().any(|q| matches!(q, Cand::Rel(k, _) if *k == j))
                {
                    l.cands.push(Cand::Rel(j, View::Same));
                }
            }
            for (k, &e) in ev1.iter().enumerate() {
                if let Some(t) = e
                    && ctx.tm.width(t) == w
                    && ev2.as_ref().is_none_or(|v| v[k] == e)
                    && matches!(exprs[k].kind, EK::Bin(BinOp::Mul, ..))
                    && !ctx.mentions_uninit(t)
                    && same_on_path(ctx, ex, t, mv1[i])
                {
                    l.cands.push(Cand::Val(k, View::Same));
                }
            }
        }
        // A saved bit test can look constant on the sampled path.
        if chains.nested_scans()
            && steady
            && w == 32
            && ctx.tm.as_const(mv1[i]).is_some()
            && matches!(l.place, Place::Reg(4..=11) | Place::Mem { .. })
        {
            for (k, &e) in ev1.iter().enumerate() {
                if let Some(t) = e
                    && ctx.tm.width(t) == w
                    && ev2.as_ref().is_none_or(|v| v[k] == e)
                    && matches!(exprs[k].kind, EK::Bin(BinOp::And, ..))
                    && (t == mv1[i] || !ctx.mentions_uninit(t) && same_on_path(ctx, ex, t, mv1[i]))
                {
                    l.cands.push(Cand::Val(k, View::Same));
                }
            }
        }
        if chains.nested_scans()
            && steady
            && w == 32
            && matches!(l.place, Place::Mem { .. } | Place::Reg(0..=12))
            && ctx.tm.as_const(mv1[i]).is_none()
        {
            // A bound kept in the frame for a later loop can be a
            // difference of locals of an outer function.
            if let Node::Sum(ts, d) = ctx.tm.node(mv1[i])
                && let [(x, a), (y, b)] = &ts[..]
            {
                for (t, scale, u, sign) in [(*x, *a, *y, *b), (*y, *b, *x, *a)] {
                    if sign != 1 && sign != 0xffffffff {
                        continue;
                    }
                    for &j in fixed.iter().filter(|&&j| cv1[j] == t) {
                        for &k in fixed.iter().filter(|&&k| cv1[k] == u) {
                            l.cands.push(Cand::Two(j, scale, k, sign != 1, None, *d));
                        }
                    }
                }
            }
            // If the cursor advanced while a counter went down, the
            // binary may keep a fixed base to resume from at the end.
            for (j, &c) in cv1.iter().enumerate() {
                if c != mv1[i] || ctx.mentions_uninit(c) {
                    continue;
                }
                let Some(step @ (1 | 2 | 4 | 8)) = dc[j] else { continue };
                for (k, &v) in cv1.iter().enumerate() {
                    if dc[k] != Some(-1) {
                        continue;
                    }
                    for &x in &fixed {
                        if cv1[x] == v {
                            l.cands.push(Cand::Stride(j, k, x, step as u64));
                        }
                    }
                }
            }
        }
        // A later loop bound, less a constant. The register can also
        // match a plain local when one term of the bound starts at zero.
        if w == 32 && steady && matches!(l.place, Place::Reg(0..=12)) && ctx.tm.as_const(mv1[i]).is_none() {
            for (j, t) in ev1.iter().enumerate() {
                if let Some(t) = t
                    && ctx.tm.width(*t) == 32
                    && ctx.tm.as_const(*t).is_none()
                    && ev2.as_ref().is_none_or(|e| e[j] == Some(*t))
                    && let Some(d) = ctx.tm.const_diff(mv1[i], *t)
                    && d != 0
                {
                    let b = ctx.tm.konst(32, d);
                    l.cands.push(Cand::LinE(j, 1, None, b));
                }
            }
        }
        // A scaled copy of a source variable that does not move: an index kept as a byte
        // offset across a call.
        if w == 32 && steady {
            for (j, &c) in cv1.iter().enumerate() {
                if ctx.tm.width(c) != 32 || cv2.as_ref().is_some_and(|c2| c2[j] != c) {
                    continue;
                }
                for a in [2u64, 4, 8] {
                    let scaled = ctx.tm.scale(c, a);
                    if scaled == mv1[i] {
                        let zero = ctx.tm.konst(32, 0);
                        l.cands.push(Cand::Lin(j, View::Same, a, zero));
                    }
                }
            }
        }
        // Two narrow source variables side by side (see `Cand::Cat`): a register that the
        // binary loaded two adjacent fields into with one load, where the source has a local
        // of each.  Asked on the path explored of pairs whose widths make the location's.
        // (Only a guess, checked like every other.)
        if w == 32 && matches!(l.place, Place::Reg(_)) && ctx.tm.as_const(mv1[i]).is_none() && cat_asks < 16 {
            let narrow: Vec<usize> = (0..cv1.len())
                .filter(|&j| {
                    let cw = ctx.tm.width(cv1[j]);
                    (cw == 8 || cw == 16) && ctx.tm.as_const(cv1[j]).is_none() && !ctx.mentions_uninit(cv1[j])
                })
                .collect();
            'cat: for &lo in &narrow {
                for &hi in &narrow {
                    if lo == hi || ctx.tm.width(cv1[lo]) as u32 + ctx.tm.width(cv1[hi]) as u32 != 32 {
                        continue;
                    }
                    if cat_asks >= 16 {
                        break 'cat;
                    }
                    let t1 = ctx.tm.concat(cv1[hi], cv1[lo]);
                    if t1 != mv1[i] {
                        // (asked only where the path's model, if any, gives the two one value)
                        if let Some(env) = &ex.env
                            && ctx.tm.eval(t1, env, &mut HashMap::new())
                                != ctx.tm.eval(mv1[i], env, &mut HashMap::new())
                        {
                            continue;
                        }
                        cat_asks += 1;
                        if !same_on_path(ctx, ex, t1, mv1[i]) {
                            continue;
                        }
                    }
                    if let (Some(c2), Some(m2)) = (&cv2, &mv2) {
                        let t2 = ctx.tm.concat(c2[hi], c2[lo]);
                        if !same_on_path(ctx, ex, t2, m2[i]) {
                            continue;
                        }
                    }
                    l.cands.push(Cand::Cat(lo, hi));
                    break 'cat;
                }
            }
        }
        // A scaled source variable plus another variable or the value of an expression, and
        // a constant, none of which moves: the end of an array kept as a pointer (`&a[n]`)
        // where `a` and `n` are not the same on every entry to the loop (a loop inside an
        // outer one, or inside a loop made of tail calls). An expression plus a constant
        // may fit only the sampled path. Keep looking for the base and bound too, since
        // a matching scaled index below prompts the range facts needed by earlier loops.
        if w == 32
            && steady
            && l.cands
                .iter()
                .all(|c| matches!(c, Cand::Inv(_) | Cand::LinE(_, 1, None, _)))
            && let Node::Sum(ts, _) = ctx.tm.node(mv1[i]).clone()
            && ts.len() >= 2
        {
            let mut more = Vec::new();
            for &(t, a) in &ts {
                if ![2u64, 4, 8].contains(&a) {
                    continue;
                }
                let Some(j) = (0..cv1.len()).find(|&j| cv1[j] == t && cv2.as_ref().is_none_or(|c2| c2[j] == t)) else {
                    continue;
                };
                let scaled = ctx.tm.scale(t, a);
                let b = ctx.tm.sub(mv1[i], scaled);
                for (k, &ck) in cv1.iter().enumerate() {
                    if k != j
                        && ctx.tm.width(ck) == 32
                        && ctx.tm.as_const(ck).is_none()
                        && cv2.as_ref().is_none_or(|c2| c2[k] == ck)
                        && let Some(d) = ctx.tm.const_diff(b, ck)
                    {
                        let d = ctx.tm.konst(32, d);
                        more.push(Cand::Lin2(j, View::Same, a, Base::Loc(k), d));
                    }
                }
                for (k, &ek) in ev1.iter().enumerate() {
                    if let Some(ek) = ek
                        && ctx.tm.width(ek) == 32
                        && ctx.tm.as_const(ek).is_none()
                        && ev2.as_ref().is_none_or(|e| e[k] == Some(ek))
                        && let Some(d) = ctx.tm.const_diff(b, ek)
                    {
                        let d = ctx.tm.konst(32, d);
                        more.push(Cand::Lin2(j, View::Same, a, Base::Expr(k), d));
                    }
                }
            }
            more.truncate(4);
            l.cands.extend(more);
        }
        // The sum of two source variables (and a constant), none of which moves: the end of a
        // byte range kept as a pointer (`haystack + str_index_end`, each a variable of a
        // function the binary has inline), where neither is the same on every entry to the
        // loop.  (Found by term: the difference with one variable is the other.)
        if w == 32
            && steady
            && !l.cands.iter().any(|c| !matches!(c, Cand::Inv(_)))
            && matches!(ctx.tm.node(mv1[i]), Node::Sum(..))
        {
            let still = |j: usize, c: T| {
                ctx.tm.width(c) == 32 && ctx.tm.as_const(c).is_none() && cv2.as_ref().is_none_or(|c2| c2[j] == c)
            };
            let fixed: Vec<usize> = (0..cv1.len()).filter(|&j| still(j, cv1[j])).collect();
            let mut more = Vec::new();
            for &j in &fixed {
                let b = ctx.tm.sub(mv1[i], cv1[j]);
                for &k in &fixed {
                    if k > j
                        && cv1[k] != cv1[j]
                        && let Some(d) = guess_diff(ctx, b, cv1[k])
                    {
                        let d = ctx.tm.konst(32, d);
                        more.push(Cand::Lin2(j, View::Same, 1, Base::Loc(k), d));
                    }
                }
            }
            more.truncate(4);
            l.cands.extend(more);
        }
        // A pointer held before its length was added and a pointer from which
        // the source has already subtracted a base. The earlier pointer
        // may only be recoverable as a sum or difference of two locals.
        if w == 32
            && steady
            && !l.cands.iter().any(|c| !matches!(c, Cand::Inv(_)))
            && matches!(ctx.tm.node(mv1[i]), Node::Sum(..) | Node::Load(..))
        {
            let fixed = cv1
                .iter()
                .enumerate()
                .filter(|&(j, &c)| {
                    ctx.tm.width(c) == 32 && ctx.tm.as_const(c).is_none() && cv2.as_ref().is_none_or(|c2| c2[j] == c)
                })
                .map(|(j, &c)| (c, j))
                .collect::<HashMap<_, _>>();
            let mut more = Vec::new();
            for (k, &c) in cv1.iter().enumerate() {
                if !matches!(ctx.tm.node(c), Node::Sum(..)) || !fixed.contains_key(&c) {
                    continue;
                }
                for (a, t) in [(1, ctx.tm.sub(mv1[i], c)), (0xffff_ffff, ctx.tm.sub(c, mv1[i]))] {
                    if let Some(&j) = fixed.get(&t)
                        && j != k
                        && more.len() < 4
                    {
                        let zero = ctx.tm.konst(32, 0);
                        more.push(Cand::Lin2(j, View::Same, a, Base::Loc(k), zero));
                    }
                }
            }
            l.cands.extend(more);
        }
        // A loop-invariant sum held in a register can contain a bit field
        // extracted in different ways by the source and binary. Give sums with
        // the same offset their own budget when the ordinary questions ran out.
        if w == 32
            && steady
            && !related
            && (asks >= 64 || val_asks >= 32)
            && matches!(l.place, Place::Reg(4..=11))
            && let Node::Sum(_, offset) = *ctx.tm.node(mv1[i])
            && offset != 0
            && sum_asks < 16
        {
            let locals = cv1.iter().enumerate().filter_map(|(j, &c)| {
                cv2.as_ref()
                    .is_none_or(|v| v[j] == c)
                    .then_some((c, Cand::Rel(j, View::Same)))
            });
            let exprs = ev1.iter().enumerate().filter_map(|(j, &e)| {
                let c = e?;
                ev2.as_ref()
                    .is_none_or(|v| v[j] == e)
                    .then_some((c, Cand::Val(j, View::Same)))
            });
            for (t, cand) in locals.chain(exprs) {
                if t != mv1[i]
                    && ctx.tm.width(t) == w
                    && matches!(ctx.tm.node(t), Node::Sum(_, k) if *k == offset)
                    && !ctx.mentions_uninit(t)
                    && sum_asks < 16
                {
                    sum_asks += 1;
                    if same_on_path(ctx, ex, t, mv1[i]) {
                        l.cands.push(cand);
                        break;
                    }
                }
            }
        }
        // Equal to the value of an expression of the source at every arrival seen (at most
        // three, in the order of the expressions; and one of the same term besides, where
        // those are only equal on the path explored: `input[0]` equal to `*i` there must
        // not take the place of `*i`).
        if matches!(l.place, Place::Reg(_)) || w == 32 {
            let mut exact = false;
            for (extra, (k, v1)) in [false, true]
                .into_iter()
                .flat_map(|extra| ev1.iter().enumerate().map(move |kv| (extra, kv)))
            {
                let Some(v1) = *v1 else { continue };
                if extra && exact {
                    break;
                }
                for view in views(ctx.tm.width(v1), w) {
                    if !matches!(view, View::Same | View::Zext | View::Sext) {
                        continue;
                    }
                    // Two distinct constants can show a register tracking an expression
                    // (for example, a character loaded from a table). Where the loop writes
                    // to memory, also try a field with the same constant at both arrivals.
                    // Of two counters cached in registers, the sampled branch may change
                    // only one. Require exact matches and check both on every path.
                    if ctx.tm.as_const(mv1[i]).is_some() {
                        let field = view == View::Same
                            && matches!(l.place, Place::Reg(0..=12 | 14))
                            && matches!(&exprs[k].kind, EK::Load(x) if matches!(x.kind, EK::Member(..)))
                            && second.is_some_and(|(c2, _)| c2.mem.stores > c1.mem.stores);
                        // The first byte of a constant table may be the
                        // only sample before the inner search starts.
                        // Recheck the load on all subsequent arrivals.
                        let byte = !chains.enclosing.is_empty()
                            && view == View::Zext
                            && ctx.tm.width(v1) == 8
                            && matches!(&exprs[k].kind, EK::Load(x) if matches!(x.kind, EK::Deref(..)))
                            && apply_view(ctx, v1, view, w) == Some(mv1[i]);
                        let matched = byte
                            || match (&ev2, &mv2) {
                                (Some(e2), Some(m2)) => {
                                    ctx.tm.as_const(m2[i]).is_some()
                                        && (m2[i] != mv1[i] || field)
                                        && apply_view(ctx, v1, view, w) == Some(mv1[i])
                                        && e2[k].and_then(|v| apply_view(ctx, v, view, w)) == Some(m2[i])
                                }
                                _ => false,
                            };
                        if !extra && matched && l.cands.iter().filter(|c| matches!(c, Cand::Val(..))).count() < 3 {
                            l.cands.push(Cand::Val(k, view));
                        }
                        continue;
                    }
                    if extra
                        && (exact
                            || l.cands
                                .iter()
                                .any(|c| matches!(c, Cand::Val(j, v) if *j == k && *v == view)))
                    {
                        continue;
                    }
                    // (Or not the same term: the binary computed the address another way, a
                    // byte index as `x >> 6` where the source has `x / 16 / 4`.)
                    let same = match apply_view(ctx, v1, view, w) {
                        Some(t1) if t1 == mv1[i] => true,
                        _ if extra => continue,
                        // A saved load can include a choice for an exposed
                        // object ruled out by the time the source reads the
                        // same member. Allow a few more comparisons where
                        // this is the only difference in the outer load.
                        Some(t1)
                            if load_asks < 32 && !c1.mem.exposed.is_empty() && conditional_load(ctx, mv1[i], t1) =>
                        {
                            load_asks += 1;
                            if !same_on_path(ctx, ex, t1, mv1[i]) {
                                continue;
                            }
                            false
                        }
                        Some(t1)
                            if guarded
                                && mask_asks < 16
                                && matches!(exprs[k].kind, EK::Bin(BinOp::And, ..))
                                && ctx.tm.ubound(t1, 0) == ctx.tm.ubound(mv1[i], 0)
                                && ctx.tm.ubound(t1, 0) <= 255
                                && matches!(l.place, Place::Reg(0..=12)) =>
                        {
                            mask_asks += 1;
                            if !same_on_path(ctx, ex, t1, mv1[i]) {
                                continue;
                            }
                            false
                        }
                        Some(t1) if val_asks < 32 && ctx.tm.as_const(t1).is_none() => {
                            val_asks += 1;
                            if !same_on_path(ctx, ex, t1, mv1[i]) {
                                continue;
                            }
                            false
                        }
                        _ => continue,
                    };
                    let also = match (&ev2, &mv2) {
                        (Some(e2), Some(m2)) => match e2[k].and_then(|v| apply_view(ctx, v, view, w)) {
                            Some(t2) => same_on_path(ctx, ex, t2, m2[i]),
                            None => false,
                        },
                        _ => true,
                    };
                    if also && (extra || l.cands.iter().filter(|c| matches!(c, Cand::Val(..))).count() < 3) {
                        l.cands.push(Cand::Val(k, view));
                        exact |= same;
                    }
                }
            }
        }
        // A source variable that moves, plus or minus one that does not (zero-extended where
        // narrower) and a constant, at both arrivals: a character before the compiler added
        // the offset the source added in the arm the binary has yet to finish (`c +=
        // base_char - 10`, the binary at its own add of `base_char - 10`).  (By value: the
        // variable need not move by a constant.)
        // (Guessed from one arrival alone, a copy of a loop head, see `Lazy::add_dyn`, with
        // whatever pair fits it.)
        // (Only in the attempt for a loop the binary may go round without passing the cut
        // address, see `attempt`.)
        if w == 32
            && chains.split_ok.get()
            && mv2.is_some() == cv2.is_some()
            && ctx.tm.as_const(mv1[i]).is_none()
            && !l.cands.iter().any(|c| !matches!(c, Cand::Inv(_)))
        {
            let c2 = cv2.clone().unwrap_or_else(|| cv1.clone());
            let m2 = mv2.clone().unwrap_or_else(|| mv1.clone());
            let one = cv2.is_none();
            let mut more = Vec::new();
            // (A pair is tried only where the terms of the one that does not move are among
            // those of the binary's value or of the one that moves, each as its sum's: the
            // sums are built for those pairs alone, not for every pair.)
            let has = ctx.tm.linear(mv1[i]).0;
            let mut fixed: Vec<(usize, Vec<(T, u64)>)> = Vec::new();
            for k in 0..cv1.len() {
                if cv1[k] != c2[k] || ctx.tm.as_const(cv1[k]).is_some() || ctx.tm.width(cv1[k]) > 32 {
                    continue;
                }
                let k1 = ctx.tm.zext(cv1[k], 32);
                let ts = ctx.tm.linear(k1).0;
                if !ts.is_empty() {
                    fixed.push((k, ts));
                }
            }
            for j in 0..cv1.len() {
                if fixed.is_empty() {
                    break;
                }
                if ctx.tm.width(cv1[j]) != 32 || ctx.tm.as_const(cv1[j]).is_some() || (!one && cv1[j] == c2[j]) {
                    continue;
                }
                let moves = ctx.tm.linear(cv1[j]).0;
                for (k, ts) in &fixed {
                    let k = *k;
                    if more.len() >= 2 {
                        break;
                    }
                    if k == j || !ts.iter().all(|t| has.iter().chain(&moves).any(|h| h.0 == t.0)) {
                        continue;
                    }
                    let (k1, k2) = (ctx.tm.zext(cv1[k], 32), ctx.tm.zext(c2[k], 32));
                    for neg in [false, true] {
                        let (p1, p2) = if neg {
                            (ctx.tm.sub(cv1[j], k1), ctx.tm.sub(c2[j], k2))
                        } else {
                            (ctx.tm.add(cv1[j], k1), ctx.tm.add(c2[j], k2))
                        };
                        if let Some(d) = ctx.tm.const_diff(mv1[i], p1)
                            && ctx.tm.const_diff(m2[i], p2) == Some(d)
                            && (d != 0 || !one)
                        {
                            more.push(Cand::Two(j, 1, k, neg, None, d));
                        }
                    }
                }
            }
            l.cands.extend(more);
        }
        // A combination of two source variables that move.
        if w == 32
            && let Some(m2) = &mv2
            && ctx.tm.as_const(mv1[i]).is_none()
            && let Some(dm) = ctx.tm.const_diff(m2[i], mv1[i])
        {
            let more = two_term(ctx, mv1[i], crate::term::sext64(dm, 32), &cv1, &dc, cv1.len());
            l.cands.extend(more);
        }
        // Guessed from one arrival only (a copy of a loop head, see `Lazy::add_copy`): a
        // source variable plus a small constant, as a pointer the binary has not moved yet
        // where the source has (`s += 2; s++` done by one add at the next copy's top).
        // In an unrolled Rust scan the compiler can spill the base
        // minus the group width to the stack for the last byte load.
        // It stays fixed in this scan but depends on how the first ended.
        let spill = plan.ratio > 1 && p.rust.contains_key(&inner.fid) && matches!(l.place, Place::Mem { .. });
        if (cv2.is_none() || (chains.nested_scans() || spill) && steady) && w == 32 {
            let machine_constant = ctx.tm.as_const(mv1[i]).is_some();
            for (j, &c) in cv1.iter().enumerate() {
                if ctx.tm.width(c) != 32
                    || cv2.as_ref().is_some_and(|c2| c2[j] != c)
                    || (machine_constant || ctx.tm.as_const(c).is_some()) && rom_cursors[j].is_none()
                {
                    continue;
                }
                if let Some(d) = ctx.tm.const_diff(mv1[i], c)
                    && d != 0
                    && crate::term::sext64(d, 32).unsigned_abs() <= 16
                {
                    l.cands.push(Cand::Lin(j, View::Same, 1, ctx.tm.konst(32, d)));
                }
            }
        }
        // Moving in step with a source variable: m = a * c + b.
        if let (Some(c2), Some(m2), 32) = (&cv2, &mv2, w)
            && let Some(dm) = ctx.tm.const_diff(m2[i], mv1[i])
            && dm != 0
        {
            for (j, &c) in cv1.iter().enumerate() {
                let cw = ctx.tm.width(c);
                let Some(dc) = ctx.tm.const_diff(c2[j], c) else {
                    continue;
                };
                let view = match cw {
                    32 => View::Same,
                    8 | 16 => View::Zext,
                    _ => continue,
                };
                let (dm, dc) = (dm as u32 as i32 as i64, crate::term::sext64(dc, cw));
                if dc == 0 || dm % dc != 0 {
                    continue;
                }
                let a = (dm / dc) as u64 & 0xffff_ffff;
                let Some(v1) = apply_view(ctx, c, view, 32) else {
                    continue;
                };
                let scaled = ctx.tm.scale(v1, a);
                let b = ctx.tm.sub(mv1[i], scaled);
                if a == 1 && ctx.tm.as_const(b) == Some(0) {
                    continue; // already a plain equality
                }
                l.cands.push(Cand::Lin(j, view, a, b));
                // The same with the constant part read from the source's state, when it is
                // the value of a variable or of an expression there.
                if let Some(bc) = ctx.tm.as_const(b) {
                    // (a constant the path explored gave a variable that does not move: the
                    // length of a string the path pinned, `i = len - n` for the index of a
                    // loop that counts `n` down)
                    if bc != 0 {
                        let mut n = 0;
                        for (k, &ck) in cv1.iter().enumerate() {
                            if n < 2 && k != j && ctx.tm.width(ck) == 32 && ck == b && c2[k] == ck {
                                let zero = ctx.tm.konst(32, 0);
                                l.cands.push(Cand::Lin2(j, view, a, Base::Loc(k), zero));
                                n += 1;
                            }
                        }
                    }
                    continue;
                }
                // (or zero on the path explored: a register that held a pointer up to the end
                // of an earlier loop, null there, then counts from it)
                let zero = ctx.tm.konst(32, 0);
                if asks < 64 && {
                    asks += 1;
                    same_on_path(ctx, ex, b, zero)
                } {
                    l.cands.push(Cand::Lin(j, view, a, zero));
                }
                let mut more = Vec::new();
                for (k, &ck) in cv1.iter().enumerate() {
                    if k != j && ctx.tm.width(ck) == 32 && ctx.tm.as_const(ck).is_none() && c2[k] == ck {
                        let rest = ctx.tm.sub(b, ck);
                        if ctx.tm.as_const(rest).is_some() || entry_only(ctx, rest) {
                            more.push(Cand::Lin2(j, view, a, Base::Loc(k), rest));
                        } else if table_asks < 32
                            && ctx.tm.offset(b) == ctx.tm.offset(ck)
                            && job.image.read_const(ctx.tm.offset(b) as u32, 1).is_some()
                            && !ctx.mentions_uninit(ck)
                            && {
                                table_asks += 1;
                                same_on_path(ctx, ex, b, ck)
                            }
                        {
                            // For a cursor into a read-only table, subtracting
                            // the scaled index can give the source pointer
                            // only under the conditions on this path.
                            more.push(Cand::Lin2(j, view, a, Base::Loc(k), zero));
                        }
                    }
                }
                for (k, &ek) in ev1.iter().enumerate() {
                    if let Some(ek) = ek
                        && ctx.tm.width(ek) == 32
                        && ctx.tm.as_const(ek).is_none()
                        && let Some(d) = ctx.tm.const_diff(b, ek)
                        && ev2.as_ref().is_some_and(|e| e[k] == Some(ek))
                    {
                        let d = ctx.tm.konst(32, d);
                        more.push(Cand::Lin2(j, view, a, Base::Expr(k), d));
                    }
                }
                // (or equal to the expression's value on the path explored, not as terms: a
                // pointer to the element counted from an index that starts at a value the path
                // pins, `i = x & 3` where `x` is known aligned)
                if asks < 64 && !more.iter().any(|c| matches!(c, Cand::Lin2(_, _, _, Base::Expr(_), _))) {
                    // (those that are a part of the sum first: the rest is what the path
                    // pins, `table + 8 * (flags & 2)` where the binary took the index from a
                    // register it had cleared by a mask the path knows to give zero)
                    let parts = ctx.tm.linear(b).0;
                    let mut order: Vec<(usize, T)> =
                        ev1.iter().enumerate().filter_map(|(k, e)| e.map(|e| (k, e))).collect();
                    order.sort_by_key(|&(_, e)| !parts.contains(&(e, 1)));
                    for (k, ek) in order {
                        if ctx.tm.width(ek) != 32
                            || ctx.tm.as_const(ek).is_some()
                            || ev2.as_ref().is_none_or(|e| e[k] != Some(ek))
                            || ctx.tm.const_diff(b, ek).is_some()
                            || asks >= 64
                        {
                            continue;
                        }
                        asks += 1;
                        if same_on_path(ctx, ex, b, ek) {
                            let zero = ctx.tm.konst(32, 0);
                            more.push(Cand::Lin2(j, view, a, Base::Expr(k), zero));
                            break;
                        }
                    }
                }
                // (kept apart from those, which are many where the bases are the inputs)
                let mut asked = Vec::new();
                if asks < 64 {
                    // (or not as terms: a bound computed another way than the source did,
                    // or equal to another variable on the path explored)
                    for (k, &ck) in cv1.iter().enumerate() {
                        if k == j
                            || more
                                .iter()
                                .any(|c| matches!(c, Cand::Lin2(_, _, _, Base::Loc(x), _) if *x == k))
                            || ctx.tm.width(ck) != 32
                            || ctx.tm.as_const(ck).is_some()
                            || c2[k] != ck
                            || ctx.mentions_uninit(ck)
                        {
                            continue;
                        }
                        asks += 1;
                        if same_on_path(ctx, ex, b, ck) {
                            let zero = ctx.tm.konst(32, 0);
                            asked.push(Cand::Lin2(j, view, a, Base::Loc(k), zero));
                        }
                    }
                }
                more.truncate(4);
                asked.truncate(2);
                l.cands.extend(more);
                l.cands.extend(asked);
            }
            // Moving in step with the value of an expression of the source, scaled, where
            // the two are not found related as terms (see the general case below): the
            // source reads the count through the stores made on the way, as another term
            // of the same value.  The scale is then the machine location's step or its
            // opposite (the index moving by one), and both arrivals are compared on the
            // path explored, with the constant part read from the first if it is a
            // constant or a term of the inputs, else zero.  (A byte offset kept for an
            // index the source computes afresh at every iteration, `4 * (rest->len - n +
            // i)`: see `Cand::LinE`.)
            // (Only for a location nothing else ties to the source's state: no plain or
            // scaled copy of a variable or expression, no copy plus a constant or an input.)
            let dm = crate::term::sext64(dm, 32);
            let tied = l.cands.iter().any(|c| match c {
                Cand::Inv(_) => false,
                Cand::Lin(_, _, _, b) => ctx.tm.as_const(*b).is_some() || entry_only(ctx, *b),
                _ => true,
            });
            let m_addrs = if tied { HashSet::new() } else { load_addrs(ctx, mv1[i]) };
            if !m_addrs.is_empty() && [1, 2, 4, 8].contains(&dm.unsigned_abs()) {
                for (k, (&e1, e2)) in ev1.iter().zip(ev2.iter().flatten()).enumerate() {
                    let (Some(e1), Some(e2)) = (e1, *e2) else { continue };
                    if line_asks >= 24 {
                        break;
                    }
                    // (and only an expression that reads memory at an address the location's
                    // value was read from: the count)
                    if ctx.tm.width(e1) != 32
                        || ctx.tm.width(e2) != 32
                        || ctx.tm.as_const(e1).is_some()
                        || l.cands.iter().any(|c| matches!(c, Cand::LinE(..)))
                        || load_addrs(ctx, e1).is_disjoint(&m_addrs)
                        || ctx.tm.const_diff(e2, e1).is_some()
                    {
                        continue;
                    }
                    for a in [dm as u64 & 0xffff_ffff, dm.wrapping_neg() as u64 & 0xffff_ffff] {
                        let scaled = ctx.tm.scale(e1, a);
                        let mut b = ctx.tm.sub(mv1[i], scaled);
                        if !(ctx.tm.as_const(b).is_some() || entry_only(ctx, b)) {
                            b = ctx.tm.konst(32, 0);
                            if differ_in_model(ctx, ex, scaled, mv1[i]) {
                                continue;
                            }
                            line_asks += 1;
                            if !same_on_path(ctx, ex, scaled, mv1[i]) {
                                continue;
                            }
                        }
                        let s2 = ctx.tm.scale(e2, a);
                        let s2 = ctx.tm.add(s2, b);
                        if differ_in_model(ctx, ex, s2, m2[i]) {
                            continue;
                        }
                        line_asks += 1;
                        if same_on_path(ctx, ex, s2, m2[i]) {
                            l.cands.push(Cand::LinE(k, a, None, b));
                            break;
                        }
                    }
                }
            }
        }
        // A scaled expression of the source, plus or minus a source variable or plus another
        // expression, and a constant or a term of the inputs: a count the source reads from
        // memory at every iteration, kept by the binary as read once (`items + rest->len`,
        // `parser->top - 1`, `parser->top - i - 1`; see `Cand::LinE`).  Found by term at the
        // first arrival, the expression's value a term of the location's; at the second
        // compared as terms, or failing that on the path explored.  A location that holds
        // such a value read from memory as it is (`parser->top` read once before a loop
        // that pops with `i` counting down, and the top stored only after it: `parser->top
        // - i + n` at every arrival) is one term of a sum, with a base.
        let terms = match ctx.tm.node(mv1[i]).clone() {
            Node::Sum(ts, _) => Some((ts, true)),
            Node::Load(..) => Some((vec![(mv1[i], 1)].into_boxed_slice(), false)),
            _ => None,
        };
        // The source updates two fields by the same amount. The compiler
        // can keep both original loads and count iterations with just one
        // field, then reconstruct the other on exit. Guess the difference
        // of the current fields plus the original value of the second one.
        if w == 32
            && steady
            && matches!(l.place, Place::Reg(0..=12))
            && matches!(ctx.tm.node(mv1[i]), Node::Load(..))
            && let (Some(e2), Some(m2)) = (&ev2, &mv2)
            && let Some(k) = ev1.iter().position(|v| *v == Some(mv1[i]))
            && let Some(step) = e2[k].and_then(|next| ctx.tm.const_diff(next, mv1[i]))
            && step != 0
        {
            for (j, &other) in ev1.iter().enumerate() {
                if let Some(b) = other
                    && b != mv1[i]
                    && ctx.tm.width(b) == 32
                    // Only remember a load from an ordinary memory snapshot
                    // on the way in, never a step's fresh memory.
                    && let Node::Load(epoch, addr) = *ctx.tm.node(b)
                    && epoch < crate::sym::HAVOC_BASE && entry_only(ctx, addr)
                    && mv1.iter().zip(m2).any(|(&x, &y)| x == b && y == b)
                    && e2[j].and_then(|next| ctx.tm.const_diff(next, b)) == Some(step)
                {
                    l.cands.push(Cand::LinE(k, 1, Some((Base::Expr(j), true)), b));
                    break;
                }
            }
        }
        // A load's fixed field offset can be part of the source address expression
        // even though the machine register only holds the rest of the address.
        if w == 32
            && matches!(l.place, Place::Reg(0..=12))
            && !l.cands.iter().any(|c| match c {
                Cand::Inv(_) => false,
                Cand::Lin(_, _, _, b) => entry_only(ctx, *b),
                _ => true,
            })
            && let (Some(e2), Some(m2)) = (&ev2, &mv2)
        {
            for (k, (a, b)) in ev1.iter().zip(e2).enumerate() {
                if !matches!(exprs[k].kind, EK::Addr(_) | EK::PtrAdd(..)) {
                    continue;
                }
                if let (Some(a), Some(b)) = (*a, *b)
                    && let Some(d) = ctx.tm.const_diff(mv1[i], a)
                    && d != 0
                    && crate::term::sext64(d, 32).unsigned_abs() <= 32
                    && ctx.tm.const_diff(m2[i], b) == Some(d)
                {
                    let d = ctx.tm.konst(32, d);
                    l.cands.push(Cand::LinE(k, 1, None, d));
                    break;
                }
            }
        }
        if !chains.helpers.is_empty()
            && w == 32
            && matches!(l.place, Place::Reg(_))
            && let Node::Sum(ts, 0) = ctx.tm.node(mv1[i]).clone()
            && ts.len() == 2
            && let Some(&(t, a)) = ts.iter().find(|&&(_, a)| matches!(a, 2 | 4 | 8))
            && let Some(&(b, _)) = ts.iter().find(|&&(_, a)| a == 1)
            && let Some(j) = ev1.iter().position(|&x| x == Some(t))
            && let Some(k) = ev1
                .iter()
                .enumerate()
                .position(|(k, &x)| x == Some(b) && matches!(exprs[k].kind, EK::Load(..)))
            && !l
                .cands
                .iter()
                .any(|c| matches!(c,Cand::LinE(_,s,Some((Base::Expr(_),_)),_) if *s==a))
        {
            let d = ctx.tm.konst(32, 0);

            l.cands.push(Cand::LinE(j, a, Some((Base::Expr(k), false)), d));
        }
        if w == 32
            && ctx.tm.as_const(mv1[i]).is_none()
            && !l.cands.iter().any(|c| matches!(c, Cand::LinE(..)))
            && let Some((ts, sum)) = terms
        {
            let mut more: Vec<Cand> = Vec::new();
            let pinned = |ctx: &mut Ctx, t: T| ctx.tm.as_const(t).is_some() || entry_only(ctx, t);
            for &(t, a) in ts.iter() {
                if ![1u64, 2, 4, 8, 0xffff_ffff, 0xffff_fffc].contains(&a) {
                    continue;
                }
                let Some(k) = (0..ev1.len()).find(|&k| ev1[k] == Some(t)) else {
                    continue;
                };
                let scaled = ctx.tm.scale(t, a);
                let rest = ctx.tm.sub(mv1[i], scaled);
                let mut found: Vec<Cand> = Vec::new();
                // (without a base, the value itself is `Cand::Val`)
                if sum && pinned(ctx, rest) {
                    found.push(Cand::LinE(k, a, None, rest));
                }
                for (j, &cj) in cv1.iter().enumerate() {
                    if ctx.tm.width(cj) != 32 || ctx.tm.as_const(cj).is_some() {
                        continue;
                    }
                    for neg in [false, true] {
                        let d = if neg {
                            ctx.tm.add(rest, cj)
                        } else {
                            ctx.tm.sub(rest, cj)
                        };
                        if pinned(ctx, d) {
                            found.push(Cand::LinE(k, a, Some((Base::Loc(j), neg)), d));
                        }
                    }
                }
                for (k2, &e) in ev1.iter().enumerate() {
                    if let Some(e) = e
                        && k2 != k
                        && ctx.tm.width(e) == 32
                        && ctx.tm.as_const(e).is_none()
                        && let d = ctx.tm.sub(rest, e)
                        && pinned(ctx, d)
                    {
                        found.push(Cand::LinE(k, a, Some((Base::Expr(k2), false)), d));
                    }
                }
                for c in found {
                    if more.len() >= 4 {
                        break;
                    }
                    // (the second arrival: as terms, or on the path explored)
                    let ok = match (&cv2, &ev2, &mv2) {
                        (Some(c2), Some(e2), Some(m2)) => match expected(ctx, &c, c2, e2, &[], 32) {
                            Some(v) if v == m2[i] => true,
                            Some(v) if line_checks < 24 && !differ_in_model(ctx, ex, v, m2[i]) => {
                                line_checks += 1;
                                same_on_path(ctx, ex, v, m2[i])
                            }
                            _ => false,
                        },
                        _ => true,
                    };
                    if ok {
                        more.push(c);
                    }
                }
            }
            l.cands.extend(more);
        }
    }
    // The frame cell of a local whose value at a second return is modelled holds that local
    // at every call (see `verify::RtPath`): a guess worth trying at every cut point, whatever
    // the path explored shows (the local may be a constant there that the cell holds as an
    // input the path pins).
    for &(i, size, off) in job.rt_map.borrow().iter().flatten() {
        // (locals of the function under verification, the outermost activation)
        let (local, member) = job.rt_cands.members.place(i);
        let Some(base) = local_base(ctx, p, &frames[0], local as usize) else {
            continue;
        };
        let place = |l: &Loc, b: T, o: i64| matches!(l.place, Place::Mem { base, off, size: n } if base == b && off == o && n == size);
        let Some(j) = c_locs.iter().position(|l| place(l, base, i64::from(member))) else {
            continue;
        };
        if let Some(l) = m_locs.iter_mut().find(|l| place(l, job.regs[13], off))
            && !matches!(l.cands.first(), Some(Cand::Obj(..)))
            && !l.cands.iter().any(|c| matches!(c, Cand::Rel(k, View::Same) if *k == j))
        {
            l.cands.push(Cand::Rel(j, View::Same));
        }
    }
    // The branch condition under which the cut block is entered.
    let mut pred = None;
    let mut pred_exprs = Vec::new();
    if let Some((b, taken)) = c1.last_br
        && cs.iter().all(|s| s.last_br == c1.last_br)
        && let Term::Br(e, ..) = &body.blocks[b].term
        && pure_conditions(p, e, taken, &mut pred_exprs)
    {
        pred = Some((b, taken));
    } else {
        pred_exprs.clear();
    }
    let mut vfacts = match (&cv2, &mv2, &ex.env) {
        (Some(cv2), Some(mv2), Some(env)) if plan.ratio > 1 || plan.sync => {
            guess_vfacts(ctx, job, &c_locs, &m_locs, (&cv1, cv2), (&mv1, mv2), env)
        }
        _ => Vec::new(),
    };
    let family = chains.helpers.contains_key(&cut_chain(c_block));
    let root = family || chains.helpers.values().any(|x| x.0 == c_block);
    if root {
        for (j, l) in c_locs.iter().enumerate() {
            let Place::Mem { base, off, size: 4 } = l.place else {
                continue;
            };
            if exposed.iter().any(|x| x.base == base) {
                let zero = ctx.tm.konst(32, 0);
                let equal = ctx.tm.eq(cv1[j], zero);
                if ex.known.contains(&equal) || ctx.tm.is_true(equal) {
                    vfacts.push(VFact::AtMost(VRef::C(j), 0));
                }
            }
            if family
                && off == 0
                && let Some(&(k, i)) = named.get(&base)
                && k == frames.len() - 1
                && matches!(
                    p.ty(p.funcs[frames[k].fid as usize].locals[i].ty),
                    Type::Int { signed: true, .. }
                )
            {
                vfacts.push(VFact::AtMost(VRef::C(j), 0x7fff_ffff));
                for (n, &m) in mv1.iter().enumerate().take(15) {
                    if ctx.tm.width(m) == 32
                        && ctx.tm.as_const(m).is_none()
                        && ctx.tm.ubound(m, 0) <= 0xffff
                        && ctx.tm.const_diff(m, cv1[j]) == Some(1)
                    {
                        vfacts.push(VFact::Ult(VRef::C(j), VRef::M(n)));
                    }
                }
            }
        }
    }
    // A loop walks up to a member of an object, possibly an exposed
    // local passed to a callee. The binary can compare for equality at
    // the head. Guess i <= bound when we see the index increase by one
    // and can identify the member with a source location.
    if let Some(cv2) = &cv2
        && let Some(b) = body.blocks.get(c_block & BLOCK_MASK)
        && let Term::Br(e, ..) = &b.term
        && let EK::Bin(BinOp::Lt, x, y) = &e.kind
        && let EK::Load(l) = &x.kind
        && let EK::Local(i) = l.kind
        && let EK::Load(r) = &y.kind
        && matches!(r.kind, EK::Member(..))
        && !p.is_signed(x.ty)
        && !p.is_signed(y.ty)
        && p.bits(x.ty) == 32
        && p.bits(y.ty) == 32
        && let Some(base) = local_base(ctx, p, &inner, i as usize)
        && let Some(j) = c_locs
            .iter()
            .position(|l| l.place == Place::Mem { base, off: 0, size: 4 })
        && ctx.tm.const_diff(cv2[j], cv1[j]) == Some(1)
        && let Some(bound) = value_of(ctx, job, &inner, &c1.mem, y)
        && ctx.tm.as_const(bound).is_none()
        && let Some(k) = cv1.iter().position(|&v| v == bound)
    {
        let f = VFact::Ule(VRef::C(j), VRef::C(k));
        if !vfacts.contains(&f) {
            vfacts.push(f);
        }
    }
    for (i, bounds) in rom_cursors.iter().enumerate() {
        if let Some((start, len)) = *bounds {
            vfacts.push(VFact::Within(VRef::C(i), start, len));
        }
    }
    // (Elsewhere, the low bits of a source variable that goes up or down by a multiple of a
    // power of two, the same at both arrivals: an index going two at a time, `for (i = 1; i
    // + 1 < n; i += 2)`, which the binary compares for equality with the last value it takes,
    // the same test only for an index of that parity.  A guess like the rest.)
    if let (Some(cv2), false) = (&cv2, plan.ratio > 1 || plan.sync) {
        for x in 0..c_locs.len() {
            if ctx.tm.width(cv1[x]) != 32 || ctx.tm.width(cv2[x]) != 32 {
                continue;
            }
            let Some(d) = ctx.tm.const_diff(cv2[x], cv1[x]).map(|d| d & 0xffff_ffff) else {
                continue;
            };
            if d == 0 || d.trailing_zeros() == 0 {
                continue;
            }
            let mask = (1u64 << d.trailing_zeros().min(16)) - 1;
            let low = match (ctx.tm.as_const(cv1[x]), &ex.env) {
                (Some(k), _) => Some(k),
                (None, Some(env)) => Some(ctx.tm.eval(cv1[x], env, &mut HashMap::new())),
                _ => None,
            };
            if let Some(k) = low
                && !vfacts.contains(&VFact::Low(VRef::C(x), mask, k & mask))
            {
                vfacts.push(VFact::Low(VRef::C(x), mask, k & mask));
            }
            // The same low bits taken relative to a variable the loop does not move: a count
            // going down by four from a size (`remaining -= 4` while `remaining >= 4`), whose
            // low bits are those of the size, where the binary walks a pointer up to the
            // start plus the size rounded down (`p != buf + (n & ~3)`).  Both exits agree
            // only for a count whose low bits are the size's, which no constant says.  A guess
            // like the rest: assumed at the start of a step, checked at every arrival.
            let Some(env) = &ex.env else { continue };
            let mut memo = HashMap::new();
            let xv = ctx.tm.eval(cv1[x], env, &mut memo);
            let mut n = 0;
            for y in 0..c_locs.len() {
                if y == x
                    || n >= 4
                    || cv1[y] != cv2[y]
                    || ctx.tm.width(cv1[y]) != 32
                    || ctx.tm.as_const(cv1[y]).is_some()
                {
                    continue;
                }
                let c = ctx.tm.eval(cv1[y], env, &mut memo).wrapping_sub(xv) & mask;
                let f = VFact::DiffLow(VRef::C(x), VRef::C(y), mask, c);
                if !vfacts.contains(&f) {
                    vfacts.push(f);
                    n += 1;
                }
            }
        }
    }
    // A source variable the binary keeps scaled by `a` (a count kept as the distance between
    // two pointers) is related to it only while `a` times it does not wrap round: without
    // that bound the scaled value is zero for counts other than zero, and the two sides part
    // at the test that ends the loop.  The bound is a guess like the rest, true at the first
    // arrival where the count starts from a size, and kept by a count that only goes down.
    let mut scaled: Vec<(usize, u64)> = Vec::new();
    for l in m_locs.iter().chain(c_locs.iter()) {
        for c in &l.cands {
            let (j, a) = match *c {
                Cand::Two(j, a, ..) => (j, a),
                _ => continue,
            };
            let a = (a as u32 as i32).unsigned_abs() as u64;
            if a >= 2 && ctx.tm.width(cv1[j]) == 32 && !scaled.contains(&(j, a)) {
                scaled.push((j, a));
            }
        }
    }
    // The same for a pointer kept as `base + a * index` and one kept as `base + a * bound`
    // (the end of an array), with the same base and scale: the binary compares the two
    // pointers where the source compares index and bound, the same test only if neither
    // wraps round when scaled.
    let lin2: Vec<(usize, u64, Base)> = (m_locs.iter())
        .flat_map(|l| l.cands.iter())
        .filter_map(|c| match *c {
            Cand::Lin2(j, View::Same, a, base, _) if (2..=8).contains(&a) && ctx.tm.width(cv1[j]) == 32 => {
                Some((j, a, base))
            }
            _ => None,
        })
        .collect();
    for &(j, a, base) in &lin2 {
        if lin2.iter().any(|&(k, b, base2)| k != j && b == a && base2 == base) && !scaled.contains(&(j, a)) {
            scaled.push((j, a));
        }
    }
    for (j, a) in scaled {
        let f = VFact::AtMost(VRef::C(j), 0xffff_ffff / a);
        if !vfacts.contains(&f) {
            vfacts.push(f);
        }
    }
    // Objects of dynamic size: the location that holds the size, the machine locations that
    // hold addresses in the binary's block, the source locations that point into the object.
    for (k, d) in dyns.iter_mut().enumerate() {
        let steady = |j: usize| cv2.as_ref().is_none_or(|v| v[j] == cv1[j]);
        d.size_loc = (0..c_locs.len()).find(|&j| {
            ctx.tm.width(cv1[j]) == 32
                && steady(j)
                && (cv1[j] == d.obj.size || same_on_path(ctx, ex, cv1[j], d.obj.size))
        });
        let into: Vec<usize> = (0..c_locs.len())
            .filter(|&j| {
                ctx.tm.width(cv1[j]) == 32 && matches!(ctx.private_split(cv1[j]), Some((b, _)) if b == d.obj.base)
            })
            .collect();
        for &j in &into {
            c_locs[j].cands.push(Cand::Into(k, true));
            c_locs[j].cands.push(Cand::Into(k, false));
        }
        for (i, l) in m_locs.iter_mut().enumerate() {
            if l.width() != 32 || matches!(l.cands.first(), Some(Cand::Obj(..))) {
                continue;
            }
            if let Some(c) = ctx.tm.const_diff(mv1[i], d.at) {
                l.cands.push(Cand::DynAt(k, c));
            }
            for &j in &into {
                let off = ctx.tm.sub(cv1[j], d.obj.base);
                let x = ctx.tm.add(d.at, off);
                if let Some(c) = ctx.tm.const_diff(mv1[i], x) {
                    l.cands.push(Cand::DynPtr(k, j, c));
                }
            }
        }
    }
    // A source location that keeps its value from one arrival to the next and that the path
    // assumed not null (it dereferenced it): not null at the loop head either.  A guess like
    // the rest, which the base case proves where the dereference came before the loop.
    let zero = ctx.tm.konst(32, 0);
    // Caller and inlined callee locals may hold the same pointer.
    // Count distinct sampled values toward the candidate budget.
    let mut nonzero = HashSet::new();
    for (i, l) in c_locs.iter().enumerate() {
        let v = cv1[i];
        if nonzero.len() >= 4 || l.width() != 32 || ctx.tm.width(v) != 32 || ctx.tm.as_const(v).is_some() {
            continue;
        }
        if cv2.as_ref().is_some_and(|c| c[i] != v) {
            continue;
        }
        let ne = ctx.tm.ne(v, zero);
        let f = VFact::NonZero(VRef::C(i));
        if ex.known.contains(&ne) && !vfacts.contains(&f) {
            vfacts.push(f);
            nonzero.insert(v);
        }
    }
    // A register that the source's `bool` is the truth of (see `VFact::Truth`): a byte
    // variable of the source, the register related to nothing else, and the two nonzero
    // together on the path explored (at both arrivals where there are two).  A guess like
    // the rest.
    let mut truth_asks = 0;
    for (i, l) in m_locs.iter().enumerate() {
        if truth_asks >= 8 || !matches!(l.place, Place::Reg(0..=12)) || ctx.tm.as_const(mv1[i]).is_some() {
            continue;
        }
        // (a byte, zero-extended: what the binary loaded the source's `bool` from)
        let high = ctx.tm.extract(mv1[i], 8, 24);
        if ctx.tm.as_const(high) != Some(0) {
            continue;
        }
        for (j, &c) in cv1.iter().enumerate() {
            if truth_asks >= 8 {
                break;
            }
            if ctx.tm.width(c) != 8 || ctx.tm.as_const(c).is_some() || ctx.mentions_uninit(c) {
                continue;
            }
            let truth = |ctx: &mut Ctx, m: T, c: T| {
                let (zm, zc) = (ctx.tm.konst(32, 0), ctx.tm.konst(8, 0));
                (ctx.tm.ne(m, zm), ctx.tm.ne(c, zc))
            };
            let (tm, tc) = truth(ctx, mv1[i], c);
            if ctx.tm.resize(c, 32, false) == mv1[i] {
                continue;
            }
            if tm != tc {
                // (where the path's model, if any, gives the two one truth)
                if let Some(env) = &ex.env
                    && ctx.tm.eval(tm, env, &mut HashMap::new()) != ctx.tm.eval(tc, env, &mut HashMap::new())
                {
                    continue;
                }
                truth_asks += 1;
                if !same_on_path(ctx, ex, tm, tc) {
                    continue;
                }
            }
            if let (Some(c2), Some(m2)) = (&cv2, &mv2) {
                let (tm2, tc2) = truth(ctx, m2[i], c2[j]);
                if !same_on_path(ctx, ex, tm2, tc2) {
                    continue;
                }
            }
            let f = VFact::Truth(VRef::M(i), VRef::C(j));
            if !vfacts.contains(&f) {
                vfacts.push(f);
            }
            break;
        }
    }
    vfacts.extend(guess_tags(ctx, job, ex, &m_locs, &mv1, mv2.as_deref()));
    // An outer loop's loaded pointer can be live at an inner cut
    // without the inner iteration dereferencing it. Guess word alignment
    // for a retained pointer. Every arrival must establish it.
    for (i, l) in m_locs.iter().enumerate() {
        if let Place::Reg(0..=12) = l.place
            && l.cands
                .iter()
                .any(|c| matches!(c, Cand::Val(j, View::Same) if p.is_ptr(exprs[*j].ty)))
        {
            let f = VFact::Low(VRef::M(i), 3, 0);
            if !vfacts.contains(&f) {
                vfacts.push(f);
            }
        }
    }
    for f in guess_aligned(ctx, ex, &m_locs, &mv1, mv2.as_deref()) {
        if !vfacts.contains(&f) {
            vfacts.push(f);
        }
    }
    vfacts.extend(guess_sums(
        ctx,
        job,
        &m_locs,
        (&cv1, cv2.as_deref()),
        (&mv1, mv2.as_deref()),
    ));
    // A machine location that counts down where the source counts up (`m == k - c`, see
    // `counting_down`): the source's count stays at most `k - 1` or `k - 2`.
    for l in &m_locs {
        if l.width() != 32 {
            continue;
        }
        for c in &l.cands {
            for f in counting_down(ctx, c, &cv1) {
                if !vfacts.contains(&f) && vfacts.iter().filter(|f| matches!(f, VFact::AtMost(..))).count() < 6 {
                    vfacts.push(f);
                }
            }
        }
    }
    // A counter the explored path shows going up from a constant that is not negative stays
    // below 2^31 (see `counting_up`).
    if let Some(cv2) = &cv2 {
        // The sampled iteration can reset a run length to zero. Try
        // those after counters we actually saw advance, so they never
        // displace one from the candidate budget.
        let values = cv1.iter().copied().zip(cv2.iter().copied()).enumerate();
        for (j, (a, b)) in values
            .clone()
            .filter(|(_, (a, b))| a != b)
            .chain(values.filter(|(_, (a, b))| a == b))
        {
            if let Some(f) = counting_up(ctx, j, a, b)
                && !vfacts.contains(&f)
                && vfacts.iter().filter(|f| matches!(f, VFact::AtMost(..))).count() < 4
            {
                vfacts.push(f);
            }
        }
    }
    // A shrinking Rust slice may be returned at any iteration.
    // A second scan can start from the slice argument's length
    // minus the bytes already removed. Try the original word as
    // an upper bound. Prove it on every arrival, both to justify
    // indexing and to check the result's byte limit.
    if crate::rust::native_slice_result(p, inner.fid) {
        for (i, &d) in dc.iter().enumerate() {
            if d == Some(-(plan.ratio as i64))
                && let Some(&bound) = job
                    .struct_args
                    .iter()
                    .filter_map(|(_, words)| words.get(1))
                    .find(|&&n| {
                        ctx.tm.width(n) == 32
                            && ctx
                                .tm
                                .const_diff(n, cv1[i])
                                .is_some_and(|delta| delta <= i32::MAX as u64)
                    })
            {
                vfacts.push(VFact::UleInput(VRef::C(i), bound));
            }
        }
    }
    // A reverse scan of a short sequence counts at most one
    // item per iteration. The sum of its remaining length and
    // the count starts at the length and cannot increase. Test
    // the bound as a candidate, including the absence of wrap.
    if guarded {
        for (x, &d) in dc.iter().enumerate() {
            if d != Some(-1) || ctx.tm.as_const(cv1[x]).is_some() {
                continue;
            }
            let max = ctx.tm.ubound(cv1[x], 0);
            if max > u8::MAX as u64 {
                continue;
            }
            for (i, &v) in cv1.iter().enumerate() {
                if matches!(c_locs[i].place, Place::Mem { off: 0, size: 4, .. })
                    && ctx.tm.as_const(v) == Some(0)
                    && matches!(dc[i], Some(0 | 1))
                {
                    vfacts.push(VFact::SumAtMost(VRef::C(i), VRef::C(x), max));
                }
            }
        }
    }
    let c_steps: Vec<bool> = match &cv2 {
        Some(cv2) => (cv1.iter().zip(cv2))
            .map(|(&a, &b)| ctx.tm.width(a) == ctx.tm.width(b) && ctx.tm.const_diff(b, a).is_some_and(|d| d != 0))
            .collect(),
        None => vec![false; cv1.len()],
    };
    // Values of pure calls the source would reuse at both arrivals that a machine location
    // holds at both (see `PureFact`): the same call, made before the loop or again in it.
    let mut pures = Vec::new();
    if let (Some((c2, _)), Some(mv2), None) = (second, &mv2, &job.ct) {
        for (name, args, r) in &c1.pure {
            let Some(r2) = c2.pure.iter().find(|x| x.0 == *name && x.1 == *args).map(|x| x.2) else {
                continue;
            };
            for (i, l) in m_locs.iter().enumerate() {
                if mv1[i] == *r && mv2[i] == r2 && l.width() == ctx.tm.width(*r) && pures.len() < 4 {
                    pures.push(PureFact {
                        name: name.clone(),
                        args: args.clone(),
                        m: i,
                    });
                }
            }
        }
    }
    let world_same = second.is_none_or(|(c2, m2)| {
        same_log(&c1.mem.world, &c2.mem.world)
            && same_log(&m1.mem.world, &m2.mem.world)
            && c1.mem.epoch == c2.mem.epoch
            && m1.mem.epoch == m2.mem.epoch
    });
    // A changing write log can still contain cells set once before the loop. Keep
    // candidates from the writes common to both sides of the sampled arrivals.
    let mut stable_cells = Vec::new();
    if job.ct.is_none() {
        for w in c1.mem.world.iter().rev().take(32) {
            // Zero-initialized counters often survive the sampled path by chance,
            // then change on other paths. Start with values that depend on inputs.
            if w.havoc.is_some() || w.guard.is_some() || w.float || ctx.tm.as_const(w.val).is_some() {
                continue;
            }
            let cell = (w.addr, w.size, w.val);
            if stable_cells.contains(&cell) || !entry_only(ctx, w.addr) || !entry_only(ctx, w.val) {
                continue;
            }
            let wrote = |log: &[Write]| {
                log.iter()
                    .rev()
                    .take(32)
                    .any(|v| v.havoc.is_none() && v.guard.is_none() && (v.addr, v.size, v.val) == cell)
            };
            if wrote(&m1.mem.world) && second.is_none_or(|(c2, m2)| wrote(&c2.mem.world) && wrote(&m2.mem.world)) {
                stable_cells.push(cell);
                if stable_cells.len() == 4 {
                    break;
                }
            }
        }
    }
    let mut outside = Vec::new();
    let mut inherited = Vec::new();
    // An inlined scan can carry p->len or p->parent->len across
    // several other loops. Remember each access along such a path
    // when a machine location may hold its value. Only use the
    // innermost frame here, as prior_accesses and holds_outside do.
    // Both guesses must be checked at every arrival.
    if chains.nested_scans() && frames.len() > 2 && !exposed.is_empty() {
        let mut seen = BTreeSet::new();
        for c in m_locs.iter().flat_map(|l| &l.cands) {
            let &Cand::Val(k, _) = c else { continue };
            if k >= caller_begin {
                continue;
            }
            let mut e = &exprs[k];
            while let EK::Cast(x) = &e.kind {
                e = x;
            }
            let mut path = Vec::new();
            while let EK::Load(x) = &e.kind
                && let EK::Member(v, off) = &x.kind
                && let EK::Deref(a) = &v.kind
                && p.size_of(x.ty).is_some_and(|n| n >= 2)
                && let Type::Record(r) = p.ty(p.unqual(v.ty))
                && !p.records[*r as usize].is_union
                && !p.records[*r as usize].anon.iter().any(|a| a.union)
                && !p.typeless(v.ty)
            {
                path.push((*off, x.as_ref()));
                e = a;
            }
            if let EK::Load(t) = &e.kind
                && let EK::Local(j) = t.kind
                && (j as usize) < p.funcs[inner.fid as usize].nparams
            {
                let mut offsets = Vec::new();
                for (off, x) in path.into_iter().rev() {
                    offsets.push(off);
                    if seen.insert((j, offsets.clone())) {
                        history.push(x.clone());
                        outside.push(x.clone());
                    }
                }
            }
        }
    }
    if family {
        let mut seen = BTreeSet::new();
        for e in exprs.iter() {
            if let EK::Load(x) = &e.kind
                && let EK::Member(v, k) = &x.kind
                && let EK::Deref(a) = &v.kind
                && let EK::Load(t) = &a.kind
                && let EK::Local(j) = t.kind
                && (j as usize) < p.funcs[inner.fid as usize].nparams
                && p.size_of(x.ty).is_some_and(|n| n >= 2)
                && seen.insert((j, *k))
            {
                outside.push(x.as_ref().clone());
            }
        }
        // Keep a checked copy of the enclosing guard while the
        // inner loop runs. An end pointer that uses a nested member
        // also needs evidence of the earlier reads along that path.
        let outer = c_loops(body).into_iter().find(|l| {
            l.inside.contains(&(c_block & BLOCK_MASK))
                && l.cands[0] != (c_block & BLOCK_MASK)
                && l.head != (c_block & BLOCK_MASK)
        });
        let child = outer.is_some();
        if let Some(outer) = outer
            && let Term::Br(e, yes, _) = &body.blocks[outer.head].term
        {
            let mut facts = Vec::new();
            if pure_conditions(p, e, outer.inside.contains(yes), &mut facts) {
                inherited = facts;
            }
        }
        let loops = c_loops(body);
        if child
            || loops
                .iter()
                .any(|l| l.cands[0] == (c_block & BLOCK_MASK) && !l.innermost(&loops))
        {
            for c in m_locs.iter().flat_map(|l| &l.cands) {
                let &Cand::LinE(j, _, Some((Base::Expr(k), false)), _) = c else {
                    continue;
                };
                for n in [j, k] {
                    if n == k && !child {
                        continue;
                    }
                    let mut e = &exprs[n];
                    while let EK::Cast(x) = &e.kind {
                        e = x
                    }
                    let mut path = Vec::new();
                    while let EK::Load(x) = &e.kind
                        && let EK::Member(v, _) = &x.kind
                        && let EK::Deref(a) = &v.kind
                    {
                        path.push(x.as_ref().clone());
                        e = a;
                    }
                    if path.len() > 1 {
                        outside.extend(path.iter().cloned());
                        history.extend(path);
                    }
                }
            }
        }
    }
    let mut cut = Cut {
        outside,
        history,
        id,
        c_block,
        frames: frames.clone(),
        m_pc,
        m_from: Vec::new(),
        lead: plan.lead,
        peeled: plan.lead == 2 && plan.ratio == 1 && !plan.sync && peeled_store(ex, c_block, m_pc),
        ratio: plan.ratio,
        c_locs,
        m_locs,
        c_full,
        exposed,
        dyns,
        pointed: Vec::new(),
        stale: 0,
        stale_mem: Vec::new(),
        not_old: BTreeSet::new(),
        fail_old: BTreeSet::new(),
        pred,
        pred_exprs,
        exprs,
        caller_begin,
        facts: (frames.iter().enumerate())
            .flat_map(|(k, fr)| {
                let body = p.funcs[fr.fid as usize].body.as_ref();
                let facts = body.map(|b| simple_facts(p, fr.fid, b)).unwrap_or_default();
                facts.into_iter().map(move |(e, want)| (e, want, k))
            })
            .collect(),
        fail_facts: BTreeSet::new(),
        vfacts,
        fail_vfacts: BTreeSet::new(),
        inputs: input_facts(ctx, job, ex, c1),
        fail_inputs: BTreeSet::new(),
        pures,
        fail_pures: BTreeSet::new(),
        sync: plan.sync,
        c_steps,
        finish: false,
        retired: false,
        assumed: Vec::new(),
        world_same,
        stable_cells,
        fail_stable_cells: BTreeSet::new(),
        c_world: c1.mem.world.clone(),
        c_epoch: c1.mem.epoch,
        m_world: m1.mem.world.clone(),
        m_epoch: m1.mem.epoch,
        held: Vec::new(),
        fail_c: BTreeSet::new(),
        fail_m: BTreeSet::new(),
        fail_pred: false,
        fail_world: false,
        grew: false,
        ct_c: BTreeSet::new(),
        ct_m: BTreeSet::new(),
        ct_world: false,
        ct_fail_c: BTreeSet::new(),
        ct_fail_m: BTreeSet::new(),
        ct_fail_world: false,
        ct_seen: crate::ct::Secrets::default(),
        ct_start: crate::ct::Secrets::default(),
    };
    cut.facts
        .extend(inherited.into_iter().map(|(e, w)| (e, w, frames.len() - 1)));
    if job.joins && ctx.seg == 0 && cut_chain(c_block) != 0 {
        let mut entries = chains.entry_cuts.borrow_mut();
        if let Some(old) = entries.iter_mut().find(|c| c.c_block == c_block && c.m_pc == m_pc) {
            *old = cut.clone();
        } else if entries.len() < 24 {
            entries.push(cut.clone());
        }
    }
    Some(cut)
}

/// The arrivals of the source at `block` that correspond to the first two arrivals of the
/// machine code at `pc` on the explored path. Match progress through a growing write log or
/// the changing source variables found in registers. This only chooses where to cut. The
/// base case and the step must still establish the relation, including memory contents.
fn align(ctx: &mut Ctx, job: &Job, ex: &Explored, block: usize, pc: u32) -> Option<(usize, usize)> {
    let p = job.prog;
    let f = &p.funcs[job.fid as usize];
    let cs: Vec<&CutSnap> = ex.c.iter().filter(|s| s.block == block).collect();
    let ms: Vec<&MachSnap> = ex.m.iter().filter(|s| s.pc == pc).take(2).collect();
    if ms.len() < 2 || cs.len() < 3 {
        return None;
    }
    // In an unrolled slice loop the binary may keep a pointer instead
    // of the source index. The first arrival follows the peeled stores,
    // the second a full group. Compare logged bytes since a doubleword
    // store can become two word stores. Require a unique match for each
    // arrival. Overwriting old stores can make the log stop growing.
    let bytes = |mem: &Mem| mem.world.iter().map(|w| u64::from(w.size)).sum::<u64>();
    let (first, second) = (bytes(&ms[0].mem), bytes(&ms[1].mem));
    if second > first {
        let progress: Vec<_> = cs.iter().map(|c| bytes(&c.mem)).collect();
        if progress.windows(2).all(|w| w[0] < w[1])
            && let Ok(a) = progress.binary_search(&first)
            && let Ok(b) = progress.binary_search(&second)
            && b > a + 1
        {
            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                eprintln!("align ({block}, {pc:#x}): {a} {b} by stored bytes");
            }
            return Some((a, b));
        }
    }
    let mut places = Vec::new();
    for (i, l) in f.locals.iter().enumerate() {
        let size = p.size_of(l.ty).unwrap_or(0);
        if matches!(size, 1 | 2 | 4) && p.is_scalar(l.ty) {
            let base = ctx.private_base(&format!("&{}.{}#{i}@1", f.name, l.name));
            places.push(Place::Mem {
                base,
                off: 0,
                size: size as u8,
            });
        }
    }
    // Values of the variables at each arrival, seen as 32-bit values both ways.
    let vals: Vec<Vec<[T; 2]>> = cs
        .iter()
        .map(|c| {
            places
                .iter()
                .map(|&pl| {
                    let v = c_read(ctx, job, &c.mem, pl);
                    let w = ctx.tm.width(v);
                    if w == 32 {
                        [v, v]
                    } else {
                        [ctx.tm.resize(v, 32, false), ctx.tm.resize(v, 32, true)]
                    }
                })
                .collect()
        })
        .collect();
    let variant: Vec<usize> = (0..places.len())
        .filter(|&k| vals.iter().any(|v| v[k][0] != vals[0][k][0]))
        .collect();
    // The registers holding each variable at the machine's first arrival must hold it at the
    // second too.
    let regs_of = |m: &MachSnap, a: usize, k: usize| -> Vec<usize> {
        (0..13).filter(|&r| vals[a][k].contains(&m.regs[r])).collect()
    };
    let pick = |scores: Vec<usize>| -> Option<usize> {
        let top = *scores.iter().max()?;
        let hits: Vec<usize> = (0..scores.len()).filter(|&a| scores[a] == top).collect();
        (top > 0 && hits.len() == 1).then(|| hits[0])
    };
    // As many writes to memory outside the frame so far, on both sides.
    let writes = |m: &MachSnap, a: usize| usize::from(m.mem.world.len() == cs[a].mem.world.len());
    let a1 = pick(
        (0..cs.len())
            .map(|a| variant.iter().filter(|&&k| !regs_of(ms[0], a, k).is_empty()).count() + writes(ms[0], a))
            .collect(),
    )?;
    let held: Vec<(usize, Vec<usize>)> = variant.iter().map(|&k| (k, regs_of(ms[0], a1, k))).collect();
    let a2 = pick(
        (0..cs.len())
            .map(|a| {
                held.iter()
                    .filter(|(k, rs)| rs.iter().any(|&r| vals[a][*k].contains(&ms[1].regs[r])))
                    .count()
                    + writes(ms[1], a)
            })
            .collect(),
    )?;
    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
        eprintln!("align ({block}, {pc:#x}): {a1} {a2}");
    }
    Some((a1, a2))
}

/// The condition a fact states about the given values of the locations.
fn vfact_cond(ctx: &mut Ctx, f: VFact, cvals: &[T], mvals: &[T]) -> T {
    let val = |r: VRef| match r {
        VRef::C(i) => cvals[i],
        VRef::M(i) => mvals[i],
    };
    match f {
        VFact::Ult(a, b) => ctx.tm.ult(val(a), val(b)),
        VFact::Ule(a, b) => ctx.tm.ule(val(a), val(b)),
        VFact::Low(a, mask, c) => {
            let m = ctx.tm.konst(32, mask);
            let x = ctx.tm.and(val(a), m);
            let k = ctx.tm.konst(32, c);
            ctx.tm.eq(x, k)
        }
        VFact::Gap(a, b, d) => {
            let x = ctx.tm.sub(val(b), val(a));
            let k = ctx.tm.konst(32, d);
            ctx.tm.ule(k, x)
        }
        VFact::AtMost(a, k) => {
            let k = ctx.tm.konst(32, k);
            ctx.tm.ule(val(a), k)
        }
        VFact::UleInput(a, bound) => ctx.tm.ule(val(a), bound),
        VFact::SumAtMost(a, b, k) => {
            let a = ctx.tm.zext(val(a), 33);
            let b = ctx.tm.zext(val(b), 33);
            let total = ctx.tm.add(a, b);
            let k = ctx.tm.konst(33, k);
            ctx.tm.ule(total, k)
        }
        VFact::Within(a, start, len) => {
            let start = ctx.tm.konst(32, u64::from(start));
            let len = ctx.tm.konst(32, u64::from(len));
            let offset = ctx.tm.sub(val(a), start);
            ctx.tm.ult(offset, len)
        }
        VFact::NonZero(a) => {
            let zero = ctx.tm.konst(32, 0);
            ctx.tm.ne(val(a), zero)
        }
        VFact::DiffLow(a, b, mask, c) => {
            let d = ctx.tm.sub(val(b), val(a));
            let m = ctx.tm.konst(32, mask);
            let x = ctx.tm.and(d, m);
            let k = ctx.tm.konst(32, c);
            ctx.tm.eq(x, k)
        }
        VFact::Sum(a, b, c) => {
            let (a, b, c) = (val(a), val(b), val(c));
            if ctx.tm.width(a) != 32 || ctx.tm.width(b) != 32 || ctx.tm.width(c) != 32 {
                return ctx.tm.fals();
            }
            let s = ctx.tm.add(a, b);
            ctx.tm.eq(s, c)
        }
        VFact::Swap(a, b, x, y) => {
            let (a, b) = (val(a), val(b));
            if ctx.tm.width(a) != ctx.tm.width(x)
                || ctx.tm.width(b) != ctx.tm.width(y)
                || ctx.tm.width(x) != ctx.tm.width(y)
            {
                return ctx.tm.fals();
            }
            let (ax, by) = (ctx.tm.eq(a, x), ctx.tm.eq(b, y));
            let same = ctx.tm.and(ax, by);
            let (ay, bx) = (ctx.tm.eq(a, y), ctx.tm.eq(b, x));
            let swapped = ctx.tm.and(ay, bx);
            ctx.tm.or(same, swapped)
        }
        VFact::Truth(a, b) => {
            let (a, b) = (val(a), val(b));
            let za = ctx.tm.konst(ctx.tm.width(a), 0);
            let zb = ctx.tm.konst(ctx.tm.width(b), 0);
            let (na, nb) = (ctx.tm.ne(a, za), ctx.tm.ne(b, zb));
            ctx.tm.eq(na, nb)
        }
        VFact::Either(a, x, y) => {
            let a = val(a);
            if ctx.tm.width(a) != ctx.tm.width(x) || ctx.tm.width(a) != ctx.tm.width(y) {
                return ctx.tm.fals();
            }
            let (ax, ay) = (ctx.tm.eq(a, x), ctx.tm.eq(a, y));
            ctx.tm.or(ax, ay)
        }
        VFact::EitherIf(a, x, y, c) => {
            let a = val(a);
            if ctx.tm.width(a) != ctx.tm.width(x) || ctx.tm.width(a) != ctx.tm.width(y) || ctx.tm.width(c) != 1 {
                return ctx.tm.fals();
            }
            let (ax, ay) = (ctx.tm.eq(a, x), ctx.tm.eq(a, y));
            ctx.tm.ite(c, ax, ay)
        }
    }
}

/// Facts about the values of 32-bit locations that hold at both arrivals of the explored path
/// (`env` is a model of it): orders between a location that changes and one that does not, and
/// the low bits of a location that changes by a multiple of a power of two (alone, or its
/// distance to one that does not change).
#[allow(clippy::too_many_arguments)]
/// Most conditions on the inputs a cut point carries (see `input_facts`).
const INPUT_FACTS: usize = 16;

/// Conditions on the function's inputs alone that held on the explored path when the source
/// first arrived (branch conditions, and the assumptions its operations made, such as that a
/// pointer it stored through is apart from an object it read, or from the constants): guesses
/// at facts of every arrival.
///
/// A condition qualifies when it is built from the registers the function was entered with
/// and from loads of world memory as it was at entry (snapshot 0) at fixed addresses, and from
/// nothing else: no unknown of a call, of a step, or of private memory.  Such a condition means the same thing
/// at every point of every execution, since nothing the function does changes its inputs.
///
/// Sound as every fact of the relation: each is proved at every arrival of the base case
/// (`arrive`; one that some arrival does not show is dropped, and the round repeated), so
/// it holds at the first arrival of every execution (or the arrival's behaviour is undefined,
/// for an assumption the source's operations make).  The step assumes it of its start state
/// (`start_state`), and since it only speaks of the inputs it still holds, unchanged, at the
/// step's arrival (where `arrive` finds it among what the path assumed).  Without such facts a
/// step forgets what the code before the loop told about its inputs: the store before a loop
/// through a pointer the source then had to keep apart from what the loop reads is, in the
/// step, a store that may have landed anywhere, and every read of the loop is a choice.  A
/// condition of the compilers' model of the language (`Ctx::model`) stays one in the step, so
/// that a proof that needs it says so.
/// The addresses of the loads of memory in `t`.
fn load_addrs(ctx: &Ctx, t: T) -> HashSet<T> {
    let mut out = HashSet::new();
    let mut seen: HashSet<T> = HashSet::new();
    let mut stack = vec![t];
    while let Some(x) = stack.pop() {
        if !seen.insert(x) {
            continue;
        }
        if let Node::Load(_, a) = ctx.tm.node(x) {
            out.insert(*a);
        }
        crate::bv::Prover::push_children(ctx.tm.node(x), &mut stack);
    }
    out
}

/// Is there a load of memory in `t`?
fn has_load(ctx: &Ctx, t: T) -> bool {
    let mut seen: HashSet<T> = HashSet::new();
    let mut stack = vec![t];
    while let Some(x) = stack.pop() {
        if !seen.insert(x) {
            continue;
        }
        if matches!(ctx.tm.node(x), Node::Load(..)) {
            return true;
        }
        crate::bv::Prover::push_children(ctx.tm.node(x), &mut stack);
    }
    false
}

/// The two operands of an unsigned comparison, ordered as seen on
/// two paths. A slice helper can clear the high bit of a byte length
/// before counting chunks. Try the full operand even then. Every
/// arrival must still prove equality, including the cleared bits.
fn compared_inputs(ctx: &Ctx, condition: T, first: T, second: T) -> Option<(T, T)> {
    let cmp = match *ctx.tm.node(condition) {
        Node::Not(t) => t,
        _ => condition,
    };
    let Node::Ult(x, y) = *ctx.tm.node(cmp) else {
        return None;
    };
    if ctx.tm.width(first) != ctx.tm.width(x) || ctx.tm.width(second) != ctx.tm.width(y) {
        return None;
    }
    let origin = |value| match *ctx.tm.node(value) {
        Node::ZExt(low) => match *ctx.tm.node(low) {
            Node::Extract(base, shift) => (base, shift),
            _ => (value, 0),
        },
        _ => (value, 0),
    };
    [(x, y), (y, x)]
        .into_iter()
        .find(|&(a, b)| origin(first) == origin(a) && origin(second) == origin(b))
}

/// Whether an input fact mentions a call result, or None if it depends on
/// anything other than the inputs and call results. Classify it in the same
/// walk that checks its leaves: a shared term may have exponentially many
/// paths to it (#299).
fn input_fact_returns(ctx: &Ctx, entry: &HashSet<T>, fact: T) -> Option<bool> {
    let mut seen = HashSet::new();
    let mut stack = vec![fact];
    let mut returned = false;
    while let Some(x) = stack.pop() {
        if !seen.insert(x) {
            continue;
        }
        let node = ctx.tm.node(x);
        match node {
            // A result of a call in the segment the relation was guessed
            // from is an unknown the relation may mention (see `Lazy`).
            Node::Sym(id) if !entry.contains(&x) => {
                if !ctx.tm.sym_name(*id).starts_with("ret") {
                    return None;
                }
                returned = true;
            }
            // A load through a pointer loaded in turn may be a step of a
            // walk down a list. A flag at an address computed from entry
            // registers alone can be an input.
            Node::Load(m, a) if *m != 0 || (ctx.tm.as_const(*a).is_none() && has_load(ctx, *a)) => {
                return None;
            }
            _ => {}
        }
        crate::bv::Prover::push_children(node, &mut stack);
    }
    Some(returned)
}

fn input_facts(ctx: &Ctx, job: &Job, ex: &Explored, at: &CutSnap) -> Vec<(T, bool)> {
    let mut entry: HashSet<T> = job.regs.iter().chain(job.fregs.iter()).copied().collect();
    entry.extend(job.args.iter().copied());
    entry.extend(job.stack_args.iter().map(|a| a.1));
    entry.insert(job.lr0);
    // (what the path knew when the source arrived, not what it learnt later on)
    let (pcs, ubs) = at.known;
    let ub = ex.pc_len..ex.known.len();
    let arrived = (ex.known.iter().take(pcs.min(ex.pc_len))).chain(ex.known[ub].iter().take(ubs));
    let mut out: Vec<(T, bool)> = Vec::new();
    // (Those about the values calls returned have a quota of their own: a `_Bool` is 0 or 1.)
    let (mut plain, mut rets) = (0, 0);
    for &f in arrived {
        if ctx.tm.width(f) != 1 || ctx.tm.as_const(f).is_some() || out.iter().any(|o| o.0 == f) {
            continue;
        }
        let Some(returned) = input_fact_returns(ctx, &entry, f) else {
            continue;
        };
        let quota = if returned { &mut rets } else { &mut plain };
        if *quota >= INPUT_FACTS {
            continue;
        }
        *quota += 1;
        out.push((f, ex.model.contains(&f)));
    }
    out
}

/// The entry value of a callee-saved register or the return address.
fn saved_register(job: &Job, value: T) -> bool {
    job.regs[4..=11].contains(&value) || job.regs[14] == value
}

fn guess_vfacts(
    ctx: &mut Ctx,
    job: &Job,
    c_locs: &[Loc],
    m_locs: &[Loc],
    (cv1, cv2): (&[T], &[T]),
    (mv1, mv2): (&[T], &[T]),
    env: &crate::term::Env,
) -> Vec<VFact> {
    let mut out = Vec::new();
    for side in 0..2 {
        type Side<'x> = (&'x [Loc], &'x [T], &'x [T], fn(usize) -> VRef);
        let (locs, v1, v2, mk): Side = if side == 0 {
            (c_locs, cv1, cv2, VRef::C)
        } else {
            (m_locs, mv1, mv2, VRef::M)
        };
        let idx: Vec<usize> = (0..locs.len())
            .filter(|&i| ctx.tm.width(v1[i]) == 32 && ctx.tm.width(v2[i]) == 32)
            .filter(|&i| match locs[i].place {
                // Registers that keep the caller's value say nothing about the loop.
                Place::Reg(r) => !(v1[i] == job.regs[r as usize] && v2[i] == v1[i]) && r != 13 && r != 14,
                // The prologue saves those values on the stack too.
                // A steady save slot would consume guesses comparing
                // every induction variable with an unrelated input.
                Place::Mem { .. } => side == 0 || v1[i] != v2[i] || !saved_register(job, v1[i]),
                // Floating-point values are not counters.
                Place::FReg(_) => false,
            })
            .collect();
        let mut memo = HashMap::new();
        let ev = |ctx: &mut Ctx, t: T, memo: &mut HashMap<T, u64>| ctx.tm.eval(t, env, memo) & 0xffff_ffff;
        let vals: Vec<(u64, u64)> = idx
            .iter()
            .map(|&i| (ev(ctx, v1[i], &mut memo), ev(ctx, v2[i], &mut memo)))
            .collect();
        for (a, &x) in idx.iter().enumerate() {
            if v1[x] == v2[x] {
                continue;
            }
            let Some(d) = ctx.tm.const_diff(v2[x], v1[x]) else {
                continue;
            };
            let d = d & 0xffff_ffff;
            if d == 0 {
                continue;
            }
            let mask = (1u64 << d.trailing_zeros().min(16)) - 1;
            let (x1, x2) = vals[a];
            if mask != 0 && x1 & mask == x2 & mask {
                out.push(VFact::Low(mk(x), mask, x1 & mask));
            }
            for (b, &y) in idx.iter().enumerate() {
                if v1[y] != v2[y] {
                    continue;
                }
                let (y1, y2) = vals[b];
                if mask != 0 && y1.wrapping_sub(x1) & mask == y2.wrapping_sub(x2) & mask {
                    let c = y1.wrapping_sub(x1) & mask;
                    out.push(VFact::DiffLow(mk(x), mk(y), mask, c));
                }
                let step = d.min(d.wrapping_neg() & 0xffff_ffff);
                if x1 < y1 && x2 < y2 && y1 - x1 >= step && y2 - x2 >= step {
                    out.push(VFact::Gap(mk(x), mk(y), step));
                }
                if y1 < x1 && y2 < x2 && x1 - y1 >= step && x2 - y2 >= step {
                    out.push(VFact::Gap(mk(y), mk(x), step));
                }
                if x1 < y1 && x2 < y2 {
                    out.push(VFact::Ult(mk(x), mk(y)));
                }
                if x1 <= y1 && x2 <= y2 {
                    out.push(VFact::Ule(mk(x), mk(y)));
                }
                if y1 < x1 && y2 < x2 {
                    out.push(VFact::Ult(mk(y), mk(x)));
                }
                if y1 <= x1 && y2 <= x2 {
                    out.push(VFact::Ule(mk(y), mk(x)));
                }
            }
        }
    }
    out.truncate(64);
    out
}

/// The low bits of registers whose low two or three bits are the same constant at every
/// arrival of the explored path (a pointer the code tested to be aligned, a tagged value
/// whose tag it tested): a rotated loop tests them before its head where the source tests
/// them after its own (`for (;;) { if (!is_obj(o)) return; ...; o = next; }`), so the step
/// needs to know them at its start.  Like every fact, a guess the base case and the step
/// check (see `VFact`).  `mv2` is the second arrival, if the path made one.
fn guess_tags(ctx: &mut Ctx, job: &Job, ex: &Explored, m_locs: &[Loc], mv1: &[T], mv2: Option<&[T]>) -> Vec<VFact> {
    let mut out = Vec::new();
    if ctx.check_deadline().is_err() {
        return out;
    }
    // (from the branches the path took, not from what the source's operations assume:
    // every pointer the source reads through is aligned, and a fact for each would cost
    // every step without telling it anything)
    let pc = &ex.known[..ex.pc_len];
    let tested = low_bits_tested(ctx, pc);
    let regs: Vec<(usize, Vec<T>)> = (m_locs.iter().enumerate())
        .filter_map(|(i, l)| {
            let Place::Reg(r @ 0..=12) = l.place else { return None };
            let vals: Vec<T> = std::iter::once(mv1[i]).chain(mv2.map(|v| v[i])).collect();
            // (registers that keep a value from one arrival to the next, a callee-saved one
            // the caller's, have it as an invariant)
            let keep = mv2.is_some_and(|v| v[i] == mv1[i]) || (mv1[i] == job.regs[r as usize] && (4..=11).contains(&r));
            let tagged = vals
                .iter()
                .all(|&v| ctx.tm.as_const(v).is_none() && tested.contains(&v));
            (tagged && !keep).then_some((i, vals))
        })
        .take(4)
        .collect();
    if regs.is_empty() {
        return out;
    }
    let masks = tag_masks(job.prog, job.fid);
    let Some(widest) = masks.iter().copied().max() else {
        return out;
    };
    // One state of the path says what the tag would be; the prover says whether the path
    // allows no other.
    let never = ctx.tm.fals();
    let model = match ex.env.as_deref() {
        Some(env) => env.clone(),
        None => match ctx.prove_in("guess_tags", pc, never) {
            crate::bv::Verdict::Refuted(env) => *env,
            _ => return out,
        },
    };
    let mut memo = HashMap::new();
    for (i, vals) in regs {
        let tags: Vec<u64> = vals
            .iter()
            .map(|&v| ctx.tm.eval(v, &model, &mut memo) & widest)
            .collect();
        let mut found = None;
        // (narrowest first: a value whose lowest bit is not fixed has no tag)
        for mask in [1u64, 3, 7] {
            if !masks.iter().any(|&m| m & mask == mask) {
                continue;
            }
            let c = tags[0] & mask;
            if tags.iter().any(|t| t & mask != c) {
                break;
            }
            let holds = vals.iter().all(|&v| {
                let m = ctx.tm.konst(32, mask);
                let x = ctx.tm.and(v, m);
                let k = ctx.tm.konst(32, c);
                let e = ctx.tm.eq(x, k);
                ctx.check_deadline().is_ok()
                    && matches!(ctx.prover.prove(&mut ctx.tm, pc, e), crate::bv::Verdict::Proved)
            });
            if !holds {
                break;
            }
            found = Some((mask, c));
        }
        if let Some((mask, c)) = found {
            out.push(VFact::Low(VRef::M(i), mask, c));
        }
    }
    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
        eprintln!("tags: {out:?}");
    }
    out
}

/// A conditional load and a plain one of the same width and offset.
/// Only used to choose which equalities to try on a sampled path.
fn conditional_load(ctx: &Ctx, m: T, c: T) -> bool {
    let (m, c) = match (ctx.tm.node(m), ctx.tm.node(c)) {
        (Node::ZExt(x), Node::ZExt(y)) | (Node::SExt(x), Node::SExt(y)) => (*x, *y),
        _ => (m, c),
    };
    if let Node::Ite(_, _, raw) = ctx.tm.node(m)
        && let (Node::Load(_, a), Node::Load(_, b)) = (ctx.tm.node(*raw), ctx.tm.node(c))
    {
        return ctx.tm.width(*raw) == ctx.tm.width(c) && ctx.tm.linear(*a).1 == ctx.tm.linear(*b).1;
    }
    false
}

/// The low bits of registers that hold, at every arrival of the explored path, an address
/// the source's accesses promise to be aligned: the source's conditions of definedness on
/// the path (`Explored::known` past the path condition, not those of the compilers' model)
/// say that the low one to three bits of the value are zero.  A binary's word or halfword
/// access through the register may fault where it is not aligned (`Machine::align_fault`),
/// and in a step that starts from the loop head the source has not yet made the access
/// that promises it (the binary's loop may do several of the source's iterations at once,
/// or the source make its access later in the iteration).  Like every fact, a guess the
/// base case and the step check (see `VFact`).
fn guess_aligned(ctx: &mut Ctx, ex: &Explored, m_locs: &[Loc], mv1: &[T], mv2: Option<&[T]>) -> Vec<VFact> {
    let mut out = Vec::new();
    // The values whose low field the source's assumptions hold to be zero, with its width.
    let mut zero: HashMap<T, u8> = HashMap::new();
    for &u in &ex.known[ex.pc_len..] {
        if ex.model.contains(&u) {
            continue;
        }
        let Node::Eq(a, b) = *ctx.tm.node(u) else { continue };
        let (f, k) = if ctx.tm.as_const(b) == Some(0) { (a, b) } else { (b, a) };
        if ctx.tm.as_const(k) != Some(0) {
            continue;
        }
        if let Node::Extract(x, 0) = *ctx.tm.node(f) {
            let w = ctx.tm.width(f);
            if w <= 3 && ctx.tm.width(x) == 32 {
                let e = zero.entry(x).or_insert(0);
                *e = (*e).max(w);
            }
        }
    }
    if zero.is_empty() {
        return out;
    }
    for (i, l) in m_locs.iter().enumerate() {
        if out.len() >= 4 {
            break;
        }
        let Place::Reg(0..=12) = l.place else { continue };
        let vals: Vec<T> = std::iter::once(mv1[i]).chain(mv2.map(|v| v[i])).collect();
        if vals
            .iter()
            .any(|&v| ctx.tm.as_const(v).is_some() || ctx.tm.width(v) != 32)
        {
            continue;
        }
        // (The value itself, or the base of a constant offset from one: `p + 8` where the
        // source read `p->a`; the low bits of the sum are those of the constant.)
        let bits = vals
            .iter()
            .map(|&v| {
                let (ts, c) = ctx.tm.linear(v);
                match ts.as_slice() {
                    [(x, 1)] => zero.get(x).copied().unwrap_or(0).min(c.trailing_zeros().min(3) as u8),
                    _ => zero.get(&v).copied().unwrap_or(0),
                }
            })
            .min()
            .unwrap_or(0);
        if bits > 0 {
            out.push(VFact::Low(VRef::M(i), (1u64 << bits) - 1, 0));
        }
    }
    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
        eprintln!("aligned: {out:?}");
    }
    out
}

/// Most `VFact::Either` guesses a cut point makes.
const EITHER_MAX: usize = 4;

/// Most `VFact::Sum` guesses a cut point starts with.
const SUMS: usize = 4;

/// Pairs of 32-bit machine locations whose values add up, as terms, to the value of a source
/// location at the explored path's arrivals (see `VFact::Sum`).  Only a guess, which the base
/// case and the step check like every fact; kept few, as each is a question at every arrival.
fn guess_sums(
    ctx: &mut Ctx,
    job: &Job,
    m_locs: &[Loc],
    (cv1, cv2): (&[T], Option<&[T]>),
    (mv1, mv2): (&[T], Option<&[T]>),
) -> Vec<VFact> {
    let mut out = guess_walks(ctx, job, m_locs, (cv1, cv2), (mv1, mv2));
    // (sums that are a source value which is not a constant, and where each location holds
    // what it held at both arrivals if the path made two: a split total does not move)
    let mut target: HashMap<T, usize> = HashMap::new();
    for (j, &v) in cv1.iter().enumerate() {
        if ctx.tm.width(v) == 32 && ctx.tm.as_const(v).is_none() && cv2.is_none_or(|c| c[j] == v) {
            target.entry(v).or_insert(j);
        }
    }
    if target.is_empty() {
        return out;
    }
    let idx: Vec<usize> = (0..m_locs.len())
        .filter(|&i| {
            let v = mv1[i];
            ctx.tm.width(v) == 32
                && ctx.tm.as_const(v).is_none()
                && mv2.is_none_or(|m| m[i] == v)
                && match m_locs[i].place {
                    Place::Mem { size: 4, .. } => true,
                    // (registers that keep the caller's value say nothing about the loop)
                    Place::Reg(r @ 0..=12) => v != job.regs[r as usize],
                    _ => false,
                }
        })
        .take(32)
        .collect();
    for (n, &a) in idx.iter().enumerate() {
        for &b in &idx[n + 1..] {
            let (x, y) = (mv1[a], mv1[b]);
            let s = ctx.tm.add(x, y);
            if s == x || s == y || ctx.tm.as_const(s).is_some() {
                continue;
            }
            if let Some(&j) = target.get(&s)
                && cv1[j] != x
                && cv1[j] != y
            {
                out.push(VFact::Sum(VRef::M(a), VRef::M(b), VRef::C(j)));
                if out.len() >= SUMS {
                    return out;
                }
            }
        }
    }
    out
}

/// `VFact::AtMost(C(j), 2^31 - 1)` where source location `j` holds a constant that is not
/// negative at one arrival and that constant plus a small step at the next: a counter going up
/// from 0. Also try a pair of zeros. A run length that resets to zero on one path
/// can advance on others, where the compiler folds tests assuming the increment
/// cannot wrap. An `int i` that the source compares, signed, with a bound that is not negative
/// (`i < scope->id_info_len`, a `uint16_t` promoted to `int`) is compared unsigned by the
/// binary; without the bound the step starts from negative counters, which the source's test
/// keeps in the loop and the binary's takes out.  Only a guess, which the base case and the
/// step check like every fact (a counter that does go past 2^31 - 1 refutes it).
fn counting_up(ctx: &mut Ctx, j: usize, a: T, b: T) -> Option<VFact> {
    let k = ctx.tm.as_const(a)?;
    let d = ctx.tm.const_diff(b, a)?;
    let advances = k <= 0x7fff_ffff && (1..=16).contains(&d);
    (ctx.tm.width(a) == 32 && ctx.tm.width(b) == 32 && (advances || (k == 0 && d == 0)))
        .then_some(VFact::AtMost(VRef::C(j), 0x7fff_ffff))
}

/// `VFact::AtMost(C(j), k - 1)` and `AtMost(C(j), k - 2)` where candidate `c` of a 32-bit
/// machine location is `k - (source location j)`: the binary counts down to zero where the
/// source counts up to a bound (`if (++count > 200000) return HAL_TIMEOUT;` in the STM32
/// HAL's `USB_FlushRxFifo`, kept as `subs r1, #1; beq` from 200001).  The binary's count does
/// not wrap round, and is still at least 1 (2 where it is decremented before it is tested
/// at the loop head) wherever the source has not yet left the loop; without the bound, the
/// step starts from source counts past the bound, where the binary leaves the loop one round
/// early.  Only guesses, which the base case and the step check like every fact (a bound
/// too tight is refuted, and the round proves nothing).
fn counting_down(ctx: &Ctx, c: &Cand, cv1: &[T]) -> Vec<VFact> {
    let Cand::Lin(j, View::Same, a, b) = *c else {
        return Vec::new();
    };
    let Some(k) = ctx.tm.as_const(b) else {
        return Vec::new();
    };
    if a as u32 != u32::MAX || cv1.get(j).is_none_or(|&v| ctx.tm.width(v) != 32) || !(3..=0xffff_ffff).contains(&k) {
        return Vec::new();
    }
    vec![VFact::AtMost(VRef::C(j), k - 1), VFact::AtMost(VRef::C(j), k - 2)]
}

/// Pairs of 32-bit machine locations, a base that keeps its value and a counter that moves,
/// whose sum is a source pointer that moves with the counter at both of the explored path's
/// arrivals: the binary walks `base[i]` (`ldrb r0, [r6, r4]`) where the source walks `*s`
/// (see `VFact::Sum`).  The counter usually starts at 0, so at the first arrival the base is
/// the pointer and the counter a constant; where the loop is entered by several paths with
/// the pointer advanced on some (`if (skip) s++;`), no linear function of the pointer alone
/// gives the counter, nor the base.  Only a guess, which the base case and the step check
/// like every fact.
fn guess_walks(
    ctx: &mut Ctx,
    job: &Job,
    m_locs: &[Loc],
    (cv1, cv2): (&[T], Option<&[T]>),
    (mv1, mv2): (&[T], Option<&[T]>),
) -> Vec<VFact> {
    let mut out = Vec::new();
    let (Some(cv2), Some(mv2)) = (cv2, mv2) else {
        return out;
    };
    let ok = |i: usize, v: T| match m_locs[i].place {
        Place::Mem { size: 4, .. } => true,
        Place::Reg(r @ 0..=12) => v != job.regs[r as usize],
        _ => false,
    };
    let idx: Vec<usize> = (0..m_locs.len())
        .filter(|&i| ctx.tm.width(mv1[i]) == 32 && ctx.tm.width(mv2[i]) == 32 && ok(i, mv1[i]))
        .take(32)
        .collect();
    for (j, (&c1, &c2)) in cv1.iter().zip(cv2).enumerate() {
        if ctx.tm.width(c1) != 32 || ctx.tm.as_const(c1).is_some() || c1 == c2 {
            continue;
        }
        for &a in &idx {
            // (the base: not a constant, the same at both arrivals)
            if mv1[a] != mv2[a] || ctx.tm.as_const(mv1[a]).is_some() {
                continue;
            }
            for &b in &idx {
                if b == a || mv1[b] == mv2[b] {
                    continue;
                }
                let s1 = ctx.tm.add(mv1[a], mv1[b]);
                let s2 = ctx.tm.add(mv2[a], mv2[b]);
                // (at the second arrival the counter is not 0, so the sum says something the
                // base alone does not)
                if s1 != c1 || s2 != c2 || s2 == mv2[a] {
                    continue;
                }
                out.push(VFact::Sum(VRef::M(a), VRef::M(b), VRef::C(j)));
                if out.len() >= 2 {
                    return out;
                }
            }
        }
    }
    out
}

/// The values whose lowest one to three bits the path condition looks at on their own (a
/// test of a tag or of an alignment: `x & 3`, `x << 30`, bits 1..0 of `x`).  No other value
/// can have its low bits fixed by the branches taken, short of arithmetic among several.
fn low_bits_tested(ctx: &Ctx, pc: &[T]) -> HashSet<T> {
    let mut out = HashSet::new();
    let mut seen = HashSet::new();
    let mut stack: Vec<T> = pc.to_vec();
    while let Some(x) = stack.pop() {
        if !seen.insert(x) || seen.len() > 20_000 {
            continue;
        }
        let node = ctx.tm.node(x);
        match node {
            Node::Extract(t, 0) if ctx.tm.width(x) <= 3 => {
                out.insert(*t);
            }
            Node::And(a, b) => {
                for (t, k) in [(a, b), (b, a)] {
                    if ctx.tm.as_const(*k).is_some_and(|m| (1..=7).contains(&m)) {
                        out.insert(*t);
                    }
                }
            }
            Node::Shl(t, k) if ctx.tm.as_const(*k).is_some_and(|k| k + 3 >= ctx.tm.width(x) as u64) => {
                out.insert(*t);
            }
            Node::Sum(terms, _) => {
                for &(t, c) in terms.iter() {
                    if c.trailing_zeros() + 3 >= ctx.tm.width(x) as u32 {
                        out.insert(t);
                    }
                }
            }
            _ => {}
        }
        crate::bv::Prover::push_children(node, &mut stack);
    }
    out
}

/// The masks of the low bits (1, 3 or 7) the function, or a function it calls or one those
/// call, tests a value against: the tags it may know of a value at a loop head.
fn tag_masks(p: &Program, fid: u32) -> Vec<u64> {
    fn walk(e: &Expr, out: &mut Vec<u64>) {
        if let EK::Bin(BinOp::And, a, b) = &e.kind {
            for mut x in [&**a, &**b] {
                while let EK::Cast(y) = &x.kind {
                    x = y;
                }
                if let EK::Const(m @ (1 | 3 | 7)) = x.kind
                    && !out.contains(&m)
                {
                    out.push(m);
                }
            }
        }
        for c in e.children() {
            walk(c, out);
        }
    }
    let mut out = Vec::new();
    let mut seen = vec![fid];
    let mut todo = vec![(fid, 0)];
    while let Some((f, depth)) = todo.pop() {
        let Some(body) = p.funcs[f as usize].body.as_ref() else {
            continue;
        };
        for b in &body.blocks {
            for op in &b.ops {
                match &op.kind {
                    crate::c::ast::OpKind::Eval(e) => walk(e, &mut out),
                    crate::c::ast::OpKind::Init { items, .. } => items.iter().for_each(|i| walk(&i.1, &mut out)),
                }
            }
            if let Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) = &b.term {
                walk(e, &mut out);
            }
        }
        if depth < 2 {
            for g in super::direct_callees(p, f) {
                if !seen.contains(&g) && seen.len() < 64 {
                    seen.push(g);
                    todo.push((g, depth + 1));
                }
            }
        }
    }
    out
}

/// Are the two values equal on the explored path?  Only a hint for choosing candidates.
/// Do `a` and `b` have different values in the model of the path explored (when it has one)?
/// A cheap test before `same_on_path`'s question.
fn differ_in_model(ctx: &mut Ctx, ex: &Explored, a: T, b: T) -> bool {
    ex.env.as_ref().is_some_and(|env| {
        let mut memo = HashMap::new();
        let va = ctx.tm.eval(a, env, &mut memo);
        va != ctx.tm.eval(b, env, &mut memo)
    })
}

fn same_on_path(ctx: &mut Ctx, ex: &Explored, a: T, b: T) -> bool {
    if a == b {
        return true;
    }
    if ctx.tm.width(a) != ctx.tm.width(b) || ctx.check_deadline().is_err() {
        return false;
    }
    if let Some(&r) = ex.asked.borrow().get(&(a, b)) {
        return r;
    }
    let e = ctx.tm.eq(a, b);
    // The question with what the path's facts say outright of one-bit terms put in (a sign
    // the path decided makes `(x ^ s) - s` the `-x` the other side has, and the two
    // quotients of it one term).  Sound: each replaced term has its constant's value
    // wherever the facts hold, and the question is asked under them.
    let mut bits: crate::fxhash::FxHashMap<T, T> = Default::default();
    for &h in &ex.known {
        if ctx.tm.width(h) != 1 || ctx.tm.as_const(h).is_some() {
            continue;
        }
        let (t, v) = match *ctx.tm.node(h) {
            crate::term::Node::Not(t) => (t, 0),
            _ => (h, 1),
        };
        let k = ctx.tm.konst(1, v);
        bits.insert(t, k);
    }
    let e = if bits.is_empty() {
        e
    } else {
        ctx.tm.subst_with(e, &bits, &mut crate::fxhash::FxHashMap::default())
    };
    let r = ctx.tm.is_true(e) || matches!(ctx.prove_in("same_on_path", &ex.known, e), crate::bv::Verdict::Proved);
    ex.asked.borrow_mut().insert((a, b), r);
    r
}

/// The values, in the state `mem` of the source, of the expressions the facts in force refer to.
fn expr_values(ctx: &mut Ctx, job: &Job, cut: &Cut, mem: &Mem) -> Vec<Option<T>> {
    let mut used = vec![false; cut.exprs.len()];
    for l in &cut.m_locs {
        for cand in &l.cands {
            if let Cand::Val(k, _) | Cand::Lin2(_, _, _, Base::Expr(k), _) = cand {
                used[*k] = true;
            }
            if let Cand::LinE(k, _, base, _) = cand {
                used[*k] = true;
                if let Some((Base::Expr(b), _)) = base {
                    used[*b] = true;
                }
            }
        }
    }
    (0..cut.exprs.len())
        .map(|k| {
            if used[k] {
                value_of(ctx, job, cut.expression_frame(k), mem, &cut.exprs[k])
            } else {
                None
            }
        })
        .collect()
}

/// `dy` gives, for each object of dynamic size of the cut point (see `DynCut`), its base in
/// the source and the address of the binary's block for it, in the state the values are of.
fn expected(ctx: &mut Ctx, cand: &Cand, cvals: &[T], evals: &[Option<T>], dy: &[(T, T)], w: u8) -> Option<T> {
    match cand {
        Cand::Inv(v) => Some(*v),
        Cand::Obj(..) | Cand::Into(..) | Cand::LocalPtr(..) => None,
        Cand::DynAt(k, d) => {
            let &(_, at) = dy.get(*k)?;
            (w == 32).then(|| ctx.tm.add_const(at, *d))
        }
        Cand::DynPtr(k, j, d) => {
            let &(base, at) = dy.get(*k)?;
            if w != 32 || ctx.tm.width(cvals[*j]) != 32 {
                return None;
            }
            let off = ctx.tm.sub(cvals[*j], base);
            let a = ctx.tm.add(at, off);
            Some(ctx.tm.add_const(a, *d))
        }
        Cand::Val(k, view) => apply_view(ctx, (*evals.get(*k)?)?, *view, w),
        Cand::Rel(j, view) => apply_view(ctx, cvals[*j], *view, w),
        Cand::Cat(lo, hi) => {
            let (lo, hi) = (cvals[*lo], cvals[*hi]);
            (ctx.tm.width(lo) as u32 + ctx.tm.width(hi) as u32 == w as u32).then(|| ctx.tm.concat(hi, lo))
        }
        Cand::Lin(j, view, a, b) => {
            let v = apply_view(ctx, cvals[*j], *view, w)?;
            let s = ctx.tm.scale(v, *a);
            Some(ctx.tm.add(s, *b))
        }
        Cand::Stride(j, k, x, a) => {
            let d = ctx.tm.sub(cvals[*k], cvals[*x]);
            let q = ctx.tm.scale(d, *a);
            Some(ctx.tm.add(cvals[*j], q))
        }
        Cand::Two(j, a, k, neg, x, d) => {
            if w != 32 || ctx.tm.width(cvals[*j]) != 32 || ctx.tm.width(cvals[*k]) > 32 {
                return None;
            }
            let s = ctx.tm.scale(cvals[*j], *a);
            // (the second variable zero-extended where it is narrower, see `Cand::Two`)
            let k = ctx.tm.zext(cvals[*k], 32);
            let mut t = if *neg { ctx.tm.sub(s, k) } else { ctx.tm.add(s, k) };
            if let Some(x) = x {
                if ctx.tm.width(cvals[*x]) != 32 {
                    return None;
                }
                t = ctx.tm.add(t, cvals[*x]);
            }
            Some(ctx.tm.add_const(t, *d))
        }
        Cand::Lin2(j, view, a, base, d) => {
            let v = apply_view(ctx, cvals[*j], *view, w)?;
            let s = ctx.tm.scale(v, *a);
            let b = match base {
                Base::Loc(k) => cvals[*k],
                Base::Expr(k) => (*evals.get(*k)?)?,
            };
            if ctx.tm.width(b) != w {
                return None;
            }
            let t = ctx.tm.add(s, b);
            Some(ctx.tm.add(t, *d))
        }
        Cand::LinE(k, a, base, d) => {
            let v = (*evals.get(*k)?)?;
            let b = match base {
                Some((Base::Loc(j), _)) => cvals[*j],
                Some((Base::Expr(j), _)) => (*evals.get(*j)?)?,
                None => ctx.tm.konst(32, 0),
            };
            if w != 32 || ctx.tm.width(v) != 32 || ctx.tm.width(b) != 32 {
                return None;
            }
            let s = ctx.tm.scale(v, *a);
            let t = if matches!(base, Some((_, true))) {
                ctx.tm.sub(s, b)
            } else {
                ctx.tm.add(s, b)
            };
            Some(ctx.tm.add(t, *d))
        }
    }
}

/// Does source location `place` hold, in `v`, the bytes of memory the source never wrote
/// (the indeterminate value of a local not assigned yet: `C11 6.2.4p6`, `6.7.9p10`)?  Only
/// the read of the location's own never-written bytes counts, not a value computed from such
/// a read nor one copied from another never-written object.
///
/// A machine location paired with the source location (`Cand::Rel`, same width) may hold
/// anything at such an arrival: the step starts from the state in which the source's local
/// holds what the machine location holds, which is one of the values an indeterminate one
/// may be, so every execution through the arrival is one the step covers.  The source's
/// behaviour from there is one the source may have (nothing it does can tell the value apart
/// from any other it could have had), and nothing else about the location is assumed: its
/// own candidates are checked at the arrival as always.  This is a local the loop hands to a
/// callee before it first writes it itself (`f(&len)` where `len` is declared before the
/// loop or in its body and the callee only borrows it, see `CExec::escapes`): the binary's
/// cell for it holds whatever the frame held there before the first call, and the source's
/// value counts at the call only where it was written (see `Escaped::pre`).
fn never_written(ctx: &mut Ctx, place: Place, v: T) -> bool {
    let Place::Mem { base, off, size } = place else {
        return false;
    };
    let Node::Load(m, at) = ctx.tm.node(v).clone() else {
        return false;
    };
    let addr = ctx.tm.add_const(base, off as u64);
    m >= crate::sym::UNINIT_EPOCH && at == addr && ctx.tm.width(v) == size * 8
}

/// `want`, the bytes of memory at `addr` as the source has them, with each byte the source
/// never wrote (`indeterminate`: the read of that byte, never written) replaced by the byte of
/// `got`, the machine's: what the machine must hold there.  The argument of `never_written`,
/// byte by byte: an indeterminate byte may have any value, the machine's among them, and
/// the bytes the source did write are compared as they are (a buffer whose first bytes were
/// filled, the rest not).
fn defined_bytes(ctx: &mut Ctx, addr: T, want: T, got: T, indeterminate: fn(&mut Ctx, T, T) -> bool) -> T {
    let w = ctx.tm.width(want);
    if !w.is_multiple_of(8) || ctx.tm.width(got) != w || !ctx.mentions_uninit(want) {
        return want;
    }
    let mut out: Option<T> = None;
    for k in 0..w / 8 {
        let at = ctx.tm.add_const(addr, k as u64);
        let wb = ctx.tm.extract(want, 8 * k, 8);
        let b = if indeterminate(ctx, wb, at) {
            ctx.tm.extract(got, 8 * k, 8)
        } else {
            wb
        };
        out = Some(match out {
            None => b,
            Some(lo) => ctx.tm.concat(b, lo),
        });
    }
    out.unwrap_or(want)
}

/// A byte read from memory at `at` never written (see `never_written`).
fn own_unwritten(ctx: &mut Ctx, b: T, at: T) -> bool {
    matches!(ctx.tm.node(b), Node::Load(m, a) if *m >= crate::sym::UNINIT_EPOCH && *a == at)
}

/// A byte computed from memory never written: what a cell of the frame that is the source's
/// object (`Cand::Obj`) may hold anything for.
fn from_unwritten(ctx: &mut Ctx, b: T, _at: T) -> bool {
    ctx.mentions_uninit(b)
}

/// Is `t` built from constants and the registers the function was entered with alone (the
/// same values in the base case and in every step)?
fn entry_only(ctx: &Ctx, t: T) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![t];
    while let Some(x) = stack.pop() {
        if !seen.insert(x) {
            continue;
        }
        match ctx.tm.node(x) {
            Node::Sym(id) => {
                let n = ctx.tm.sym_name(*id);
                let reg = n
                    .strip_prefix('r')
                    .is_some_and(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit()));
                if !reg {
                    return false;
                }
            }
            Node::Load(..) => return false,
            n => crate::bv::Prover::push_children(n, &mut stack),
        }
    }
    true
}

fn holds(ctx: &mut Ctx, a: T, b: T) -> bool {
    if a == b {
        return true;
    }
    let e = ctx.tm.eq(a, b);
    ctx.implied(e)
}

/// The most cells of world memory a cut point's relation leaves free on the binary's side.
const HELD_MAX: usize = 4;

/// May the relation of `cut` leave the binary's `s` bytes at `a` free (see `Cells the binary
/// stores late` in the module comment), where an arrival found the two sides' differ?  The
/// address must mean the same at every arrival of an execution (`held_addr`), and the cell
/// be world memory that no local visible to external code may be, apart from every cell
/// held already.  The binary must not have stored the cell in the segment, and a location
/// (`mvals`: the machine locations' values) must hold what the source's cell does, or a
/// value computed from what the binary read there: the value it has yet to store.  (Only a
/// choice of where to weaken the relation: elsewhere the weaker relation would merely cost
/// the attempt more work before it fails.)
fn may_hold(ctx: &mut Ctx, job: &Job, cut: &Cut, end: &SegEnd, mvals: &[T], a: T, s: u8) -> bool {
    if cut.world_same || job.ct.is_some() || cut.held.len() >= HELD_MAX || cut.held.contains(&(a, s)) {
        return false;
    }
    if ctx.region(a).is_some() || !held_addr(ctx, job, a) {
        return false;
    }
    if end.cx.mem.exposed.iter().any(|e| ctx.may_point_into(a, e)) {
        return false;
    }
    // The binary's cell holds what it held at the start of the segment (it has not stored
    // there since): the store it has yet to make.  (A cell it did store is no store made
    // late: the two sides arrived at different points of their iterations.)
    let mut b_init = super::image_init(job.image, end.m.mem.epoch, None);
    let bv = ctx.read_world(&end.m.mem.world, a, s, &mut b_init);
    let mut b_init = super::image_init(job.image, end.m.mem.epoch, None);
    let before = ctx.read_world(&[], a, s, &mut b_init);
    let fresh = match ctx.tm.node(bv) {
        Node::Sym(id) => ctx.tm.sym_name(*id).contains(".held"),
        _ => false,
    };
    if bv != before && !fresh {
        return false;
    }
    let (env, epoch) = (job.env, end.cx.mem.epoch);
    let mut c_init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, epoch);
    let cv = ctx.read_world(&end.cx.mem.world, a, s, &mut c_init);
    let low = |ctx: &mut Ctx, v: T| {
        let w = ctx.tm.width(v);
        if w > s * 8 {
            Some(ctx.tm.extract(v, 0, s * 8))
        } else {
            (w == s * 8).then_some(v)
        }
    };
    let mut kept = false;
    for &v in mvals {
        if low(ctx, v) == Some(cv) {
            kept = true;
            break;
        }
    }
    // (or a register found equal to it by the prover, a value computed another way; or one
    // computed from what the binary read from the cell, the top of a stack it keeps as it
    // was before the loop, to subtract the count popped when it stores it)
    if !kept && ctx.tm.as_const(cv).is_none() {
        for (i, l) in cut.m_locs.iter().enumerate() {
            if let (Place::Reg(_), Some(v)) = (l.place, low(ctx, mvals[i]))
                && ctx.tm.as_const(v).is_none()
                && (load_addrs(ctx, v).contains(&a) || holds(ctx, cv, v))
            {
                kept = true;
                break;
            }
        }
    }
    if !kept {
        return false;
    }
    cut.held.iter().all(|&(b, n)| {
        let apart = super::held_apart(ctx, a, s, b, n);
        ctx.tm.is_true(apart) || ctx.implied(apart)
    })
}

/// Is `t` an address that means the same at every arrival of an execution at a cut point:
/// built from constants, the function's inputs (the registers and stack arguments it was
/// entered with), loads of world memory as it was at entry (snapshot 0) at addresses built of
/// those without a load, and the values calls on the path from the entry returned (`ret…`
/// of the base case: a step's own calls have names of their own, see `Ctx::event_sym`)?
fn held_addr(ctx: &Ctx, job: &Job, t: T) -> bool {
    let mut entry: HashSet<T> = job.regs.iter().chain(job.fregs.iter()).copied().collect();
    entry.extend(job.args.iter().copied());
    entry.extend(job.stack_args.iter().map(|a| a.1));
    entry.insert(job.lr0);
    let mut seen: HashSet<T> = HashSet::new();
    let mut stack = vec![t];
    while let Some(x) = stack.pop() {
        if !seen.insert(x) {
            continue;
        }
        match ctx.tm.node(x) {
            Node::Sym(id) if !entry.contains(&x) => {
                let n = ctx.tm.sym_name(*id);
                let call = n
                    .strip_prefix("ret")
                    .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()) && !r.contains('~'));
                if !call {
                    return false;
                }
            }
            Node::Load(m, a) if *m != 0 || (ctx.tm.as_const(*a).is_none() && has_load(ctx, *a)) => {
                return false;
            }
            _ => {}
        }
        crate::bv::Prover::push_children(ctx.tm.node(x), &mut stack);
    }
    true
}

/// Candidate disjointness facts to simplify field expressions.
/// The address uses the raw world snapshot on both sides of the
/// induction. If dereferencing through an exposed object yields a
/// different address, the fact only applies to this raw term. Loads
/// through the actual pointer still consider every exposed object.
fn holds_outside(ctx: &mut Ctx, job: &Job, cut: &Cut, mem: &Mem) -> Option<Vec<(usize, T, T)>> {
    let mut out = Vec::new();
    if cut.outside.is_empty() {
        return Some(out);
    }
    let mut raw = mem.clone();
    raw.exposed.clear();
    for (i, e) in cut.outside.iter().enumerate() {
        let a = Expr {
            kind: EK::Addr(Box::new(e.clone())),
            ty: crate::c::ast::UINT,
            loc: e.loc,
        };
        let addr = value_of(ctx, job, cut.frames.last()?, &raw, &a)?;
        for e in &cut.exposed {
            let off = ctx.tm.sub(addr, e.base);
            let size = ctx.tm.konst(32, e.size as u64);
            let inside = ctx.tm.ult(off, size);
            out.push((i, addr, ctx.tm.not(inside)));
        }
    }
    Some(out)
}

/// Accesses made earlier on the path. A guess made from a field
/// expression still needs the matching access at every arrival.
fn prior_accesses(ctx: &mut Ctx, job: &Job, cut: &Cut, mem: &Mem) -> Option<Vec<crate::c::exec::Prior>> {
    use crate::c::exec::Prior;
    let mut prior = Vec::new();
    for e in &cut.history {
        let a = Expr {
            kind: EK::Addr(Box::new(e.clone())),
            ty: crate::c::ast::UINT,
            loc: e.loc,
        };
        let addr = value_of(ctx, job, cut.frames.last()?, mem, &a)?;
        prior.push(Prior::member(job.prog, e, addr)?);
    }
    Some(prior)
}

/// Both sides arrived at the cut point: check every fact of the relation in the state reached.
fn arrive(ctx: &mut Ctx, job: &Job, cut: &mut Cut, end: &mut SegEnd) -> R<()> {
    let dyns = arrive_dyns(ctx, job, cut, end)?;
    if cut.grew {
        return Ok(());
    }
    let dy: Vec<(T, T)> = dyns.iter().map(|d| (d.0, d.1)).collect();
    for (base, dynamic) in end.cx.escaped_objects() {
        if dyns.iter().any(|d| d.0 == base) {
            continue;
        }
        let place = end.bound.iter().find(|b| b.0 == base);
        if let Some(e) = cut.exposed.iter().find(|e| e.base == base) {
            // The step assumes the object where the relation says it is.
            if place.is_some_and(|b| b.1 != e.at) {
                return Err(fail(
                    "a local object visible to external code is at another place in the frame",
                ));
            }
            continue;
        }
        // One more object to carry across the cut point, if it is the function's own local
        // at a fixed place of the frame.
        let (Some(&(_, at, size)), None, true) = (place, dynamic, cut.c_full.contains(&base)) else {
            return Err(fail("a local object is visible to external code at the loop head"));
        };
        let Some((_, align, name)) = end.cx.object(base) else {
            return Err(fail("a local object is visible to external code at the loop head"));
        };
        let e = ExposedLocal {
            base,
            at,
            size,
            align,
            name,
        };
        expose_at_arrival(cut, job.regs[13], e);
    }
    // An object the relation carries as visible to external code that this path has not
    // handed out yet (it is at a loop head before the first call that sees it): bound here to
    // the place the relation gives it, as a call would bind it.  Binding is the choice of the
    // source object's address, on which the source's behaviour depends no further than what
    // the path assumed about it (`can_bind`); every path into the cut point and every step
    // makes the same choice, so they describe one execution.
    let sp0 = job.regs[13];
    for e in &cut.exposed {
        if end.bound.iter().any(|b| b.0 == e.base) || ctx.bound.contains(&e.base) {
            continue;
        }
        let bb = ctx.tm.add_const(sp0, e.at as u64);
        let name = e.name.trim_start_matches('&');
        super::aligned(ctx, bb, e.align, name, "loop head")?;
        super::can_bind(ctx, e.base, bb, name, "loop head")?;
        let same = ctx.tm.eq(e.base, bb);
        ctx.pc.push(same);
        ctx.bound.insert(e.base);
        ctx.bound.insert(sp0);
    }
    // Private memory written anywhere must be a location, so that the step starts from a
    // state in which it is unknown.
    let mut c_skip = cut.c_full.clone();
    c_skip.extend(dyns.iter().map(|d| d.0));
    let Some(c_ext) = extents(ctx, &end.cx.mem, &c_skip) else {
        return Err(fail("the source writes a local object at a computed offset"));
    };
    let blocks: Vec<(T, T)> = dyns.iter().map(|d| (d.1, d.2)).collect();
    let frame = Some((sp0, &end.bound[..]));
    let Some(m_ext) = extents_besides(ctx, &end.m.mem, &HashSet::new(), &blocks, frame) else {
        return Err(fail("the binary writes its stack frame at a computed offset"));
    };
    let mut c_cover = Cover::default();
    let mut m_cover = Cover::default();
    for l in &cut.c_locs {
        if let Place::Mem { base, off, size } = l.place {
            c_cover.0.entry(base).or_default().extend(off..off + size as i64);
        }
    }
    for l in &cut.m_locs {
        if let Place::Mem { base, off, size } = l.place {
            m_cover.0.entry(base).or_default().extend(off..off + size as i64);
        }
    }
    for (base, off, size) in c_ext {
        cut.grew |= c_cover.add(&mut cut.c_locs, base, off, size);
    }
    for (base, off, size) in m_ext {
        cut.grew |= m_cover.add(&mut cut.m_locs, base, off, size);
    }
    if cut.grew {
        return Ok(());
    }
    let cvals: Vec<T> = cut
        .c_locs
        .iter()
        .map(|l| c_read(ctx, job, &end.cx.mem, l.place))
        .collect();
    if !cut.outside.is_empty() {
        let mut failed = BTreeSet::new();
        for (i, _, out) in holds_outside(ctx, job, cut, &end.cx.mem).ok_or_else(|| fail("prior field"))? {
            let one = ctx.tm.konst(1, 1);
            if !ctx.implied(out) && !holds(ctx, out, one) {
                failed.insert(i);
            } else {
                ctx.pc.push(out);
            }
        }
        for i in failed.into_iter().rev() {
            cut.outside.remove(i);
            cut.grew = true;
        }
    }
    // A different path may reach the head before a guessed access,
    // or after a call has invalidated it. Drop such guesses together
    // and repeat the round without assuming them in any step.
    for (i, prior) in prior_accesses(ctx, job, cut, &end.cx.mem)
        .ok_or_else(|| fail("prior field address"))?
        .into_iter()
        .enumerate()
        .rev()
    {
        if !end.cx.saw_access(ctx, prior) {
            cut.history.remove(i);
            cut.grew = true;
        }
    }
    if cut.grew {
        return Ok(());
    }
    note_pointed(ctx, job, cut, end, &cvals);
    let evals = expr_values(ctx, job, cut, &end.cx.mem);
    // Locations thought constant that moved by a constant instead: (location, old value, change).
    let mut c_moved: Vec<(usize, T, i64)> = Vec::new();
    let mut m_moved: Vec<(usize, T, i64)> = Vec::new();
    // Invariants refuted here: (location, the value they gave, the value it holds).
    let mut lost: Vec<(VRef, T, T)> = Vec::new();
    for (i, l) in cut.c_locs.iter().enumerate() {
        // Every candidate still standing is part of the relation (see `start_state`).
        // (One that an arrival of this round refuted already is not asked again: it is
        // dropped at the end of the round whatever the others say, and a round that drops
        // something proves nothing.)
        for (n, cand) in l.cands.iter().enumerate() {
            if cut.fail_c.contains(&(i, n)) {
                continue;
            }
            let ok = match (cand, expected(ctx, cand, &cvals, &evals, &dy, l.width())) {
                (&Cand::Into(k, within), _) => match (ctx.private_split(cvals[i]), dyns.get(k)) {
                    (Some((b, off)), Some(&(d, _, size))) if b == d => {
                        !within || {
                            let c = ctx.tm.ule(off, size);
                            ctx.tm.is_true(c) || ctx.implied(c)
                        }
                    }
                    _ => false,
                },
                (&Cand::LocalPtr(base, size), _) => match ctx.private_split(cvals[i]) {
                    Some((b, off)) if b == base => {
                        let inside = local_ptr_offset(ctx, off, size);
                        ctx.tm.is_true(inside) || ctx.implied(inside)
                    }
                    _ => false,
                },
                (_, Some(want)) => holds(ctx, cvals[i], want),
                (_, None) => false,
            };
            if !ok {
                cut.fail_c.insert((i, n));
                if let Cand::Inv(v) = cand {
                    lost.push((VRef::C(i), *v, cvals[i]));
                }
                if let Cand::Inv(v) = cand
                    && let Some(d) = ctx.tm.const_diff(cvals[i], *v)
                    && d != 0
                {
                    c_moved.push((i, *v, crate::term::sext64(d, l.width())));
                }
            }
        }
        match l.cands.first() {
            Some(_) => {}
            None => {
                // (An address of an object external code can reach is a value the start
                // state's unknowns may have: see `start_state`.)
                let exposed: Vec<T> = cut.exposed.iter().map(|e| e.base).collect();
                if may_point_private_besides(ctx, cvals[i], &exposed)
                    && let Some((base, _)) = ctx.private_split(cvals[i])
                    && let Some(k) = cut.pointed.iter().position(|p| p.0.base == base)
                {
                    // (carried as visible to external code from now on, the machine location
                    // paired again: see `note_pointed`)
                    let (e, mi, ci, cand) = cut.pointed.remove(k);
                    if matches!(cand, Cand::Lin(..))
                        && let Some((_, off)) = ctx.private_split(cvals[i])
                    {
                        let inside = local_ptr_offset(ctx, off, e.size);
                        if ctx.tm.is_true(inside) || ctx.implied(inside) {
                            cut.c_locs[i].cands.push(Cand::LocalPtr(e.base, e.size));
                        }
                    }
                    if let Cand::Lin2(..) = cand {
                        // (the pointer that walks the array from the local's address: the
                        // candidate that placed the local, which the arrivals that had it
                        // elsewhere than the binary's frame refuted, given again)
                        cut.m_locs[mi].cands.push(cand);
                        expose_at_arrival(cut, job.regs[13], e);
                        return Ok(());
                    }
                    // (and every other location of the source that holds the same address
                    // here and that nothing ties to the binary either: the copy a function
                    // the source follows inline was passed, `needle` of `find_subbytes` for
                    // `needle` of its caller.  Guesses like the first, checked at every
                    // arrival.)
                    let same: Vec<usize> = (0..cut.c_locs.len())
                        .filter(|&j| j == ci || (cvals[j] == cvals[ci] && cut.c_locs[j].cands.is_empty()))
                        .collect();
                    for j in same {
                        if !cut.m_locs[mi]
                            .cands
                            .iter()
                            .any(|c| matches!(c, Cand::Rel(x, View::Same) if *x == j))
                        {
                            cut.m_locs[mi].cands.push(Cand::Rel(j, View::Same));
                        }
                    }
                    expose_at_arrival(cut, job.regs[13], e);
                    return Ok(());
                }
                if may_point_private_besides(ctx, cvals[i], &exposed) {
                    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                        let Place::Mem { base, .. } = l.place else {
                            unreachable!()
                        };
                        eprintln!(
                            "  source {i} {} {:?} = {}",
                            ctx.tm.show(base),
                            l.place,
                            ctx.tm.show(cvals[i])
                        );
                    }
                    return Err(fail(
                        "a pointer to a local object changes in the loop in a way that is not understood",
                    ));
                }
            }
        }
    }
    let mut mvals = Vec::with_capacity(cut.m_locs.len());
    // Machine locations whose relation to a source location this arrival refuted, which may
    // hold it as a flag instead (see `View::Flag`).
    let mut flags: Vec<(usize, usize)> = Vec::new();
    // Machine locations whose relation to a source location of 8 or 16 bits zero-extended
    // this arrival refuted, which may hold it in their low bits alone.
    let mut lows: Vec<(usize, usize)> = Vec::new();
    for i in 0..cut.m_locs.len() {
        let l = &cut.m_locs[i];
        let got = m_read(ctx, job, (&end.m.regs, &end.m.fregs), &end.m.mem, l.place);
        mvals.push(got);
        for (n, cand) in l.cands.iter().enumerate() {
            // (refuted already in this round, as above)
            if cut.fail_m.contains(&(i, n)) {
                continue;
            }
            if let &Cand::Obj(base, off) = cand {
                let Place::Mem { size, .. } = l.place else {
                    unreachable!("a cell of the frame")
                };
                let want = c_read(ctx, job, &end.cx.mem, Place::Mem { base, off, size });
                // (Bytes the source never wrote may hold anything; those it wrote are compared.)
                let addr = ctx.tm.add_const(base, off as u64);
                let want = defined_bytes(ctx, addr, want, got, from_unwritten);
                if !holds(ctx, got, want) {
                    cut.fail_m.insert((i, n));
                }
                continue;
            }
            // (A local the source has not written yet: any value, see `never_written`.)
            if let &Cand::Rel(j, View::Same) = cand
                && matches!(l.place, Place::Mem { .. })
                && ctx.tm.width(got) == ctx.tm.width(cvals[j])
                && never_written(ctx, cut.c_locs[j].place, cvals[j])
            {
                if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                    eprintln!("    machine {i}.{n}: source {j} not written yet");
                }
                continue;
            }
            let want = match cand {
                Cand::Rel(_, View::Masked(_) | View::Flag(_)) => masked_value(ctx, cand, &cvals, got),
                _ => expected(ctx, cand, &cvals, &evals, &dy, l.width()),
            };
            let ok = match want {
                // (A source object written in part: see `defined_bytes`.)
                Some(want)
                    if let &Cand::Rel(j, view @ (View::Same | View::Part(_))) = cand
                        && let Place::Mem { base, off, .. } = cut.c_locs[j].place
                        && matches!(l.place, Place::Mem { .. })
                        && let lo = if let View::Part(lo) = view { lo } else { 0 }
                        && lo % 8 == 0 =>
                {
                    let addr = ctx.tm.add_const(base, (off + lo as i64 / 8) as u64);
                    let want = defined_bytes(ctx, addr, want, got, own_unwritten);
                    holds(ctx, got, want)
                }
                Some(want) => holds(ctx, got, want),
                None => false,
            };
            if !ok {
                if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() && !cut.fail_m.contains(&(i, n)) {
                    let want = expected(ctx, cand, &cvals, &evals, &dy, l.width());
                    eprintln!(
                        "    machine {i}.{n} refuted: holds {} wanted {:?}",
                        ctx.tm.show(got),
                        want.map(|w| ctx.tm.show(w))
                    );
                }
                cut.fail_m.insert((i, n));
                if let Cand::Inv(v) = cand {
                    lost.push((VRef::M(i), *v, got));
                }
                // (Where the location holds a word on one path and 0 or 1 on another: the word
                // here and the bit at the arrival the relation was guessed from, or the other
                // way round.)
                if let &Cand::Rel(j, View::Zext | View::Same) = cand
                    && l.width() == 32
                    && ctx.tm.width(cvals[j]) <= 32
                    && ctx.tm.as_const(got).is_none()
                {
                    flags.push((i, j));
                }
                // (Where it holds a narrower source value in its low bits only: see `lows`.)
                if let &Cand::Rel(j, View::Zext) = cand
                    && l.width() == 32
                    && matches!(ctx.tm.width(cvals[j]), 8 | 16)
                {
                    lows.push((i, j));
                }
                if let Cand::Inv(v) = cand
                    && l.width() == 32
                    && ctx.tm.as_const(*v).is_none()
                    && ctx.tm.as_const(got).is_some_and(|k| k <= 1)
                {
                    // (a bool the source keeps among its variables)
                    for (j, cl) in cut.c_locs.iter().enumerate() {
                        if cl.width() == 8 {
                            flags.push((i, j));
                        }
                    }
                }
                if let Cand::Inv(v) = cand
                    && l.width() == 32
                    && let Some(d) = ctx.tm.const_diff(got, *v)
                    && d != 0
                {
                    m_moved.push((i, *v, d as u32 as i32 as i64));
                }
            }
        }
        match l.cands.first() {
            Some(_) => {}
            None => {
                if may_hold_private(ctx, got) {
                    // A stack address left in a register is harmless as long as the code
                    // overwrites the register before it or a callee reads it: the step is
                    // checked for that.
                    match l.place {
                        Place::Reg(r @ (0..=12 | 14)) => {
                            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() && cut.stale >> r & 1 == 0 {
                                eprintln!("  stale r{r} = {}", ctx.tm.show(got));
                            }
                            if cut.stale >> r & 1 == 0 {
                                cut.stale |= 1 << r;
                                cut.grew = true;
                            }
                        }
                        // A cell of the frame wholly below the stack pointer of the arrival,
                        // likewise: the step is checked for reading it before writing it (see
                        // `stale_cell_read`).
                        Place::Mem { base, off, size }
                            if base == sp0
                                && ctx
                                    .tm
                                    .const_diff(end.m.regs[13], sp0)
                                    .is_some_and(|d| off + size as i64 <= d as u32 as i32 as i64) =>
                        {
                            if !cut.stale_mem.contains(&(off, size)) {
                                if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                                    eprintln!("  stale frame cell {off}:{size} = {}", ctx.tm.show(got));
                                }
                                cut.stale_mem.push((off, size));
                                cut.grew = true;
                            }
                        }
                        _ => {
                            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                                eprintln!("  machine {i} {:?} = {}", l.place, ctx.tm.show(got));
                            }
                            return Err(fail(
                                "a stack address changes in the loop in a way that is not understood",
                            ));
                        }
                    }
                }
            }
        }
    }
    // A field left indeterminate on the sampled path may first
    // receive a value on another path, e.g. from a call. Try a
    // single unused frame cell that now holds exactly that value.
    // Restart the round to check the relation at all arrivals.
    for &(which, before, after) in &lost {
        let VRef::C(j) = which else { continue };
        let Place::Mem { base, .. } = cut.c_locs[j].place else {
            continue;
        };
        if !never_written(ctx, cut.c_locs[j].place, before)
            || cut.exposed.iter().any(|e| e.base == base)
            || ctx.tm.as_const(after).is_some()
            || ctx.mentions_uninit(after)
            || cut.m_locs.iter().any(|l| l.cands.iter().any(|c| cand_reads(c, j)))
        {
            continue;
        }
        if let Some(i) = mvals
            .iter()
            .enumerate()
            .filter_map(|(i, &v)| {
                let Place::Mem { base, off, .. } = cut.m_locs[i].place else {
                    return None;
                };
                (base == sp0 && v == after && (0..cut.m_locs[i].cands.len()).all(|k| cut.fail_m.contains(&(i, k))))
                    .then_some((off, i))
            })
            .min()
            .map(|(_, i)| i)
        {
            cut.m_locs[i].cands.push(Cand::Rel(j, View::Same));
            cut.grew = true;
        }
    }
    // A source location that is 0 or 1 and is the low bit of a machine location that does
    // not hold it otherwise: guessed at the arrival that refutes the plain relation, and
    // checked from this arrival on like every location that grows the relation (the round is
    // repeated with it).
    for (i, j) in flags {
        let f = Cand::Rel(j, View::Flag(0));
        let n = cut.m_locs[i]
            .cands
            .iter()
            .filter(|c| matches!(c, Cand::Rel(_, View::Flag(_))))
            .count();
        if n >= 2
            || cut.m_locs[i]
                .cands
                .iter()
                .any(|c| matches!(c, Cand::Rel(k, View::Flag(_)) if *k == j))
        {
            continue;
        }
        let Some(want) = masked_value(ctx, &f, &cvals, mvals[i]) else {
            continue;
        };
        if holds(ctx, mvals[i], want) {
            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                eprintln!("    machine {i}: source {j} as its low bit");
            }
            cut.m_locs[i].cands.push(f);
            cut.grew = true;
        }
    }
    // A source location of 8 or 16 bits that is the low bits of a machine word whose other bits
    // are not related to anything (`View::Masked`): gcc keeps a `uint8_t` counter in a
    // register it increments without wrapping, and uses its low byte only (`uxtb` before
    // each use).  Guessed at the arrival that refutes the plain relation, and checked from
    // this arrival on like every location that grows the relation (the round is repeated
    // with it).
    for (i, j) in lows {
        let mask = crate::term::mask(ctx.tm.width(cvals[j])) as u32;
        let f = Cand::Rel(j, View::Masked(mask));
        if cut.m_locs[i]
            .cands
            .iter()
            .any(|c| matches!(c, Cand::Rel(_, View::Masked(_))))
        {
            continue;
        }
        let Some(want) = masked_value(ctx, &f, &cvals, mvals[i]) else {
            continue;
        };
        if holds(ctx, mvals[i], want) {
            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                eprintln!("    machine {i}: source {j} as its low bits");
            }
            cut.m_locs[i].cands.push(f);
            cut.grew = true;
        }
    }
    // A location that moves in step with a source variable is a linear function of it.
    for &(i, v, d) in &m_moved {
        if cut.m_locs[i].refined {
            continue;
        }
        cut.m_locs[i].refined = true;
        for &(j, cv, dc) in &c_moved {
            let view = match cut.c_locs[j].width() {
                32 => View::Same,
                8 | 16 => View::Zext,
                _ => continue,
            };
            if d % dc != 0 {
                continue;
            }
            let a = (d / dc) as u64 & 0xffff_ffff;
            let Some(c32) = apply_view(ctx, cv, view, 32) else {
                continue;
            };
            let scaled = ctx.tm.scale(c32, a);
            let b = ctx.tm.sub(v, scaled);
            cut.m_locs[i].cands.push(Cand::Lin(j, view, a, b));
        }
    }
    // A counter that moves from a constant where a source pointer moves with it, and another
    // machine location that holds the pointer's value less the counter: the binary walks
    // `base + i` (`ldrb r0, [r1, r4]`) where the source walks `s` (see `VFact::Sum`).  The
    // counter starts at a constant (0 on the way in), so the explored path, whose arrivals
    // give the guesses, sees the base equal to the pointer and the counter a constant;
    // only an arrival after the counter moved shows the sum.  Guessed at the arrival that
    // refutes the counter's invariant and checked from this arrival on like every fact (the
    // round is repeated with it, as with every location that grows the relation).
    // (Only a counter whose refuted invariant was a constant: one that held a term of the
    // inputs moved from it is not a counter from 0, and sums with it are chance equalities
    // of terms that the next round refutes, every guess a round more of every cut point,
    // which cost gcc -O2's `mp_repl_continue_with_input` its proof within the budget.  Fewer
    // guesses only ever prove less.)
    for &(i, old, _) in &m_moved {
        let (x, l) = (mvals[i], &cut.m_locs[i]);
        if l.width() != 32 || ctx.tm.width(x) != 32 || ctx.tm.as_const(old).is_none() {
            continue;
        }
        for k in 0..cut.m_locs.len() {
            let y = mvals[k];
            if k == i
                || ctx.tm.width(y) != 32
                || ctx.tm.as_const(y).is_some()
                || !matches!(cut.m_locs[k].place, Place::Reg(0..=12) | Place::Mem { size: 4, .. })
            {
                continue;
            }
            let s = ctx.tm.add(x, y);
            if s == y || ctx.tm.as_const(s).is_some() {
                continue;
            }
            let Some(j) = cvals.iter().position(|&c| c == s) else {
                continue;
            };
            let f = VFact::Sum(VRef::M(k), VRef::M(i), VRef::C(j));
            if cut.vfacts.contains(&f) || cut.vfacts.iter().filter(|f| matches!(f, VFact::Sum(..))).count() >= 2 * SUMS
            {
                continue;
            }
            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                eprintln!("    base and counter: {f:?}");
            }
            cut.vfacts.push(f);
            cut.grew = true;
        }
    }
    for &(i, v, d) in &c_moved {
        if cut.c_locs[i].refined {
            continue;
        }
        cut.c_locs[i].refined = true;
        let w = cut.c_locs[i].width();
        for &(j, cv, dc) in &c_moved {
            if j >= i || cut.c_locs[j].width() != w || d % dc != 0 {
                continue;
            }
            let a = (d / dc) as u64 & crate::term::mask(w);
            let scaled = ctx.tm.scale(cv, a);
            let b = ctx.tm.sub(v, scaled);
            cut.c_locs[i].cands.push(Cand::Lin(j, View::Same, a, b));
        }
    }
    // Two locations that each hold what the other held at the first arrival: swapped on the
    // way here (see `VFact::Swap`).  Guessed once, at the arrival that refutes their
    // invariants (gone from the next round on), and checked from this arrival on: the round
    // is repeated with it, as with every location that grows the relation.
    for (n, &(a, va, ga)) in lost.iter().enumerate() {
        for &(b, vb, gb) in &lost[n + 1..] {
            if matches!((a, b), (VRef::C(_), VRef::C(_)) | (VRef::M(_), VRef::M(_)))
                && va != vb
                && ga == vb
                && gb == va
                && ctx.tm.width(va) == ctx.tm.width(vb)
            {
                let f = VFact::Swap(a, b, va, vb);
                if !cut.vfacts.contains(&f) && cut.vfacts.iter().filter(|f| matches!(f, VFact::Swap(..))).count() < 2 {
                    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                        eprintln!("    swapped: {f:?}");
                    }
                    cut.vfacts.push(f);
                    cut.grew = true;
                }
            }
        }
    }
    // A location whose invariant, a constant, is refuted by an arrival where it holds another
    // constant: one of the two (see `VFact::Either`).  Guessed once, at the arrival that
    // refutes the invariant, and checked from this arrival on like every fact of the
    // relation (the round is repeated with it); a third value refutes it in turn.
    for &(a, va, ga) in &lost {
        if va == ga {
            continue;
        }
        let constants = ctx.tm.as_const(va).is_some() && ctx.tm.as_const(ga).is_some();
        let f = VFact::Either(a, va, ga);
        if constants
            && !cut.vfacts.contains(&f)
            && cut.vfacts.iter().filter(|f| matches!(f, VFact::Either(..))).count() < EITHER_MAX
        {
            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                eprintln!("    one of two: {f:?}");
            }
            cut.vfacts.push(f);
            cut.grew = true;
        }
        // Which of the two, by a condition on the inputs (see
        // `VFact::EitherIf`). Only use plain conditions so that a proof
        // relying on the compilers' model still says so.
        for k in 0..cut.inputs.len() {
            let (c, model) = cut.inputs[k];
            // A zip loop keeps the shorter length. When the path into the
            // loop changes, the bound can change from one operand of the
            // comparison to the other. Only use the fixed input terms as
            // candidates, never a value local to the induction step.
            let (va, ga) = if constants {
                (va, ga)
            } else if let Some(pair) = compared_inputs(ctx, c, va, ga) {
                pair
            } else {
                continue;
            };
            let n = |b: Option<VRef>| {
                (cut.vfacts.iter())
                    .filter(|f| matches!(f, VFact::EitherIf(r, ..) if b.is_none_or(|b| b == *r)))
                    .count()
            };
            if n(Some(a)) >= 2 || n(None) >= 2 * EITHER_MAX {
                break;
            }
            if model || cut.fail_inputs.contains(&k) || ctx.model.contains(&c) {
                continue;
            }
            let nc = ctx.tm.not(c);
            let f = if ctx.tm.is_true(nc) || ctx.implied(nc) {
                VFact::EitherIf(a, va, ga, c)
            } else if !constants && ctx.implied(c) {
                // The explored path can be a tie. A minimum computed
                // with < and one computed with <= may then keep opposite
                // operands. Use the operand seen on this distinct path.
                VFact::EitherIf(a, ga, va, c)
            } else {
                continue;
            };
            if cut.vfacts.contains(&f) {
                continue;
            }
            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                eprintln!("    one of two by {}: {f:?}", ctx.tm.show(c));
            }
            cut.vfacts.push(f);
            cut.grew = true;
        }
    }
    // (Values the step takes for older than the locals visible to external code: see
    // `old_loc`.)
    for (m, vals) in [(false, &cvals), (true, &mvals)] {
        for (i, &v) in vals.iter().enumerate() {
            if old_loc(cut, m, i) && end.cx.mem.exposed.iter().any(|e| ctx.may_point_into(v, e)) {
                cut.fail_old.insert((m, i));
            }
        }
    }
    for (k, (e, want, at)) in cut.facts.iter().enumerate() {
        if cut.fail_facts.contains(&k) {
            continue;
        }
        let (npc, nub) = (ctx.pc.len(), ctx.ub.len());
        let v = end.cx.eval_in(ctx, *at, e);
        // The evaluation is clean when it assumed nothing the path does not already imply: a
        // condition it adds that holds anyway (as `p <= p + 1` for a step the path took, see
        // `forward_compared` in the C executor) does not change the fact's value.
        let added: Vec<T> = ctx.pc[npc..].iter().chain(&ctx.ub[nub..]).copied().collect();
        ctx.pc.truncate(npc);
        ctx.ub.truncate(nub);
        let clean = added.into_iter().all(|c| ctx.tm.is_true(c) || ctx.implied(c));
        let ok = match v {
            Ok(v) if clean => {
                let nz = ctx.tm.nonzero(v);
                let c = if *want { nz } else { ctx.tm.not(nz) };
                ctx.tm.is_true(c) || ctx.implied(c)
            }
            _ => false,
        };
        if !ok {
            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() && !cut.fail_facts.contains(&k) && k < 2 {
                eprintln!(
                    "    fact {k} refuted: {:?} clean {clean}",
                    v.as_ref().map(|v| ctx.tm.show(*v))
                );
            }
            cut.fail_facts.insert(k);
        }
    }
    for (k, &f) in cut.vfacts.iter().enumerate() {
        if cut.fail_vfacts.contains(&k) {
            continue;
        }
        let c = vfact_cond(ctx, f, &cvals, &mvals);
        if !(ctx.tm.is_true(c) || ctx.implied(c)) {
            cut.fail_vfacts.insert(k);
        }
    }
    // (The value the source would give the call here, as it reuses one: see `PureFact`.)
    for k in 0..cut.pures.len() {
        if cut.fail_pures.contains(&k) {
            continue;
        }
        let f = &cut.pures[k];
        let ok = match end.cx.pure_now(ctx, &f.name, &f.args) {
            Some(v) => (mvals.get(f.m)).is_some_and(|&got| ctx.tm.width(got) == ctx.tm.width(v) && holds(ctx, got, v)),
            None => false,
        };
        if !ok {
            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                eprintln!("    pure {k} refuted: {}", f.name);
            }
            cut.fail_pures.insert(k);
        }
    }
    for k in 0..cut.inputs.len() {
        let f = cut.inputs[k].0;
        if cut.fail_inputs.contains(&k) {
            continue;
        }
        // (A condition of the compilers' model on this path is one in the step too.)
        if ctx.model.contains(&f) {
            cut.inputs[k].1 = true;
        }
        if !(ctx.pc.contains(&f) || ctx.ub.contains(&f) || ctx.implied(f)) {
            cut.fail_inputs.insert(k);
        }
    }
    if cut.pred.is_some() && end.cx.last_br != cut.pred {
        cut.fail_pred = true;
    }
    if cut.world_same {
        let same = same_log(&end.cx.mem.world, &cut.c_world)
            && same_log(&end.m.mem.world, &cut.m_world)
            && end.cx.mem.epoch == cut.c_epoch
            && end.m.mem.epoch == cut.m_epoch;
        if !same {
            cut.fail_world = true;
        }
    } else {
        let mut c_init = |ctx: &mut Ctx, addr, size| job.env.initial(ctx, addr, size, end.cx.mem.epoch);
        let mut m_init = super::image_init(job.image, end.m.mem.epoch, None);
        for (k, &(addr, size, val)) in cut.stable_cells.iter().enumerate() {
            if cut.fail_stable_cells.contains(&k) {
                continue;
            }
            let c = ctx.read_world(&end.cx.mem.world, addr, size, &mut c_init);
            let m = ctx.read_world(&end.m.mem.world, addr, size, &mut m_init);
            if !holds(ctx, c, val) || !holds(ctx, m, val) {
                cut.fail_stable_cells.insert(k);
            }
        }
        let held = cut.held.clone();
        let mut failed = None;
        let r = compare_world_besides(
            ctx,
            job,
            &end.cx.mem.world,
            end.cx.mem.epoch,
            &end.cx.mem.exposed,
            &end.m,
            (&held, &mut failed),
            "memory at a loop head",
            &mut |ctx, c, b, what| prove_eq(ctx, c, b, what),
        );
        if let Err(e) = r {
            // A cell the binary may store late: one more held cell, and the round again
            // (see `Cells the binary stores late`).
            // (Not where the prover ran out of budget: that is no difference.  And in a step
            // only while the round has refuted nothing of the relation: a step starts from
            // the relation as it stands, and a difference may come from a candidate the round
            // is refuting, where weakening the relation for good would cost proofs.  The
            // base case's paths are executions from the entry.)
            let differ = matches!(e, Stop::Mismatch(..) | Stop::Inconclusive(_)) && (ctx.seg == 0 || !cut.refuted());
            match failed {
                Some((a, s)) if differ && may_hold(ctx, job, cut, end, &mvals, a, s) => {
                    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                        eprintln!("    held: {s} bytes at {}", ctx.tm.show(a));
                    }
                    cut.held.push((a, s));
                    cut.grew = true;
                    return Ok(());
                }
                _ => return Err(e),
            }
        }
    }
    ct_arrive(ctx, job, cut, end, &cvals);
    Ok(())
}

/// The lowest offset from the entry stack pointer of the cells of the binary's frame the
/// relation of `cut` has (or the top of the frame, the caller's stack arguments, if none):
/// the blocks of the objects of dynamic size lie below it (see `DynCut`).  A moved stack
/// pointer leaves the fixed part of the frame above it, and a cell at a constant offset is
/// in the fixed part; that a block lies below is checked at every arrival in any case.
fn frame_floor(job: &Job, cut: &Cut) -> i64 {
    let sp0 = job.regs[13];
    let top = job.frame_top() as i64;
    (cut.m_locs.iter())
        .filter_map(|l| match l.place {
            Place::Mem { base, off, .. } if base == sp0 => Some(off),
            _ => None,
        })
        .min()
        .unwrap_or(top)
        .min(top)
}

/// Where a block of `size` bytes at `at` may be in the binary's frame (see `frame_floor`):
/// the conditions, as frame positions (`verify::frame_pos`).
fn dyn_room(ctx: &mut Ctx, job: &Job, cut: &Cut, at: T, size: T) -> Vec<T> {
    let pos = super::frame_pos(ctx, job, at);
    let lim = ctx
        .tm
        .konst(32, (super::FRAME_SPAN as i64 + frame_floor(job, cut)) as u64);
    let room = ctx.tm.sub(lim, pos);
    vec![ctx.tm.ule(pos, lim), ctx.tm.ule(size, room)]
}

/// The block at `at` of an object of dynamic size aligned `align` sits at a distance from the
/// entry stack pointer that is a multiple of the alignment (at most 8, which the entry stack
/// pointer has): checked of the block at every arrival (`arrive_dyns`), whether the object
/// was bound there or on the way, and so assumed of it at the start of the step
/// (`start_state`), whether its place is the same term at every arrival or an unknown.  (A
/// place that is the same term at every arrival may be one of an earlier cut point's step,
/// whose own facts this step does not have.)
fn dyn_aligned(ctx: &mut Ctx, job: &Job, at: T, align: u32) -> Option<T> {
    let bits = align.clamp(1, 8).trailing_zeros() as u8;
    if bits == 0 {
        return None;
    }
    let delta = ctx.tm.sub(at, job.regs[13]);
    let low = ctx.tm.extract(delta, 0, bits);
    let zero = ctx.tm.konst(bits, 0);
    Some(ctx.tm.eq(low, zero))
}

/// The objects of dynamic size live at an arrival: each is the one the relation of `cut`
/// describes (see `DynCut`), bound to its place in the binary's frame (here, if no call has
/// bound it yet), with the same contents on both sides.  Returns, for each, the object's
/// base and the address of the binary's block.  A relation found too narrow (the size or the
/// place is not the same term as at the explored arrival) is widened and the round is to be
/// run again (`Cut::grew`).
fn arrive_dyns(ctx: &mut Ctx, job: &Job, cut: &mut Cut, end: &SegEnd) -> R<Vec<(T, T, T)>> {
    let Some(live) = end.cx.live_dyns() else {
        return Err(fail(
            "an object of dynamic size of a followed function is live at the loop head",
        ));
    };
    if live.len() != cut.dyns.len() {
        return Err(fail(
            "the objects of dynamic size live at the loop head are not the same at every arrival",
        ));
    }
    // A binding of an object no longer live is not carried.
    if (end.bound_dyn.iter()).any(|b| !live.iter().any(|o| o.base == b.0)) {
        return Err(fail(
            "an object of dynamic size that is not live at the loop head was bound",
        ));
    }
    let sp0 = job.regs[13];
    let sp = end.m.regs[13];
    let escaped = end.cx.escaped_objects();
    let mut out = Vec::new();
    for (k, o) in live.iter().enumerate() {
        let d = cut.dyns[k].clone();
        let name = d.obj.name.trim_start_matches('&').to_string();
        if o.vla != d.obj.vla || o.align != d.obj.align {
            return Err(fail(
                "the objects of dynamic size live at the loop head are not the same at every arrival",
            ));
        }
        let max = ctx.tm.konst(32, crate::c::exec::MAX_DYN as u64);
        let fits = ctx.tm.ule(o.size, max);
        if !(ctx.tm.is_true(fits) || ctx.implied(fits)) {
            return Err(fail("an object of dynamic size at the loop head may be too large"));
        }
        // Its size.
        let want = match (d.size_inv, d.size_loc) {
            (true, _) => d.obj.size,
            (false, Some(j)) => c_read(ctx, job, &end.cx.mem, cut.c_locs[j].place),
            (false, None) => unreachable!("a size without a relation"),
        };
        if !holds(ctx, o.size, want) {
            if d.size_inv && d.size_loc.is_some() {
                cut.dyns[k].size_inv = false;
                cut.grew = true;
                return Ok(Vec::new());
            }
            return Err(fail("an object of dynamic size has another size at the loop head"));
        }
        // Where the binary keeps it: where a call on the way bound it, or where the stack
        // pointer says.
        let bound = (end.bound_dyn.iter())
            .find(|b| b.0 == o.base)
            .map(|b| b.1)
            .or_else(|| ctx.bound.contains(&o.base).then_some(o.base));
        let at = match (bound, d.sp_off) {
            (Some(b), _) => b,
            (None, Some(off)) => ctx.tm.add_const(sp, off as u64),
            (None, None) if d.at_inv => d.at,
            (None, None) => {
                return Err(fail(
                    "an object of dynamic size is at an unknown place at the loop head",
                ));
            }
        };
        if !matches!(ctx.private_split(at), Some((b, _)) if b == sp0) {
            return Err(fail("an object of dynamic size is not in the frame at the loop head"));
        }
        if d.at_inv && !holds(ctx, at, d.at) {
            cut.dyns[k].at_inv = false;
            cut.grew = true;
            return Ok(Vec::new());
        }
        for base in [o.base, d.obj.base] {
            if ctx.bound.contains(&base) {
                if !holds(ctx, base, at) {
                    return Err(fail("an object of dynamic size is at another place in the frame"));
                }
                continue;
            }
            if base != o.base {
                // The object of the explored arrival, which the step starts with, and which
                // this path (from another start) does not have: its name is given the same
                // place, so that the facts about it speak of this one.  The name means nothing
                // else here, or names an object whose life is over, whose address no defined
                // operation uses (C11 6.2.4p2); `can_bind` checks that nothing the path assumed
                // contradicts the choice.  The name of a live object is not taken over.
                if end.cx.object(base).is_some() || cut.c_full.contains(&base) {
                    return Err(fail("an object of dynamic size at the loop head is not understood"));
                }
            }
            // The choice of the object's address, as at the call that first hands it out
            // (`verify::bind_dynamic`): aligned, and consistent with what the source assumed.
            super::aligned(ctx, at, d.obj.align, &name, "loop head")?;
            super::can_bind(ctx, base, at, &name, "loop head")?;
            let same = ctx.tm.eq(base, at);
            ctx.pc.push(same);
            ctx.bound.insert(base);
            ctx.bound.insert(sp0);
        }
        // Inside the live part of the frame, below its cells that the relation has, aligned,
        // and apart from the locals external code can reach and from the other objects of
        // dynamic size.
        let pos = super::frame_pos(ctx, job, at);
        let psp = super::frame_pos(ctx, job, sp);
        let mut ok = dyn_room(ctx, job, cut, at, o.size);
        ok.extend(dyn_aligned(ctx, job, at, d.obj.align));
        ok.push(ctx.tm.ule(psp, pos));
        for e in &cut.exposed {
            let p2 = ctx.tm.konst(32, (super::FRAME_SPAN as i64 + e.at) as u64);
            let n2 = ctx.tm.konst(32, e.size as u64);
            ok.push(super::apart(ctx, pos, o.size, p2, n2));
        }
        for &(_, at2, size2) in &out {
            let p2 = super::frame_pos(ctx, job, at2);
            ok.push(super::apart(ctx, pos, o.size, p2, size2));
        }
        for c in ok {
            if !(ctx.tm.is_true(c) || ctx.implied(c)) {
                return Err(fail(
                    "an object of dynamic size is not inside the frame at the loop head",
                ));
            }
        }
        let c_log: Vec<crate::sym::Write> = (ctx.region(o.base))
            .and_then(|r| end.cx.mem.private.get(&r))
            .cloned()
            .unwrap_or_default();
        super::dyn_agree(ctx, job, (&c_log, &end.m.mem), (o.base, at, o.size), &name)?;
        if !d.exposed && escaped.iter().any(|e| e.0 == o.base) {
            cut.dyns[k].exposed = true;
            cut.grew = true;
        }
        out.push((o.base, at, o.size));
    }
    Ok(out)
}

/// Constant time: every location assumed to hold the same value in the two runs at the start
/// of a step must hold the same value on every arrival (in the base case from the entry, in
/// the step from any state the assumption allows).  A location with candidates standing gets
/// its value at the start of the step from them (see `start_state`), so only the locations
/// without any are unknowns of the start state, and only those are tracked here.
fn ct_arrive(ctx: &mut Ctx, job: &Job, cut: &mut Cut, end: &SegEnd, cvals: &[T]) {
    let Some(ct) = &job.ct else { return };
    let mut ct = ct.borrow_mut();
    ct.arrived(&mut cut.ct_seen);
    for (i, l) in cut.c_locs.iter().enumerate() {
        if l.cands.is_empty() && !cut.ct_c.contains(&i) && !ct.independent(ctx, cvals[i]) {
            cut.ct_fail_c.insert(i);
        }
    }
    for i in 0..cut.m_locs.len() {
        let l = &cut.m_locs[i];
        if !l.cands.is_empty() || cut.ct_m.contains(&i) {
            continue;
        }
        let place = l.place;
        let v = m_read(ctx, job, (&end.m.regs, &end.m.fregs), &end.m.mem, place);
        if !ct.independent(ctx, v) {
            cut.ct_fail_m.insert(i);
        }
    }
    if !cut.world_same && !cut.ct_world {
        let stores: Vec<(T, T)> = (end.m.mem.world.iter().chain(&end.cx.mem.world))
            .filter(|w| w.havoc.is_none())
            .map(|w| (w.addr, w.val))
            .collect();
        // (Secret as a whole, or at places a step can name: see `ct::Checker::arrival_world`.)
        let now = [end.m.mem.epoch, end.cx.mem.epoch];
        if ct.arrival_world(ctx, &stores, &now, &mut cut.ct_seen) {
            cut.ct_fail_world = true;
        }
    }
}

/// Constant time: the unknowns of the start state of a step from `cut` that stand for secrets
/// (the same names `start_state` gives them), and what the arrivals there took as secret
/// (`Cut::ct_start`).
fn ct_step(ctx: &mut Ctx, job: &Job, cut: &Cut) {
    let Some(ct) = &job.ct else { return };
    let tag = format!("hv{}", cut.id);
    let mut fresh = Vec::new();
    for (i, l) in cut.c_locs.iter().enumerate() {
        if l.cands.is_empty() && cut.ct_c.contains(&i) {
            let w = l.width();
            fresh.push(ctx.named_sym(&format!("{tag}.c{i}.{w}"), w));
        }
    }
    for (i, l) in cut.m_locs.iter().enumerate() {
        if l.cands.is_empty() && cut.ct_m.contains(&i) {
            let w = l.width();
            fresh.push(ctx.named_sym(&format!("{tag}.m{i}.{w}"), w));
        }
    }
    // Flags (of the core and of the FPU) carried around the loop are not tracked: take them
    // to be secret.
    for f in ["n", "z", "c", "v"] {
        fresh.push(ctx.named_sym(&format!("{tag}.flag.{f}"), 1));
        fresh.push(ctx.named_sym(&format!("{tag}.fpflag.{f}"), 1));
    }
    let world = (!cut.world_same && cut.ct_world).then(|| fresh_epoch(cut));
    ct.borrow_mut().begin_step_from(ctx, &fresh, world, &cut.ct_start);
}

/// Is location `i` of the source (`m`: of the machine code) one whose value at the start of a
/// step is taken for not being the address of any local visible to external code there,
/// although those locals count as visible from the start of the step?
///
/// The step starts with every local of `Cut::exposed` visible to external code, at no
/// particular moment (`Exposed::since` 0): any unknown of the start state could have been
/// computed from its address (`Ctx::mark_young`).  On a path a value computed before external
/// code could know the address cannot be it (`Ctx::may_point_into`), and a loop often keeps
/// such a value across its head: a pointer to a stream's descriptor got before the loop hands
/// the address of a local to the stream's functions.  That the location holds such a value
/// is one more fact of the relation, for a location the relation leaves unknown or holds to a
/// term (`Cand::Inv`): every arrival, of the base case and of the step, checks that the value
/// it has there cannot point into any local visible there (by the same test as any value on a
/// path, the values of the start state taken for not pointing into those visible from the
/// start counting as such), or the fact is dropped (`Cut::not_old`) and the round is run
/// again.  By induction no execution reaches the loop head with the location holding the
/// address of a visible local, and the step may start from a value that is not one.  (A
/// local first visible after the start of the step is visible after the value was computed.)
/// Without this the binary reads through such a pointer as possibly into the frame cell of
/// the local, where the source, whose types say the two do not overlap, does not.
fn old_loc(cut: &Cut, m: bool, i: usize) -> bool {
    let l = if m { &cut.m_locs[i] } else { &cut.c_locs[i] };
    !cut.not_old.contains(&(m, i)) && matches!(l.cands.first(), None | Some(Cand::Inv(_)))
}

/// The world-memory snapshot a step from `cut` starts from when the loop changes memory.
fn fresh_epoch(cut: &Cut) -> u32 {
    0x4000_0000 + ((cut.id as u32) << 16)
}

fn local_ptr_offset(ctx: &mut Ctx, off: T, size: u32) -> T {
    let one = ctx.tm.konst(32, 1);
    let size = ctx.tm.konst(32, size as u64);
    let nonzero = ctx.tm.ule(one, off);
    let inside = ctx.tm.ule(off, size);
    ctx.tm.and(nonzero, inside)
}

/// An arbitrary state satisfying the relation of `cut`.
fn start_state(ctx: &mut Ctx, job: &Job, cut: &Cut) -> Option<SegInit> {
    let tag = format!("hv{}", cut.id);
    // The values of the start state are read under the conditions on the inputs the step
    // assumes (see `input_facts`): equal, under them, to what they would be read as without.
    for &(f, m) in &cut.inputs {
        if m {
            ctx.assume_model(f).ok()?;
        } else if !ctx.pc.contains(&f) {
            ctx.pc.push(f);
        }
    }
    ctx.model_used |= cut.assumed.iter().any(|(_, gcc)| *gcc);
    let fresh_epoch = fresh_epoch(cut);
    let mut c_mem = Mem::default();
    let mut m_mem = Mem::default();
    if cut.world_same {
        c_mem.world = cut.c_world.clone();
        c_mem.epoch = cut.c_epoch;
        m_mem.world = cut.m_world.clone();
        m_mem.epoch = cut.m_epoch;
    } else {
        c_mem.epoch = fresh_epoch;
        m_mem.epoch = fresh_epoch;
    }
    // With locals visible to external code, an unknown value may be the address of one.
    let open = !cut.exposed.is_empty() || cut.dyns.iter().any(|d| d.exposed);
    // The binary's held cells hold anything (see `Cells the binary stores late`), written
    // before anything else so that whatever else the relation says of the binary's memory
    // stands where it overlaps them.
    if !cut.world_same {
        for (k, &(a, s)) in cut.held.iter().enumerate() {
            let v = ctx.named_sym(&format!("{tag}.held{k}.{}", s * 8), s * 8);
            if open {
                ctx.mark_young(v);
            }
            ctx.mem_write(&mut m_mem, a, s, v);
        }
        for &(addr, size, val) in &cut.stable_cells {
            ctx.mem_write(&mut c_mem, addr, size, val);
            ctx.mem_write(&mut m_mem, addr, size, val);
        }
    }
    // Objects of dynamic size: the source's object is that of the explored arrival, the
    // binary's block is where the relation says or at an unknown place of the frame.
    let sp0 = job.regs[13];
    let dy: Vec<(T, T)> = (cut.dyns.iter().enumerate())
        .map(|(k, d)| {
            let at = if d.at_inv {
                d.at
            } else {
                let delta = ctx.named_sym(&format!("{tag}.dyn{k}.at"), 32);
                ctx.tm.add(sp0, delta)
            };
            (d.obj.base, at)
        })
        .collect();
    // (values taken for not pointing into the locals visible from the start: see `old_loc`)
    let mut old: Vec<T> = Vec::new();
    // A location with several candidates standing starts with the value the first gives it
    // and the others are assumed of that value: the start state satisfies them all, as the
    // arrivals are required to.  (Trying them one after the other instead would start the
    // step from states an untested guess allows, and a wrong guess there refutes right ones
    // elsewhere.  With all of them in force together, every state the step starts from
    // satisfies whatever subset is truly inductive, so what a round refutes is rightly gone.)
    let mut also: Vec<T> = Vec::new();
    let mut cvals = Vec::with_capacity(cut.c_locs.len());
    // (offsets into objects of dynamic size that are at most the size)
    let mut into: Vec<(usize, T)> = Vec::new();
    for (i, l) in cut.c_locs.iter().enumerate() {
        let Place::Mem { base, off, size } = l.place else {
            unreachable!()
        };
        let v = match l.cands.first() {
            Some(&Cand::Into(k, within)) => {
                // (somewhere in the object, or about it: see `Cand::Into`)
                let off = ctx.named_sym(&format!("{tag}.c{i}.into"), 32);
                if within {
                    into.push((k, off));
                }
                ctx.tm.add(dy.get(k)?.0, off)
            }
            Some(&Cand::LocalPtr(base, size)) => {
                let off = ctx.named_sym(&format!("{tag}.c{i}.inside"), 32);
                also.push(local_ptr_offset(ctx, off, size));
                ctx.tm.add(base, off)
            }
            Some(cand) => {
                let v = expected(ctx, cand, &cvals, &[], &dy, size * 8)?;
                for other in &l.cands[1..] {
                    if let Some(w) = expected(ctx, other, &cvals, &[], &dy, size * 8) {
                        also.push(ctx.tm.eq(v, w));
                    }
                }
                v
            }
            None => {
                let v = ctx.named_sym(&format!("{tag}.c{i}.{}", size * 8), size * 8);
                if open && !old_loc(cut, false, i) {
                    ctx.mark_young(v);
                }
                v
            }
        };
        if old_loc(cut, false, i) && ctx.tm.as_const(v).is_none() {
            old.push(v);
        }
        let a = ctx.tm.add_const(base, off as u64);
        ctx.mem_write(&mut c_mem, a, size, v);
        cvals.push(v);
    }
    // The contents of each object of dynamic size and of the binary's block for it are the
    // same unknown bytes (see `DynCut`), and the block is where the arrivals showed it to be.
    let mut dyns = Vec::new();
    for (k, d) in cut.dyns.iter().enumerate() {
        let (base, at) = dy[k];
        let size = match (d.size_inv, d.size_loc) {
            (true, _) => d.obj.size,
            (false, Some(j)) => cvals[j],
            (false, None) => return None,
        };
        let id = dyn_havoc_id(cut.id, k);
        ctx.mem_havoc(&mut c_mem, base, size, id, base);
        ctx.mem_havoc(&mut m_mem, at, size, id, base);
        if d.exposed {
            c_mem.exposed.push(Exposed {
                base,
                size: 0,
                dyn_size: Some(size),
                since: 0,
                since_event: 0,
                alias: None,
                old: Vec::new(),
            });
        }
        // (aligned as at every arrival, see `dyn_aligned`)
        also.extend(dyn_aligned(ctx, job, at, d.obj.align));
        also.extend(dyn_room(ctx, job, cut, at, size));
        for &(at2, size2) in &dyns {
            let (p1, p2) = (super::frame_pos(ctx, job, at), super::frame_pos(ctx, job, at2));
            also.push(super::apart(ctx, p1, size, p2, size2));
        }
        dyns.push((at, size));
    }
    for (k, off) in into {
        let size = dyns.get(k)?.1;
        also.push(ctx.tm.ule(off, size));
    }
    for e in &cut.exposed {
        // Aligned as its type requires (C11 6.2.8), as `CExec::escapes` says when it is handed
        // out; where the binary keeps it is checked against the same alignment when the two
        // are bound (at a call, or at the loop head: `verify::aligned`).
        let bits = e.align.clamp(1, 8).trailing_zeros() as u8;
        if bits > 0 && e.align.is_power_of_two() {
            let low = ctx.tm.extract(e.base, 0, bits);
            let zero = ctx.tm.konst(bits, 0);
            also.push(ctx.tm.eq(low, zero));
        }
        c_mem.exposed.push(Exposed {
            base: e.base,
            size: e.size,
            dyn_size: None,
            since: 0,
            since_event: 0,
            alias: None,
            old: old.clone(),
        });
    }
    // Only simplify the expression reads with these checked facts.
    // Keep them among the assumptions of the step as well.
    let pc0 = ctx.pc.len();
    if !cut.outside.is_empty() {
        for (_, _, out) in holds_outside(ctx, job, cut, &c_mem)? {
            also.push(out);
            ctx.pc.push(out);
        }
    }
    let prior = prior_accesses(ctx, job, cut, &c_mem);
    let evals = expr_values(ctx, job, cut, &c_mem);

    ctx.pc.truncate(pc0);
    let prior = prior?;
    let mut regs = [ctx.tm.konst(32, 0); 16];
    let mut fregs = [ctx.tm.konst(32, 0); 32];
    let mut mvals = Vec::with_capacity(cut.m_locs.len());
    for (i, l) in cut.m_locs.iter().enumerate() {
        let w = l.width();
        let v = match l.cands.first() {
            Some(&Cand::Obj(base, off)) => {
                let Place::Mem { size, .. } = l.place else {
                    unreachable!("a cell of the frame")
                };
                c_read(ctx, job, &c_mem, Place::Mem { base, off, size })
            }
            Some(cand) if dy.is_empty() => {
                let v = match cand {
                    Cand::Rel(_, View::Masked(_) | View::Flag(_)) => {
                        let rest = ctx.named_sym(&format!("{tag}.m{i}.{w}"), w);
                        masked_value(ctx, cand, &cvals, rest)?
                    }
                    _ => expected(ctx, cand, &cvals, &evals, &dy, w)?,
                };
                for other in &l.cands {
                    // (A flag's source value is 0 or 1, as every arrival showed.)
                    if let Some(r) = flag_range(ctx, other, &cvals) {
                        also.push(r);
                    }
                }
                for other in &l.cands[1..] {
                    // (A masked relation holds of the bits of its mask only.)
                    let x = match other {
                        Cand::Rel(_, View::Masked(_) | View::Flag(_)) => masked_value(ctx, other, &cvals, v),
                        _ => expected(ctx, other, &cvals, &evals, &dy, w),
                    };
                    if let Some(x) = x {
                        also.push(ctx.tm.eq(v, x));
                    }
                }
                v
            }
            Some(_) => {
                // The machine code's value is one of its own: an address in the source's
                // object of dynamic size (equal to the binary's by the binding, but another
                // object of the memory model) is not one, and is only assumed equal to it.
                let mut vals = Vec::new();
                for c in &l.cands {
                    vals.push(expected(ctx, c, &cvals, &evals, &dy, w));
                }
                vals[0]?;
                let own = vals
                    .iter()
                    .flatten()
                    .copied()
                    .find(|&x| !dy.iter().any(|d| ctx.region(x) == Some(d.0)));
                let v = own.unwrap_or_else(|| ctx.named_sym(&format!("{tag}.m{i}.{w}"), w));
                for x in vals.into_iter().flatten() {
                    if x != v {
                        also.push(ctx.tm.eq(v, x));
                    }
                }
                v
            }
            None => {
                let v = ctx.named_sym(&format!("{tag}.m{i}.{w}"), w);
                if open && !old_loc(cut, true, i) {
                    ctx.mark_young(v);
                }
                v
            }
        };
        if old_loc(cut, true, i) && ctx.tm.as_const(v).is_none() {
            old.push(v);
        }
        mvals.push(v);
        match l.place {
            Place::Reg(r) => regs[r as usize] = v,
            Place::FReg(r) => fregs[r as usize] = v,
            Place::Mem { base, off, size } => {
                let a = ctx.tm.add_const(base, off as u64);
                ctx.mem_write(&mut m_mem, a, size, v);
            }
        }
    }
    // The source knows the values of the pure calls the relation gives (see `PureFact`).
    let pures = (cut.pures.iter())
        .map(|f| Some((f.name.clone(), f.args.clone(), *mvals.get(f.m)?)))
        .collect::<Option<Vec<_>>>()?;
    // And so does the binary, for a call on world memory where the two sides' world memories
    // are one: where the relation compares them at every arrival and leaves no cell of the
    // binary's free (the step starts both with the same unknown), or where it keeps the first
    // arrival's on both sides and the two were the same writes over the same memory there
    // (see `PureFact`).
    let one_world = if cut.world_same {
        same_log(&cut.c_world, &cut.m_world) && cut.c_epoch == cut.m_epoch
    } else {
        cut.held.is_empty() && !cut.ct_world
    };
    let m_pures = if one_world {
        (pures.iter())
            .filter(|f| (f.1.iter()).all(|&a| ctx.address_bases(a).into_iter().all(|b| ctx.region(b).is_none())))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    // The facts about values in force hold in the start state too.
    for &f in &cut.vfacts {
        let c = vfact_cond(ctx, f, &cvals, &mvals);
        also.push(c);
    }
    // So do the conditions on the inputs (those of the compilers' model as such, so that a
    // proof that needs one says so as on any path).
    let mut model = Vec::new();
    for &(f, m) in &cut.inputs {
        if m {
            model.push(f);
        } else {
            also.push(f);
        }
    }
    Some(SegInit {
        prior,
        trace: !cut.stale_mem.is_empty(),
        c_block: cut.c_block,
        c_mem,
        m_pc: cut.m_pc,
        m_regs: regs,
        m_fregs: fregs,
        m_mem,
        also,
        model,
        tag,
        exposed: cut.exposed.clone(),
        old,
        dyns: (cut.dyns.iter().zip(dyns))
            .map(|(d, (at, size))| {
                let mut obj = d.obj.clone();
                obj.size = size;
                DynStart {
                    obj,
                    at,
                    exposed: d.exposed,
                }
            })
            .collect(),
        pures,
        m_pures,
    })
}

/// Arrivals at a loop head on paths where a call that may return twice may have returned a
/// second time (`verify::RtReader`).  The state at such an arrival was computed from the
/// state of the first return, which differs from the true one in the frame cells written
/// after the call (the jump back does not restore the frame).  What the relation of the loop
/// head says about the binary's frame is a claim about those cells, so each cell it
/// constrains counts as read after the call: `rt_conflict` then requires that no path writes
/// it after the call. Recorded once the relation is final. Only the reader knows
/// which objects were already reachable at the call that can return twice.
fn rt_arrivals_read(job: &Job, cuts: &[Cut], arrivals: &[(usize, Vec<RtReader>)]) {
    let sp0 = job.regs[13];
    for (j, readers) in arrivals {
        let cut = &cuts[*j];
        let cells: Vec<(i64, u8)> = (cut.m_locs.iter())
            .filter(|l| !l.cands.is_empty())
            .filter_map(|l| match l.place {
                Place::Mem { base, off, size } if base == sp0 => Some((off, size)),
                _ => None,
            })
            .collect();
        for r in readers {
            r.record(job, &cells);
        }
    }
}

/// The induction variable a synchronised base case goes by: a machine location whose fact
/// relates it to a source location that changes from one iteration to the next.
/// (machine place, source location, fact, source place)
///
/// Which arrival of the source the base case stops at only chooses the state the relation is
/// checked in: every fact must hold there, so a wrong choice fails the attempt, never proves it.
///
/// A counter (a source location that moved by a constant on the explored path) is taken before
/// any other location: an accumulator such as `acc = acc * 31 + n` is related to the binary's
/// too, but for some inputs its value after one iteration equals its value after another, so
/// that the base case would stop the source at an arrival where the accumulator agrees and
/// the counter does not, and the attempt fail.  (GCC 13 keeps `acc` in r0 and `n` in r3: the
/// accumulator came first.)  The choice is still only of the state the facts are checked in.
fn sync_key(cut: &Cut) -> Option<Key> {
    let keys: Vec<_> = (cut.m_locs.iter())
        .filter_map(|l| {
            let cand = l.cands.first()?;
            let j = match cand {
                // (A location related on some bits only says nothing of the iteration.)
                Cand::Rel(_, View::Masked(_) | View::Flag(_)) => return None,
                Cand::Rel(j, _) | Cand::Lin(j, ..) => *j,
                _ => return None,
            };
            let cl = &cut.c_locs[j];
            if cl.cands.iter().any(|c| matches!(c, Cand::Inv(_))) {
                return None;
            }
            Some((l.place, j, cand.clone(), cl.place))
        })
        .collect();
    let counter = keys.iter().position(|k| cut.c_steps.get(k.1) == Some(&true));
    keys.into_iter().nth(counter.unwrap_or(0))
}

/// What `sync_key` gives: the machine place, the source location, the fact, the source place.
type Key = (Place, usize, Cand, Place);

/// A cut point paired by value as `key_at` looks it up: its block, its address, the ways in
/// that count (`Cut::m_from`), and its key.
type KeyAt = (usize, u32, Vec<u32>, Key);

/// The key the base case goes by at the pair it is asked about, the source at `block` and the
/// binary at `pc`, arrived by `via`: that of the cut point there (found as `cut_at` finds it),
/// if that one is paired by value.  None where the pair is no such cut point: the base case
/// then goes by the first cut point's key, as it does with one loop.
///
/// Loops cut by value need not go by the same variable: of three fills chosen by a `switch`,
/// one may walk a pointer of its own where the others walk the parameter, and the first cut
/// point's key, asked at that loop, compares the binary's pointer with a variable that loop
/// never moves: no arrival of the source agrees, and the base case fails.
///
/// Which key is asked cannot prove a wrong binary.  The key is a condition on the two states
/// that the segment splits on (`Ctx::branch`): both ways are paths of the base case, the pair
/// where it holds is checked in full like any other arrival (it must be a cut point, and every
/// fact of that cut point's relation must hold there), and an input on which no arrival of the
/// source agrees ends on the source leaving the function or on the depth limit, which fails
/// the attempt.  Another key only chooses other pairs to check.
fn key_at(keys: &[KeyAt], block: usize, pc: u32, via: Option<u32>) -> Option<&Key> {
    let at = |k: &&KeyAt| k.0 == block && k.1 == pc;
    (keys.iter().filter(at))
        .find(|k| via.is_some_and(|v| k.2.contains(&v)))
        .or_else(|| keys.iter().filter(at).find(|k| k.2.is_empty()))
        .map(|k| &k.3)
}

/// Most branch decisions a path of an attempt may make (see `attempt_in`).
const DEPTH_MAX: usize = 48;

/// Did a path stop because it ran out of depth: at the branch depth limit, or at its third
/// arrival at a loop without a cut point (`c::exec::UNROLLED`), which stands for a path that
/// would have gone round that loop until the limit?  Every consumer in this module treats
/// the two alike.  Neither is a path explored to its end: no proof is ever taken from it.
fn out_of_depth(w: &str) -> bool {
    w.contains("branch depth") || w == UNROLLED
}

/// Rounds of an attempt whose steps stop at their first refutation (see `attempt_in`).
const EARLY_ROUNDS: usize = 6;

/// Most cut points an attempt may have, those added to it included (see `Lazy`), in a
/// function with few loops: see `cut_max`.
const LAZY_MAX: usize = 96;

/// Most cut points an attempt may have in a function with `loops` loops in its source, its
/// callees' included: two per loop (a cut point and a copy of its head), and `LAZY_MAX` where
/// that is more.  The limit bounds what an attempt costs: every cut point is proved as it is,
/// however many there are.
fn cut_max(loops: usize) -> usize {
    LAZY_MAX.max(2 * loops)
}

/// Rounds of an attempt in a function with few loops: see `round_max`.
const ROUNDS: usize = 60;

/// Most rounds of an attempt (see `rounds`): `ROUNDS`, and one per six cut points it may have
/// (`cut_max`: one per three loops of the source) where that is more.  A round adds the cut
/// points of the loops its paths went round without one (see `Lazy`), about ten of them, and
/// proves nothing; with a fixed limit an attempt at 600 polling loops in a row ended while
/// it was still adding them.  The limit ends an attempt whose relations keep changing; a
/// round that refutes nothing is what proves, however many came before it.
fn round_max(chains: &Chains) -> usize {
    ROUNDS.max(chains.cut_max / 6)
}

/// Call stacks with loops followed from a function whose binary has few loops: see
/// `stack_max`.
const STACKS: usize = 24;

/// Most call stacks `callee_loops` registers for the code in `range`, the function's own
/// included: three per loop of the binary (a loop the binary has inline is at most three
/// calls deep, and each call on the way takes a place), and `STACKS` where that is more.
/// Call sites of one helper are call stacks each (a polling loop inlined at forty places is
/// forty loops of the binary).  Where the binary's control flow cannot be read, its loops are
/// counted from its branches (`flow::loop_count`).  The limit bounds the work in a function
/// that calls many
/// functions with loops the binary does not have inline; it is also what a cut block's
/// number has room for (`CHAIN_SHIFT`).
fn stack_max(job: &Job, range: Code) -> usize {
    let loops = if range.is_empty() {
        0
    } else {
        flow::loop_count(job.image, range)
    };
    (1 + 3 * loops).clamp(STACKS, usize::MAX >> CHAIN_SHIFT)
}

/// May an attempt add cut points (see `Lazy`)?  Not in a trial of discovery, which only needs
/// to tell functions apart, nor where constant time is checked.
fn lazy_ok(job: &Job, chains: &Chains) -> bool {
    job.ct.is_none() && !chains.range.is_empty() && !super::trying()
}

/// Loops still needing a cut, with blocks named as in `Chains`. A cut
/// inside a nested loop can leave the enclosing loop without one
/// when the inner loop can be skipped entirely.
fn uncut_loops(job: &Job, chains: &Chains, cuts: &[Cut]) -> Vec<CLoop> {
    let p = job.prog;
    let mut out = Vec::new();
    for (k, frames) in chains.frames.iter().enumerate() {
        let Some(body) = frames.last().and_then(|f| p.funcs[f.fid as usize].body.as_ref()) else {
            continue;
        };
        for mut l in c_loops(body) {
            let id = |b: usize| b | k << CHAIN_SHIFT;
            l.cands.iter_mut().for_each(|b| *b = id(*b));
            l.inside.iter_mut().for_each(|b| *b = id(*b));
            l.head = id(l.head);
            if chains
                .unroll
                .get()
                .is_some_and(|block| l.head == block || l.cands.contains(&block))
            {
                continue;
            }
            if !cuts
                .iter()
                .any(|c| l.inside.contains(&c.c_block) && chains.enclosing.get(&c.c_block) != Some(&l.cands[0]))
            {
                out.push(l);
            }
        }
    }
    out
}

/// Cut points added while an attempt runs, at loops of the source that the cut points chosen
/// beforehand leave out.
///
/// The cut points of an attempt come from the paths explored before it, and a function with
/// many loops (an interpreter whose opcodes decode their operands in a loop of their own)
/// has more than any path explored goes round.  A path of the base case or of a step that
/// goes round such a loop is unrolled until it runs out of depth.  When the source arrived
/// at the first block of a loop without a cut point a second time on that path, the loop
/// gets one: the path is run again up to that second arrival, with the machine code up to
/// its first backward jump after the same events (as `explore_prefix` does from the entry),
/// and the cut point (that block, the address jumped back to) is built from those two
/// arrivals by `build_cut`, with its own relation guessed from them.  The round goes on to
/// find the other such loops, and the attempt starts its next round with all the cut points
/// together, the relations found so far kept.  Nothing is assumed of a cut point added: as
/// every other, its relation is checked in every base case and step that arrives at it and a
/// step is run from it, and the attempt proves the function only in a round in which every
/// path of the base case and of every step, from every cut point, arrived or left correctly
/// with nothing refuted (a round in which a cut point was added proves nothing).
///
/// Unlike those guessed from a path from the entry, a relation guessed from a path of a step
/// may mention the unknowns of that step: the state at the start of the step from cut point
/// `j` (`hv{j}`), the values of its events (named after the segment, see `Ctx::event_sym`),
/// world memory read in it.  Each is a value an execution gave it in the last segment that
/// made it, so the relation holds of the state and of those values.  A path checks the
/// relation of its arrival for every value of the unknowns that it does not make itself, and
/// with the values it gives those it makes; the step from a cut point assumes its relation
/// of whatever values its unknowns have at the start, which is right as long as the step does
/// not make any of them itself.  It does not: the cut point added has a number of its own,
/// so its step makes the unknowns of that number (`hv{id}`, segment `id + 1`, memory snapshots
/// from its own `fresh_epoch` or, keeping world memory, after the snapshot it arrived with),
/// while what its relation mentions comes from the segment of another cut point, or from
/// snapshots up to the one it arrived with.
#[derive(Default)]
struct Lazy {
    cuts: Vec<Cut>,
    /// The blocks watched for revisits and the actual cut blocks of
    /// loops given a cut point in this round.
    blocks: Vec<usize>,
    /// The copies of loop heads added in this round, and those tried in vain: (block,
    /// address, the way in).
    copies: Vec<(usize, u32, u32)>,
    /// Cut points replaced by a copy added in this round (see `Cut::retired`).
    retire: Vec<usize>,
    /// A copy of a loop head entered by given ways was added, or one retired for want of a
    /// relation, in this round.
    copied: bool,
    /// Copies retired in an earlier round for want of a relation (see `attempt_in`), which
    /// may be added again, with a relation guessed afresh.
    revive: Vec<(usize, u32, u32)>,
}

impl Lazy {
    /// Has this round found a change to the cut points (which makes it prove nothing)?
    fn pending(&self) -> bool {
        !self.cuts.is_empty() || !self.retire.is_empty()
    }

    /// The source arrived at cut block `block` after `at` branch decisions of the path
    /// `ctx.decisions` of a segment, and the binary, which had made the same calls, did not
    /// arrive at a cut address of that block but jumped back to `pc` and went round until the
    /// path ran out of depth, or left the function from there: the compiler made a copy of the
    /// loop head there (one per way into the loop, say a dispatch reached from the arms that
    /// leave the opcode's address in another register than the rest, or the exit of a loop
    /// rotated to test at its bottom, where the source still has its head's test to make).  The pair (block, pc) gets a cut point of its own,
    /// with its relation guessed from the path run again up to those two arrivals (the
    /// source's at the block, the binary's at `pc` by its jump back).  Where a cut address of
    /// the block runs straight into `pc` (`falls_into`), every path from it arrives there
    /// next with nothing done, and the new cut point replaces it (`Cut::retired`): fewer cut
    /// points only make the paths between them longer.  As every cut point added (see
    /// `Lazy`), it is only a guess, with the unknowns of its own number: the base case and
    /// every step still have to arrive at one of the cut points with its relation holding.
    /// True if one was added (now or before, in this round).
    ///
    /// Or the binary went on past its own test of the condition of the source's last branch
    /// (`CopyMiss::test`): the copy is where it went on from that test, and only the arrivals
    /// by that way count there (see `Copies of a loop head entered by jumps` in the module
    /// comment), unless it replaces a cut point as above: the address may well be one that an
    /// iteration started elsewhere reaches half-way.  Of the two places, the binary's own test
    /// is tried first.
    #[allow(clippy::too_many_arguments)]
    fn add_copy(
        &mut self,
        ctx: &mut Ctx,
        job: &Job,
        chains: &Chains,
        pre: &[T],
        (init, assume): (Option<&SegInit>, &[(usize, &Expr, bool)]),
        miss: super::CopyMiss,
        cuts: &[Cut],
    ) -> bool {
        let block = miss.block;
        // For a copied call the back edge can still be inside the body.
        // Wait for the call itself before adding a copy.
        if chains.call_copies.contains_key(&block) && miss.call.is_none() {
            return false;
        }
        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
            eprintln!("  copy miss {miss:x?}");
        }
        let call = miss.call.map(|pc| (block, miss.at, pc, pc, true));
        let back = miss.back.map(|(pc, at, from)| (block, at.max(miss.at), pc, from, true));
        let test = miss.test.map(|(pc, at, via)| (block, at.max(miss.at), pc, via, false));
        // (The binary's own loop test first: a jump back after it is one of the next
        // iteration's, and one before it may be one inside the iteration, from the code of
        // one arm to the tests another shares, where the binary has yet to make the source's
        // decisions.)
        [test, back, call]
            .into_iter()
            .flatten()
            .any(|w| self.add_copy_at(ctx, job, chains, pre, (init, assume), w, cuts))
    }

    /// `add_copy` at `pc`, the binary's arrival there after `at` branch decisions of the path,
    /// by `via` (the binary's branch on the source's last condition, or its first backward
    /// jump after the source's last event, where `every` arrival there counts).
    #[allow(clippy::too_many_arguments)]
    fn add_copy_at(
        &mut self,
        ctx: &mut Ctx,
        job: &Job,
        chains: &Chains,
        pre: &[T],
        (init, assume): (Option<&SegInit>, &[(usize, &Expr, bool)]),
        (block, at, pc, via, every): (usize, usize, u32, u32, bool),
        cuts: &[Cut],
    ) -> bool {
        // (Each way into a copy has a cut point of its own, with its own relation: the
        // binary may keep the source's state in another way on each, as where the arms of a
        // state machine each jump to the loop's test with the state in a register of their
        // own choosing.)
        let takes = |c: &Cut| c.c_block == block && c.m_pc == pc && (c.m_from.is_empty() || c.m_from.contains(&via));
        // A pending cut for every entry to this address may already end
        // the path before it needs a copy. Rerun the path with that cut
        // in force before guessing a second source block for the same PC.
        if self
            .cuts
            .iter()
            .any(|c| takes(c) || (c.m_pc == pc && c.m_from.is_empty()))
        {
            return true;
        }
        if self.copies.contains(&(block, pc, via))
            || cuts
                .iter()
                .any(|c| takes(c) && (!c.retired || !self.revive.contains(&(block, pc, via))))
            || at > ctx.decisions.len()
            || !chains.room(cuts.len() + self.cuts.len())
        {
            return false;
        }
        self.copies.push((block, pc, via));
        // The path again up to the source's arrival, with the binary up to its jump back to
        // `pc`: the two arrivals the relation is guessed from.
        let saved = std::mem::take(&mut ctx.decisions);
        ctx.decisions = saved[..at].to_vec();
        ctx.limits.max_depth = at;
        ctx.restart(pre);
        let gate = init
            .filter(|s| !chains.helpers.is_empty() && s.c_block == block && via > pc && s.m_pc < pc)
            .and_then(|s| cmp_gate(job, s.m_pc, pc));
        let every = every && gate.is_none();
        let incoming = [(pc, vec![via])];
        let ctl = SegCtl {
            chains: &chains.sites,
            init,
            assume: assume.to_vec(),
            c_cuts: &[block],
            m_cuts: &[pc],
            // A cut that will accept every entry needs the first visits on both sides.
            m_from: if every { &[] } else { &incoming },
            stop: 1,
            m_stop: 1,
            prefix: Some(block),
            to_cut: true,
            ..Default::default()
        };
        let end = run_seg(ctx, job, &ctl);
        ctx.decisions = saved;
        let debug = std::env::var_os("CVERIF_DEBUG_LOOPS").is_some();
        let ex = match end {
            Ok(end) if end.cut == Some((block, pc)) => {
                let mut known = ctx.pc.clone();
                let pc_len = known.len();
                known.extend_from_slice(&ctx.ub);
                Explored {
                    c: end.cx.cut_snaps.into_iter().rev().take(1).collect(),
                    m: end.m.cut_snaps.into_iter().rev().take(1).collect(),
                    m_lits: Vec::new(),
                    c_known: 0,
                    env: None,
                    back: vec![pc],
                    pc_len,
                    known,
                    bound: end.bound,
                    bound_dyn: end.bound_dyn,
                    model: ctx.ub.iter().filter(|u| ctx.model.contains(u)).copied().collect(),
                    asked: Default::default(),
                    others: Vec::new(),
                    alt: None,
                }
            }
            e => {
                if debug {
                    eprintln!(
                        "  no copy of the loop head at ({block:x}, {pc:#x}): {:?}",
                        e.map(|end| end.cut)
                    );
                }
                return false;
            }
        };
        // (Where the cut address of the block runs straight into the copy, every path from it
        // arrives there with nothing done: the copy replaces it.)
        let old: Vec<usize> = (0..cuts.len())
            .filter(|&j| cuts[j].c_block == block && !cuts[j].retired && falls_into(ctx, job, cuts[j].m_pc, pc))
            .collect();
        let group: Vec<u32> = Vec::new();
        let pair = Pair {
            block,
            pc,
            lead: 1,
            ratio: 1,
            sync: false,
        };
        let id = cuts.len() + self.cuts.len();
        let Some(mut cut) = build_cut(ctx, job, chains, &ex, id, pair, &group) else {
            if debug {
                let m: Vec<(u32, u32)> = ex.m.iter().map(|s| (s.pc, s.nev)).collect();
                eprintln!("  no copy of the loop head at ({block:x}, {pc:#x}): no relation (binary {m:x?})");
            }
            return false;
        };
        // (A copy that replaces a cut point running straight into it counts every arrival, as
        // that cut point did; so does the target of a jump back, a loop head of the binary's.)
        if old.is_empty() && !every {
            cut.m_from = vec![via];
        }
        if let Some((reg, val)) = gate
            && let Some(sibling) = cuts
                .iter()
                .find(|c| c.c_block == block && Some(c.m_pc) == init.map(|s| s.m_pc))
            && sibling
                .m_locs
                .iter()
                .map(|l| l.place)
                .eq(cut.m_locs.iter().map(|l| l.place))
            && sibling
                .c_locs
                .iter()
                .map(|l| l.place)
                .eq(cut.c_locs.iter().map(|l| l.place))
            && sibling.dyns.is_empty()
        {
            cut.exprs = sibling.exprs.clone();
            cut.caller_begin = sibling.caller_begin;
            cut.m_locs.clone_from(&sibling.m_locs);
            if let Some(i) = cut.m_locs.iter().position(|l| l.place == Place::Reg(reg)) {
                cut.vfacts.push(VFact::Low(VRef::M(i), u32::MAX as u64, val));
            }
        }
        // (What the binary knows of the next characters at the copy, as guesses: see
        // `deref_facts`.)
        if let Some((_, body)) = chains.body(job.prog, block) {
            let inner = cut.frames.len() - 1;
            for (e, w) in deref_facts(job.prog, body) {
                cut.facts.push((e, w, inner));
            }
        }
        if debug {
            eprintln!("  cut point {id} to add at ({block:x}, {pc:#x}) by {via:#x}, a copy of the loop head");
            show_cut(ctx, &cut);
        }
        self.cuts.push(cut);
        self.retire.extend(old);
        // (A jump back's target counts every arrival, as a loop head found by exploring
        // does: no arrival passed it.)
        self.copied |= !every;
        true
    }

    /// In a round whose segments end where the binary has made the source's decisions
    /// (`SegCtl::dyn_copies`), the binary's arrival at `pc` by `via` with the source at
    /// `block`, where no cut point is: the copy (block, pc, via) gets one, its relation
    /// guessed from that arrival (`end`), with what the binary may know of the next
    /// characters (`deref_facts`) among the guesses.  As every cut point added (see `Lazy`),
    /// only a guess, with the unknowns of its own number.  True if one was added (now or
    /// before, in this round).
    #[allow(clippy::too_many_arguments)]
    fn add_dyn(
        &mut self,
        ctx: &mut Ctx,
        job: &Job,
        chains: &Chains,
        end: SegEnd,
        (block, pc, via): (usize, u32, u32),
        cuts: &[Cut],
    ) -> bool {
        let takes = |c: &Cut| c.c_block == block && c.m_pc == pc && c.m_from.contains(&via);
        if self.cuts.iter().any(takes) {
            return true;
        }
        if !chains.room(cuts.len() + self.cuts.len()) {
            return false;
        }
        let mut known = ctx.pc.clone();
        let pc_len = known.len();
        known.extend_from_slice(&ctx.ub);
        let ex = Explored {
            c: end.cx.cut_snaps.into_iter().rev().take(1).collect(),
            m: end.m.cut_snaps.into_iter().rev().take(1).collect(),
            m_lits: Vec::new(),
            c_known: 0,
            env: None,
            back: vec![pc],
            pc_len,
            known,
            bound: end.bound,
            bound_dyn: end.bound_dyn,
            model: ctx.ub.iter().filter(|u| ctx.model.contains(u)).copied().collect(),
            asked: Default::default(),
            others: Vec::new(),
            alt: None,
        };
        let pair = Pair {
            block,
            pc,
            lead: 1,
            ratio: 1,
            sync: false,
        };
        let id = cuts.len() + self.cuts.len();
        let debug = std::env::var_os("CVERIF_DEBUG_LOOPS").is_some();
        let Some(mut cut) = build_cut(ctx, job, chains, &ex, id, pair, &[]) else {
            if debug {
                eprintln!("  no copy of the loop head at ({block:x}, {pc:#x}) by {via:#x}: no relation");
            }
            return false;
        };
        cut.m_from = vec![via];
        if let Some((_, body)) = chains.body(job.prog, block) {
            let inner = cut.frames.len() - 1;
            for (e, w) in deref_facts(job.prog, body) {
                cut.facts.push((e, w, inner));
            }
        }
        if debug {
            eprintln!(
                "  cut point {id} to add at ({block:x}, {pc:#x}) by {via:#x}, where the binary made the decisions"
            );
            show_cut(ctx, &cut);
        }
        self.cuts.push(cut);
        true
    }

    /// The source arrived a second time at the first block of loop `l`, which has no cut point,
    /// after `at` branch decisions of the path `ctx.decisions` of a segment started from `init`
    /// (the base case if None) with `assume`.  True if the loop has a cut point added in this
    /// round (now or before).
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        ctx: &mut Ctx,
        job: &Job,
        chains: &Chains,
        pre: &[T],
        (init, assume): (Option<&SegInit>, &[(usize, &Expr, bool)]),
        (l, at): (&CLoop, usize),
        cuts: &[Cut],
    ) -> bool {
        let block = l.cands[0];
        if self.blocks.contains(&block) {
            return true;
        }
        if at > ctx.decisions.len() || !chains.room(cuts.len() + self.cuts.len()) {
            return false;
        }
        let saved = std::mem::take(&mut ctx.decisions);
        // The prefix runs the source to its second arrival at the first candidate block, and
        // where the binary cannot be stopped after the same events there (the block follows a
        // call the binary's loop head comes before, as at the head of a loop made of tail
        // calls, whose test calls a function), to its second arrival at the head.
        let mut ex = None;
        let stops = if l.head == block {
            vec![block]
        } else {
            vec![block, l.head]
        };
        let mut watch = l.cands.clone();
        let outer = chains.enclosing.get(&block).copied().filter(|&b| {
            cuts.len() + self.cuts.len() + 1 < chains.cut_max && !cuts.iter().chain(&self.cuts).any(|c| c.c_block == b)
        });
        let extra: Vec<_> = outer
            .into_iter()
            .chain([block])
            .filter_map(|b| chains.call_copies.get(&b))
            .flatten()
            .copied()
            .collect();
        let mut extra = extra;
        // One prefix can traverse several scans. Sample all their
        // source bodies and the binary headers in traversal order.
        let mut family = Vec::new();
        let mut headers = BTreeSet::new();
        if let Some(&(parent, _)) = chains.helpers.get(&cut_chain(block))
            && let Some((_, body)) = chains.body(job.prog, block)
            && let nested = c_loops(body)
            && nested.len() >= 3
        {
            family.push(parent);
            family.extend(nested.iter().map(|l| (block & !BLOCK_MASK) | l.cands[0]));
            watch.extend(family.iter().copied());
            headers = rotated_headers(job, chains);

            extra.extend(headers.iter().copied());
        }
        extra.extend(chains.guard_headers.iter().copied());
        watch.extend(outer);
        let mut used = block;
        for stop in stops {
            ctx.decisions = saved[..at].to_vec();
            ex = explore_from(ctx, job, chains, pre, (init, assume), &watch, stop, &extra);
            if ex.is_some() {
                used = stop;
                break;
            }
        }
        ctx.decisions = saved;
        let debug = std::env::var_os("CVERIF_DEBUG_LOOPS").is_some();
        let Some(ex) = ex else {
            if debug {
                eprintln!("  no cut point at {block:x}: no path prefix");
            }
            return false;
        };
        if debug {
            let c: Vec<(usize, u32)> = ex.c.iter().map(|s| (s.block, s.nev)).collect();
            let m: Vec<(u32, u32)> = ex.m.iter().map(|s| (s.pc, s.nev)).collect();
            eprintln!(
                "  path prefix to {block:x}: source {c:x?}, binary {m:x?}, back {:x?}",
                ex.back
            );
        }
        // A block of the loop and an address of the binary that the two sides arrive at with
        // the same calls made, each time: best an address the binary jumped back to (the
        // last one first), with two arrivals seen to guess the relation from (`best_pair`).
        // (Of the blocks that every cycle of the loop goes through, if there are any, as where
        // the plans are made from path prefixes (`prefix_plan`): a block some cycle avoids,
        // one side of a test in the body, is reached on the path at the same point as the
        // join after it, but an execution that goes round the other way arrives at the
        // binary's address, a join of its own, without arriving there.  MicroPython's
        // `goto generic_binary_op`, where a type's `binary_op` that gives nothing and a type
        // without one go on to the same test.  Only the order in which pairings are tried.)
        let whole: Vec<usize> = (l.cands.iter().copied())
            .filter(|&b| cycles_cut(job, chains, l, &[b]))
            .collect();
        let first = if whole.is_empty() { &l.cands } else { &whole };
        let taken = |b: usize, pc: u32| (cuts.iter().chain(&self.cuts)).any(|c| c.c_block == b && c.m_pc == pc);
        let Some((_, original)) = best_pair(&ex, first, 1, false, &taken) else {
            if debug {
                eprintln!("  no cut point at {block:x}: no address arrived at with the same calls made");
            }
            return false;
        };
        let original = inline_pair(chains, l, &ex, &taken).unwrap_or(original);
        // A case in a peeled dispatch can pass through the outer
        // header on its way to an inner loop. Prefer the next header
        // or the first repeated address with the body's event count.
        let nested = cuts
            .first()
            .is_some_and(|c| c.lead == 2 && chains.guarded_dispatch.contains(&c.c_block));
        let original = if nested && l.cands.get(1) == Some(&l.head) {
            let mut headers = flow::loop_headers(job.image, chains.range);
            let mut seen = BTreeSet::new();
            for snap in &ex.m {
                if !seen.insert(snap.pc) {
                    headers.insert(snap.pc);
                }
            }
            let first = ex.c.iter().find(|c| c.block == block);
            ex.m.iter()
                .enumerate()
                .skip(1)
                .find(|(_, m)| headers.contains(&m.pc) && first.is_some_and(|c| c.nev == m.nev) && !taken(block, m.pc))
                .map(|(_, m)| Pair {
                    block,
                    pc: m.pc,
                    ..original
                })
                .unwrap_or(original)
        } else {
            original
        };
        // When the initial guard of a continuous loop is duplicated,
        // the first common instruction can follow the guard.
        let original = if nested
            && block == l.head
            && original.block == block
            && !ex.back.contains(&original.pc)
            && ex.m.iter().filter(|m| m.pc == original.pc).count() > 1
            && let Some(c) = ex.c.iter().find(|c| c.block != block && l.cands.contains(&c.block))
        {
            Pair {
                block: c.block,
                ..original
            }
        } else {
            original
        };
        // Match a call in a loop body with the same event count.
        // Other copies are found on demand by add_copy.
        let call = |b| {
            let pcs = chains.call_copies.get(&b)?;
            let c = ex.c.iter().find(|c| c.block == b)?;
            let m =
                ex.m.iter()
                    .find(|m| m.nev == c.nev && pcs.contains(&m.pc) && !taken(b, m.pc))?;
            Some(Pair {
                block: b,
                pc: m.pc,
                ..original
            })
        };
        let original = call(block).unwrap_or(original);
        // A short prefix can enter two rotated loops but only repeat
        // the inner one. Cutting it alone hides the outer loop from
        // uncut_loops. Match both bodies to distinct machine headers,
        // in order, and prove the two steps in the same attempt.
        let mut original = original;
        // A path through adjacent scans can skip the first body and
        // repeat the next. If that header is already paired, try the
        // unclaimed guard reached with the same calls as the source.
        if !chains.guard_headers.is_empty() {
            let paired = |pc| cuts.iter().chain(&self.cuts).any(|c| c.m_pc == pc);
            if paired(original.pc)
                && let Some(m) = ex
                    .m
                    .iter()
                    .find(|m| chains.guard_headers.contains(&m.pc) && !paired(m.pc) && same_calls(&ex, l.head, m.pc))
            {
                original.pc = m.pc;
                original.block = l.head;
            }
        }
        let mut more = Vec::new();
        if !family.is_empty() {
            let mut pcs = Vec::new();
            let mut bs = Vec::new();
            for m in &ex.m {
                if headers.contains(&m.pc) && !pcs.contains(&m.pc) {
                    pcs.push(m.pc)
                }
            }
            for c in &ex.c {
                if family.contains(&c.block) && !bs.contains(&c.block) {
                    bs.push(c.block)
                }
            }

            for (b, pc) in bs.into_iter().zip(pcs) {
                if b != block && cut_chain(b) == cut_chain(block) && innermost(job, chains, l) {
                    continue;
                }
                if b == block {
                    original.block = b;
                    original.pc = pc;
                } else if !cuts.iter().chain(&self.cuts).any(|c| c.c_block == b) {
                    more.push((b, pc));
                }
            }
        } else if !chains.helpers.is_empty()
            && cut_chain(block) != 0
            && l.cands.len() > 2
            && ex.back.len() == 1
            && same_calls(&ex, block, ex.back[0])
        {
            original.block = block;
            original.pc = ex.back[0];
        }
        let enclosing = outer.and_then(|parent| {
            if let Some(p) = call(parent) {
                return build_cut(ctx, job, chains, &ex, cuts.len() + self.cuts.len() + 1, p, &[]);
            }
            let c = ex.c.iter().find(|c| c.block == parent)?;
            let headers = flow::loop_headers(job.image, chains.range);
            let m =
                ex.m.iter()
                    .take_while(|m| m.pc != original.pc)
                    .filter(|m| m.nev == c.nev && headers.contains(&m.pc))
                    .last()?;
            if !headers.contains(&original.pc)
                || !same_calls(&ex, block, original.pc)
                || !same_calls(&ex, parent, m.pc)
                || taken(parent, m.pc)
            {
                return None;
            }
            let p = Pair {
                block: parent,
                pc: m.pc,
                lead: 1,
                ratio: 1,
                sync: false,
            };
            build_cut(ctx, job, chains, &ex, cuts.len() + self.cuts.len() + 1, p, &[])
        });
        // The outer header may only be reached after leaving this
        // inner loop. Pair the backward target with the inner body
        // here and keep watching for the outer loop in the next round.
        let original = if enclosing.is_some()
            || (outer.is_some()
                && ex.back.contains(&original.pc)
                && first.contains(&block)
                && !taken(block, original.pc)
                && same_calls(&ex, block, original.pc))
        {
            Pair { block, ..original }
        } else {
            original
        };
        // A rotated machine loop enters by testing at the bottom. The backward
        // target has already passed that test, so try the source's body there.
        // If an indirect dispatch prevents reconstructing the graph, a
        // sampled conditional back edge can still suggest a loop header.
        // Prefer the graph when it already identifies the natural loops.
        let repeated = chains.dispatch
            && ex.m.iter().any(|s| {
                s.pc == original.pc && s.via.is_some_and(|a| flow::conditional_back(job.image, a, original.pc))
            })
            && flow::loop_headers(job.image, chains.range).is_empty();
        let rotated = if original.block == l.head
            && l.cands.get(1) == Some(&l.head)
            && first.contains(&block)
            && !taken(block, original.pc)
            && same_calls(&ex, block, original.pc)
            && ex.back.contains(&original.pc)
            && let Some(i) = ex.m.iter().position(|s| s.pc == original.pc).filter(|&i| i > 0)
            && ex.m[i - 1].nev == ex.m[i].nev
            && (flow::branches_to_body(job.image, ex.m[i - 1].pc, original.pc)
                || (!chains.call_copies.is_empty() && ex.m[i - 1].pc > original.pc)
                || (chains.dispatch
                    && cut_chain(block) == 0
                    && (repeated || flow::loop_headers(job.image, chains.range).contains(&original.pc))))
        {
            Some(Pair { block, ..original })
        } else {
            None
        };
        // An inlined do-while loop starts before the first test. Pair
        // its head with the address the first iteration jumps to.
        let body_pc = |pc| {
            let first = ex.m.iter().position(|s| s.pc == pc)?;
            ex.m[..first]
                .iter()
                .map(|s| s.pc)
                .find(|&a| a > pc && a - pc <= 16)
                .filter(|_| ex.back.contains(&pc))
        };
        let entering = if cut_chain(block) != 0
            && original.block == l.head
            && (chains.dispatch || l.cands.first() == Some(&l.head))
        {
            body_pc(original.pc)
                .filter(|&pc| same_calls(&ex, l.head, pc) && !taken(l.head, pc))
                .map(|pc| Pair { pc, ..original })
        } else {
            None
        };
        let peeled = (first.contains(&block)
            && !taken(block, original.pc)
            && ex.back.contains(&original.pc)
            && peeled_store(&ex, block, original.pc))
        .then_some(Pair {
            block,
            lead: 2,
            ..original
        });
        // A decoder with its first byte peeled off: the source reaches
        // the increment after that byte, the binary its backward target.
        // For an inlined loop a backward jump may instead target an arm
        // of the body. Use the preceding repeated address if both paths
        // through the sampled iteration pass it.
        let after_test = if repeated
            && original.block == l.head
            && block == l.head
            && l.cands.len() == 3
            && let Some(&inc) = l.cands.get(1)
            && ex.c.iter().any(|s| s.block == inc)
            && !taken(inc, original.pc)
            && same_calls(&ex, inc, original.pc)
        {
            Some(Pair { block: inc, ..original })
        } else if repeated
            && cut_chain(block) != 0
            && original.block == l.head
            && let Some(i) = ex.m.iter().position(|s| s.pc == original.pc)
            && let Some(prev) = ex.m[..i].last()
            && prev.pc > original.pc
            && ex.m[i + 1..].iter().any(|s| s.pc == prev.pc)
            && same_calls(&ex, block, prev.pc)
            && !taken(block, prev.pc)
        {
            Some(Pair {
                block,
                pc: prev.pc,
                ..original
            })
        } else {
            None
        };
        let id = cuts.len() + self.cuts.len();
        // What the size limit of objects says about the loop (`size_assumption`), assumed at
        // the start of the step from every cut point of it added here, as the plans' cut
        // points get it (see `prove_loops`).  A loop inside a followed callee gets its cut
        // point only here (the copy loop of `mp_obj_new_tuple` inline, the binary comparing
        // pointers where the source compares `i < n`).  It holds at every point of the loop
        // in an execution without undefined behaviour, so assuming it is sound wherever the
        // cut block is in the loop, which every pairing made here has.
        let size = size_assumption(job, chains, l);
        let sized = |mut c: Cut| {
            if let Some(a) = &size
                && l.inside.contains(&c.c_block)
            {
                c.assumed.push(a.clone());
            }
            // A following loop may use the count to compute
            // an end pointer. Try the bound on the count alone,
            // again subject to every base and step check.
            if nested {
                for prev in cuts {
                    for &fact in &prev.vfacts {
                        if let VFact::SumAtMost(VRef::C(i), _, max) = fact
                            && let Some(j) = c.c_locs.iter().position(|l| l.place == prev.c_locs[i].place)
                            && c.m_locs.iter().any(|l| l.cands.iter().any(|cand| cand_reads(cand, j)))
                        {
                            let bound = VFact::AtMost(VRef::C(j), max);
                            if !c.vfacts.contains(&bound) {
                                c.vfacts.push(bound);
                            }
                        }
                    }
                }
            }
            c
        };
        let Some((pair, cut)) = after_test
            .into_iter()
            .chain(peeled)
            .chain(rotated)
            .chain(entering)
            .chain([original])
            .find_map(|pair| {
                build_cut(ctx, job, chains, &ex, id, pair, &[])
                    .map(sized)
                    .map(|cut| (pair, cut))
            })
        else {
            if debug {
                let Pair { block: b, pc, .. } = original;
                eprintln!("  no cut point at {block:x}: no relation at ({b:x}, {pc:#x})");
            }
            return false;
        };
        let (b, pc) = (pair.block, pair.pc);
        if original != pair
            && chains.alternates.borrow().len() < ALTERNATES
            && let Some(c) = build_cut(ctx, job, chains, &ex, id, original, &[])
        {
            chains.alternates.borrow_mut().push((ctx.seg, sized(c)));
        }
        if debug {
            eprintln!("  cut point {id} to add at ({b:x}, {pc:#x})");
            show_cut(ctx, &cut);
        }
        // An address some cycle of the binary's loop avoids (a smaller loop inside, see
        // `flow`): the loop is paired with an address every cycle passes, if the path arrives
        // there as often with the same calls made, and the pairing above is kept as an
        // alternative.  (Only the order in which pairings are tried.)
        let cut = match self.through_every_cycle(
            ctx,
            job,
            chains,
            pre,
            (init, assume),
            (l, at, used),
            (first, pc, id),
            cuts,
        ) {
            Some(c) => {
                if chains.alternates.borrow().len() < ALTERNATES {
                    chains.alternates.borrow_mut().push((ctx.seg, cut));
                }
                sized(c)
            }
            None => cut,
        };
        // A loop the binary enters by jumping over its test to the body, which lies after the
        // test (`b body; test: ...; body: ...; bne test`): the body's first address, paired
        // with the first candidate block the source arrives at as often with the same calls
        // made (the block a true condition leads to, whose branch the relation then knows).
        // Another pairing of the same loop, kept as an alternative to try if the attempt fails
        // (see `Chains::alternates`): checked like every cut point, never assumed.
        if let Some(body_pc) = body_pc(pc)
            && chains.alternates.borrow().len() < ALTERNATES
            && let Some(&b2) = l
                .cands
                .iter()
                .find(|&&c| same_calls(&ex, c, body_pc) && !taken(c, body_pc))
            && let Some(c) = build_cut(
                ctx,
                job,
                chains,
                &ex,
                id,
                Pair {
                    block: b2,
                    pc: body_pc,
                    ..pair
                },
                &[],
            )
        {
            if debug {
                eprintln!("  alternative cut point at ({b2:x}, {body_pc:#x}), the body of a loop entered there");
                show_cut(ctx, &c);
            }
            chains.alternates.borrow_mut().push((ctx.seg, sized(c)));
        }
        // The pairing the first arrivals favour may be the wrong one (the source's loop test
        // at the head where the binary tests at the bottom of the body and jumps back to its
        // start, so that the source arrives at the head once more than the binary arrives at
        // the address): the first block in the order of the candidates is kept, to be tried
        // if the attempt fails (see `Chains::alternates`).
        let alt = best_pair(&ex, &l.cands, 1, true, &taken).map(|x| x.1);
        if let Some(alt) = alt
            && (alt.block, alt.pc) != (b, pc)
            && chains.alternates.borrow().len() < ALTERNATES
            && let Some(c) = build_cut(ctx, job, chains, &ex, id, alt, &[])
        {
            if debug {
                eprintln!("  alternative cut point at ({:x}, {:#x})", alt.block, alt.pc);
            }
            chains.alternates.borrow_mut().push((ctx.seg, sized(c)));
        }
        // Where the two pairings differ in both the block and the address, each may have
        // matched the source's test with the binary's body or the other way round: a loop
        // the binary enters by jumping to its test at the bottom (`b test; body: ...; test:
        // cmp; bhi body`, the binary search of MicroPython's `qstr_find_strn`) has the
        // source's test block arrive once more than the body's first address when the loop
        // is entered, and the pairing favoured by the jumps back pairs the source's test with
        // that body.  The crossed pairings (the source's block of the one with the binary's
        // address of the other) are kept as alternatives too, where the path shows the same
        // calls made at each of their arrivals: checked like every cut point, never assumed.
        if let Some(alt) = alt
            && alt.block != b
            && alt.pc != pc
        {
            for (cb, cpc) in [(b, alt.pc), (alt.block, pc)] {
                if chains.alternates.borrow().len() >= ALTERNATES || taken(cb, cpc) || !same_calls(&ex, cb, cpc) {
                    continue;
                }
                let p = Pair {
                    block: cb,
                    pc: cpc,
                    ..pair
                };
                if let Some(c) = build_cut(ctx, job, chains, &ex, id, p, &[]) {
                    if debug {
                        eprintln!("  crossed alternative cut point at ({cb:x}, {cpc:#x})");
                    }
                    chains.alternates.borrow_mut().push((ctx.seg, sized(c)));
                }
            }
        }
        // The prefix ending also where the binary jumps back to code it has not run that
        // closes a cycle (the test of a loop the binary enters at its test, at the bottom:
        // `b test; body: ...; test: ...; bne body`), where that gives another pairing: kept
        // as an alternative, tried first if the attempt fails (see `Chains::alternates`),
        // checked like every cut point, never assumed.
        if chains.alternates.borrow().len() < ALTERNATES {
            let saved = std::mem::take(&mut ctx.decisions);
            ctx.decisions = saved[..at].to_vec();
            let ex2 = explore_from_by(ctx, job, chains, pre, (init, assume), &l.cands, used, &[], Halt::Cycles);
            ctx.decisions = saved;
            let differs = |e: &Explored| e.m.len() != ex.m.len() || e.m.iter().zip(&ex.m).any(|(x, y)| x.pc != y.pc);
            if let Some(ex2) = ex2.filter(differs)
                && let Some((_, p2)) = best_pair(&ex2, first, 1, false, &taken)
                && (p2.block, p2.pc) != (b, pc)
                && let Some(c) = build_cut(ctx, job, chains, &ex2, id, p2, &[])
            {
                if debug {
                    eprintln!(
                        "  alternative cut point at ({:x}, {:#x}), from a prefix ending at a closed cycle",
                        p2.block, p2.pc
                    );
                }
                chains.alternates.borrow_mut().insert(0, (ctx.seg, sized(c)));
            }
        }
        let mut cut = cut;
        for (b, pc) in more {
            if let Some(cut) = build_cut(
                ctx,
                job,
                chains,
                &ex,
                cuts.len() + self.cuts.len(),
                Pair { block: b, pc, ..pair },
                &[],
            ) {
                self.blocks.push(b);
                self.cuts.push(cut);
            }
        }
        cut.id = cuts.len() + self.cuts.len();
        self.blocks.push(block);
        // A loop watched at its body may be cut at its test. Defer a
        // path that returns to that test too, even if it leaves the loop
        // there. Otherwise the prefix for a later loop can still end at
        // this one's back edge and give both loops the same address.
        if cut.c_block != block {
            self.blocks.push(cut.c_block);
        }
        // A duplicated test after the inner loop can reuse that
        // loop's base, count and end registers. Try those relations
        // on the second copy, checking all arrivals as usual.
        if !family.is_empty()
            && let Some(other) = ex.m.iter().find(|s| {
                s.pc > pc.saturating_add(6)
                    && job.image.read(pc, 6).is_some()
                    && job.image.read(pc, 6) == job.image.read(s.pc, 6)
            })
        {
            let mut dup = cut.clone();
            dup.id = cuts.len() + self.cuts.len() + 1;
            dup.m_pc = other.pc;
            if let Some(child) = self
                .cuts
                .iter()
                .find(|c| l.inside.contains(&c.c_block) && c.c_block != block)
            {
                let delta = dup.exprs.len();
                let found = std::rc::Rc::make_mut(&mut dup.exprs);
                found.extend(child.exprs.iter().cloned());
                dup.caller_begin = found.len();
                let d = ctx.tm.konst(32, 0);
                for (i, loc) in child.m_locs.iter().enumerate().take(15) {
                    if !matches!(loc.place, Place::Reg(_)) || i >= dup.m_locs.len() || loc.place != dup.m_locs[i].place
                    {
                        continue;
                    }
                    for c in &loc.cands {
                        if let &Cand::LinE(j, k, Some((Base::Expr(base), false)), off) = c
                            && off == d
                            && matches!(k, 2 | 4 | 8)
                            && child.m_locs.iter().any(|l| {
                                matches!(l.place, Place::Reg(_))
                                    && l.cands.iter().any(|c| matches!(c,Cand::Val(x,View::Same) if *x==base))
                            })
                        {
                            dup.m_locs[i].cands.push(Cand::LinE(
                                j + delta,
                                k,
                                Some((Base::Expr(base + delta), false)),
                                off,
                            ));
                            for (r, v) in child.m_locs.iter().enumerate().take(15) {
                                if !matches!(v.place, Place::Reg(_))
                                    || r >= dup.m_locs.len()
                                    || v.place != dup.m_locs[r].place
                                {
                                    continue;
                                }
                                if v.cands.iter().any(|c| matches!(c,Cand::Val(x,View::Same) if *x==base)) {
                                    dup.m_locs[r].cands.push(Cand::Val(base + delta, View::Same));
                                }
                                if v.cands.iter().any(|c| matches!(c,Cand::Val(x,View::Same) if *x==j)) {
                                    dup.vfacts.push(VFact::NonZero(VRef::M(r)));
                                }
                            }
                        }
                    }
                }
            }
            self.cuts.push(cut);
            self.cuts.push(dup);
        } else {
            self.cuts.push(cut);
        }
        if let Some(mut c) = enclosing {
            c.id = cuts.len() + self.cuts.len();
            self.blocks.push(c.c_block);
            self.cuts.push(c);
        }
        true
    }
}

impl Lazy {
    /// Where the binary's loop at `pc` has a smaller loop inside that avoids `pc` (see
    /// `flow`), and the source's loop `l` has none: the cut point at an address of the
    /// binary's loop that every cycle passes, from the same path prefix watched there too.
    #[allow(clippy::too_many_arguments)]
    fn through_every_cycle(
        &self,
        ctx: &mut Ctx,
        job: &Job,
        chains: &Chains,
        pre: &[T],
        (init, assume): (Option<&SegInit>, &[(usize, &Expr, bool)]),
        (l, at, stop): (&CLoop, usize, usize),
        (first, pc, id): (&[usize], u32, usize),
        cuts: &[Cut],
    ) -> Option<Cut> {
        if !innermost(job, chains, l) {
            return None;
        }
        let heads = flow::cycle_cut(job.image, chains.range, pc);
        if heads.is_empty() {
            return None;
        }
        // The relation is guessed from two arrivals at the address.  Best where the binary
        // went round its smaller loop between them, the source round its loop without an
        // event (a slot skipped): then the variables the two loops move apart (the index, and
        // the cursor that only a slot found moves) are told apart.  So the path prefix again
        // with one of its last decisions the other way, a few times, until one does that; or
        // failing that, one with two arrivals at the address at least.
        let arrivals = |ex: &Explored| {
            let m: Vec<u32> = ex.m.iter().filter(|s| heads.contains(&s.pc)).map(|s| s.nev).collect();
            let skip = m.windows(2).any(|w| w[0] == w[1])
                && first.iter().any(|&b| {
                    let c: Vec<u32> = ex.c.iter().filter(|s| s.block == b).map(|s| s.nev).collect();
                    c.windows(2).any(|w| w[0] == w[1])
                });
            (m.len() >= 2, skip)
        };
        let saved = std::mem::take(&mut ctx.decisions);
        ctx.decisions = saved[..at].to_vec();
        let mut ex = explore_from(ctx, job, chains, pre, (init, assume), &l.cands, stop, &heads);
        let path = ctx.decisions[..ctx.pos.min(ctx.decisions.len())].to_vec();
        let mut best = ex.as_ref().map(arrivals);
        for p in (0..path.len()).rev().take(FLIPS) {
            if best.is_some_and(|b| b.1) || ctx.check_deadline().is_err() {
                break;
            }
            ctx.decisions = path[..=p].to_vec();
            ctx.decisions[p] = !path[p];
            let ex2 = explore_from(ctx, job, chains, pre, (init, assume), &l.cands, stop, &heads);
            if let Some(ex2) = ex2 {
                let a = arrivals(&ex2);
                if best.is_none_or(|b| a > b) {
                    best = Some(a);
                    ex = Some(ex2);
                }
            }
        }
        ctx.decisions = saved;
        let ex = ex?;
        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
            let c: Vec<(usize, u32)> = ex.c.iter().map(|s| (s.block, s.nev)).collect();
            let m: Vec<(u32, u32)> = ex.m.iter().map(|s| (s.pc, s.nev)).collect();
            eprintln!("  path prefix to {stop:x} watching {heads:x?}: source {c:x?}, binary {m:x?}");
        }
        let taken = |b: usize, a: u32| {
            !heads.contains(&a) || (cuts.iter().chain(&self.cuts)).any(|c| c.c_block == b && c.m_pc == a)
        };
        // (The first candidate block in their order first, the block the source's test leads
        // into: the binary's smaller loop goes round the body without the test.  The block
        // the two sides arrive at soonest after, the head, is kept as an alternative.)
        let (_, pair) = best_pair(&ex, first, 1, true, &taken)?;
        let cut = build_cut(ctx, job, chains, &ex, id, pair, &[])?;
        let debug = std::env::var_os("CVERIF_DEBUG_LOOPS").is_some();
        if debug {
            eprintln!(
                "  cut point {id} to add at ({:x}, {:#x}) instead, an address every cycle of the binary's loop passes",
                pair.block, pair.pc
            );
            show_cut(ctx, &cut);
        }
        if let Some((_, alt)) = best_pair(&ex, first, 1, false, &taken)
            && alt.block != pair.block
            && chains.alternates.borrow().len() < ALTERNATES
            && let Some(c) = build_cut(ctx, job, chains, &ex, id, alt, &[])
        {
            if debug {
                eprintln!("  alternative cut point at ({:x}, {:#x})", alt.block, alt.pc);
            }
            chains.alternates.borrow_mut().push((ctx.seg, c));
        }
        Some(cut)
    }
}

/// Is the source's loop `l` free of other loops: none of its function inside it, none of a
/// function it calls that the source follows?
fn innermost(job: &Job, chains: &Chains, l: &CLoop) -> bool {
    let k = cut_chain(l.head);
    let Some((_, body)) = chains.body(job.prog, l.head) else {
        return false;
    };
    let local = l.local();
    if !local.innermost(&c_loops(body)) {
        return false;
    }
    let Some(sites) = chains.sites.get(k) else {
        return false;
    };
    !chains
        .sites
        .iter()
        .any(|s| s.len() > sites.len() && s.starts_with(sites) && local.inside.contains(&s[sites.len()].block))
}

/// A source variable that is a constant at the first arrival seen and another at the second
/// (a counter that starts at zero), where the binary's location is no constant at either but
/// moves too: a term the path pins to the counter (gcc keeps the index of a loop in a
/// register it had cleared for another purpose, `ands r4, r0, #3` whose result the path
/// knows to be zero).  Worth asking whether the location is the variable at both arrivals.
fn counts_on(ctx: &Ctx, t1: T, t2: Option<T>, m1: T, m2: Option<T>) -> bool {
    let (Some(t2), Some(m2)) = (t2, m2) else {
        return false;
    };
    ctx.tm.as_const(t2).is_some()
        && t2 != t1
        && m2 != m1
        && ctx.tm.as_const(m1).is_none()
        && ctx.tm.as_const(m2).is_none()
}

/// Is cut block `block` in a loop of the source whose blocks make two decisions or more (its
/// test and the arms of its body)?
fn branchy(job: &Job, chains: &Chains, block: usize) -> bool {
    let Some((_, body)) = chains.body(job.prog, block) else {
        return false;
    };
    let b = block & BLOCK_MASK;
    c_loops(body).iter().any(|l| {
        (l.cands.contains(&b) || l.inside.contains(&b))
            && (l.inside.iter().chain([&l.head]))
                .filter(|&&k| matches!(body.blocks[k].term, Term::Br(..) | Term::Switch(..)))
                .count()
                >= 3
    })
}

/// Does candidate `c` of a location of the binary read source location `j`?
fn cand_reads(c: &Cand, j: usize) -> bool {
    match c {
        Cand::Rel(k, _) | Cand::Lin(k, ..) => *k == j,
        Cand::Cat(lo, hi) => *lo == j || *hi == j,
        Cand::Lin2(k, _, _, base, _) => *k == j || matches!(base, Base::Loc(b) if *b == j),
        Cand::LinE(_, _, base, _) => matches!(base, Some((Base::Loc(b), _)) if *b == j),
        Cand::Stride(a, b, c, _) => *a == j || *b == j || *c == j,
        Cand::Two(a, _, b, _, c, _) => *a == j || *b == j || *c == Some(j),
        Cand::DynPtr(_, k, _) => *k == j,
        _ => false,
    }
}

/// The cut point an arrival of the source at block `b` and of the binary at `pc`, by `via`,
/// is an arrival at: the one entered by that way if there is one, else the one at the address
/// that every arrival enters (see `Cut::m_from`).
fn cut_at(cuts: &[Cut], b: usize, pc: u32, via: Option<u32>) -> Option<usize> {
    let at = |c: &Cut| !c.retired && c.c_block == b && c.m_pc == pc;
    (cuts
        .iter()
        .position(|c| at(c) && via.is_some_and(|v| c.m_from.contains(&v))))
    .or_else(|| cuts.iter().position(|c| at(c) && c.m_from.is_empty()))
}

/// The cut addresses at which only arrivals by some instructions count (`Cut::m_from`), with
/// those instructions: the addresses whose every cut point is entered by given ways alone.
fn cut_edges(cuts: &[Cut]) -> Vec<(u32, Vec<u32>)> {
    let mut out: Vec<(u32, Vec<u32>)> = Vec::new();
    for c in cuts.iter().filter(|c| !c.retired) {
        let all = cuts.iter().filter(|d| !d.retired && d.m_pc == c.m_pc);
        if all.clone().any(|d| d.m_from.is_empty()) || out.iter().any(|o| o.0 == c.m_pc) {
            continue;
        }
        let mut from: Vec<u32> = all.flat_map(|d| d.m_from.iter().copied()).collect();
        from.sort_unstable();
        from.dedup();
        out.push((c.m_pc, from));
    }
    out
}

/// Alternative cut points noted in one attempt (see `Chains::alternates`).
const ALTERNATES: usize = 3;

/// Decisions of a path prefix tried the other way for a pairing with an address every cycle
/// of the binary's loop passes (see `Lazy::through_every_cycle`).
const FLIPS: usize = 8;

/// The binary has already made the first iteration's stores at the first
/// arrival at its loop head. Try matching it to the source's second arrival
/// at the body. Counts suggest a pairing only. Every segment, including one
/// that exits after the first store, still checks the effects on memory.
fn peeled_store(ex: &Explored, block: usize, pc: u32) -> bool {
    let mut c = ex.c.iter().filter(|s| s.block == block);
    let mut m = ex.m.iter().filter(|s| s.pc == pc);
    matches!((c.next(), c.next(), m.next(), m.next()),
        (Some(c0), Some(c1), Some(m0), Some(m1))
            if c0.mem.stores < c1.mem.stores
            && c1.mem.stores == m0.mem.stores
            && m0.mem.stores < m1.mem.stores
            && m1.mem.stores - m0.mem.stores == c1.mem.stores - c0.mem.stores
            && c1.nev == m0.nev)
}

/// Does the source arrive at `block` on the path `ex`, each time with the same calls made as
/// the binary on its arrivals at `pc`, in order?  (Only a guess at where to cut, as every
/// pairing.)
fn same_calls(ex: &Explored, block: usize, pc: u32) -> bool {
    let cs: Vec<u32> = ex.c.iter().filter(|s| s.block == block).map(|s| s.nev).collect();
    let ms: Vec<u32> = ex.m.iter().filter(|s| s.pc == pc).map(|s| s.nev).collect();
    !cs.is_empty() && !ms.is_empty() && cs.iter().zip(&ms).all(|(a, b)| a == b)
}

/// Does the binary go from `from` straight to `to`, a few instructions further on, without a
/// branch, a call or anything else that could leave that line?
fn falls_into(ctx: &mut Ctx, job: &Job, from: u32, to: u32) -> bool {
    if to <= from || to - from > 32 {
        return false;
    }
    let mut m = Machine::new(ctx, from, job.regs);
    // (A store into the frame is no way out of the line: the frame as `verify_function`
    // gives it.)
    m.stack_top = job.frame_top();
    // (A misaligned access, which faults, leaves the line too.)
    m.set_profile(job.image);
    m.blocks = job.blocks.clone();
    m.cuts = vec![to];
    m.cut_stop = 1;
    m.at_start = true;
    let saved = (ctx.pc.len(), ctx.ub.len(), ctx.decisions.clone(), ctx.pos);
    ctx.no_fork += 1;
    let r = m.run(ctx, job.image, job.lr0, &|_| Callee::External("?".into()));
    ctx.no_fork -= 1;
    ctx.pc.truncate(saved.0);
    ctx.ub.truncate(saved.1);
    (ctx.decisions, ctx.pos) = (saved.2, saved.3);
    matches!(r, Ok(Exit::Cut(a)) if a == to)
}

/// The path `ctx.decisions` of a segment (from `init`, or the entry), run until the source
/// arrives at `block` a second time and the machine code takes its first backward jump after
/// the source's events (`SegCtl::prefix`), then again watching the targets of the backward
/// jumps and the block boundaries the machine code passed, and the source's arrivals at the
/// blocks of `watch`, and the binary's at `extra` too.  It proves nothing.
#[allow(clippy::too_many_arguments)]
fn explore_from(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    (init, assume): (Option<&SegInit>, &[(usize, &Expr, bool)]),
    watch: &[usize],
    block: usize,
    extra: &[u32],
) -> Option<Explored> {
    // (First where a jump back to an instruction the path has not visited does not end the
    // prefix, see `Machine::halt_graph`; where that path goes on to fail, at the first jump
    // back.)
    let decisions = ctx.decisions.clone();
    let found = explore_from_by(
        ctx,
        job,
        chains,
        pre,
        (init, assume),
        watch,
        block,
        extra,
        Halt::Revisit,
    );
    if found.is_some() {
        return found;
    }
    ctx.decisions = decisions;
    explore_from_by(ctx, job, chains, pre, (init, assume), watch, block, extra, Halt::First)
}

/// Where a path prefix ends (see `Machine::halt_back`): at the first jump back after the
/// source's events (`First`); only at one to an instruction the path visited (`Revisit`); or
/// also at one to an instruction it has not visited that closes a cycle of the function's
/// control flow (`Cycles`, see `Machine::halt_graph`).  Each only chooses where cut points
/// are tried.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Halt {
    First,
    Revisit,
    Cycles,
}

/// `explore_from`, with the prefix ending as `halt` says.
#[allow(clippy::too_many_arguments)]
fn explore_from_by(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    (init, assume): (Option<&SegInit>, &[(usize, &Expr, bool)]),
    watch: &[usize],
    block: usize,
    extra: &[u32],
    halt: Halt,
) -> Option<Explored> {
    let range = chains.range;
    let within = |a: &u32| range.contains(*a);
    ctx.limits.max_depth = ctx.decisions.len() + 16;
    let mut targets: Vec<u32> = Vec::new();
    let mut back: Vec<u32> = Vec::new();
    for replay in [false, true] {
        ctx.restart(pre);
        let ctl = SegCtl {
            chains: &chains.sites,
            init,
            assume: assume.to_vec(),
            c_cuts: watch,
            m_cuts: &targets,
            stop: 2,
            prefix: Some(block),
            // (where the function's control flow can be read)
            halt_graph: match halt {
                Halt::First => None,
                // (no cycle known: every jump back to an unvisited instruction goes on)
                Halt::Revisit => Some(Default::default()),
                Halt::Cycles => (chains.flow)
                    .get_or_init(|| flow::successors(job.image, range).map(std::sync::Arc::new))
                    .clone(),
            },
            ..Default::default()
        };
        let end = match run_seg(ctx, job, &ctl) {
            Ok(end) => end,
            Err(e) => {
                if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                    eprintln!("  path prefix to {block:x} (replay {replay}): {e:?}");
                }
                return None;
            }
        };
        end.cut?;
        if replay {
            let mut known = ctx.pc.clone();
            let pc_len = known.len();
            known.extend_from_slice(&ctx.ub);
            return Some(Explored {
                c: end.cx.cut_snaps,
                m: end.m.cut_snaps,
                c_known: end.m.src_known,
                m_lits: end.m.branch_lits,
                env: None,
                back,
                known,
                pc_len,
                bound: end.bound,
                bound_dyn: end.bound_dyn,
                model: ctx.ub.iter().filter(|u| ctx.model.contains(u)).copied().collect(),
                asked: Default::default(),
                others: Vec::new(),
                alt: None,
            });
        }
        back = end.m.back_targets.iter().copied().filter(within).collect();
        if back.is_empty() {
            return None;
        }
        targets = end.m.leaders.iter().copied().filter(within).collect();
        for &a in (back.iter().chain(end.m.call_returns.iter().filter(|a| within(a)))).chain(extra) {
            if !targets.contains(&a) {
                targets.push(a);
            }
        }
        ctx.decisions.truncate(ctx.pos);
    }
    None
}

/// Try to prove the function with the given cut points.  Err: the attempt failed.
///
/// A loop whose body has too many paths for one segment (a format string's loop: flags,
/// width and precision parsed, then a `switch` over the conversion, each arm with branches of
/// its own) is noted (`Chains::crowded`), to be tried again with cut points at the joins
/// inside the body as well once every other attempt has failed (`retry_inner`).
fn attempt(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    cuts: &mut Vec<Cut>,
    depth: usize,
) -> Result<Proof, Failure> {
    let mut step = false;
    let fresh = cuts.clone();
    ctx.prof_enter(|| "attempt".into());
    chains.alternates.borrow_mut().clear();
    chains.saw_copy.set(false);
    chains.saw_split.set(false);
    // (First with the segments ending where the binary has made the source's decisions once
    // the attempt has a copy of a loop head entered by given ways, see the module comment;
    // where that fails, once more without: only two choices of where segments end.)
    chains.dyn_ok.set(true);
    let limit = ctx.work_limit;
    let mut r = attempt_in(ctx, job, chains, pre, cuts, depth, &mut step);

    ctx.work_limit = limit;
    chains.dyn_ok.set(false);
    // Once more where a path failed with the source stopped at the block of a cut point whose
    // address the binary's loop may go round without passing (and the source's loop has none
    // inside, see `rounds`): with the segments from that block ending where the binary has
    // made the source's decisions (see "One loop of the source, several of the binary" in
    // the module comment).  Before the attempt below, which such a path fails as well.  Only
    // another choice of where segments end, made where the attempts before it failed (their
    // results are left as they were where they succeed).
    let mut split_done = false;
    let mut split = |ctx: &mut Ctx, r: &mut R<Proof>, step: &mut bool, cuts: &mut Vec<Cut>| {
        if split_done || r.is_ok() || !chains.saw_split.get() || ctx.check_deadline().is_err() {
            return;
        }
        split_done = true;
        let mut again = fresh.clone();
        let mut step3 = false;
        let alts = std::mem::take(&mut *chains.alternates.borrow_mut());
        // (With all that is left of the budget: a path of the base case has shown what it is
        // for, see `rounds`.)
        crate::workprof::note(|| format!("split@{}", ctx.work()));
        chains.dyn_ok.set(true);
        chains.split_ok.set(true);
        let r3 = attempt_in(ctx, job, chains, pre, &mut again, depth, &mut step3);
        chains.split_ok.set(false);
        chains.dyn_ok.set(false);
        chains.alternates.borrow_mut().extend(alts);
        if r3.is_ok() {
            (*r, *step) = (r3, step3);
            *cuts = again;
        }
    };
    split(ctx, &mut r, &mut step, cuts);
    if r.is_err() && chains.saw_copy.get() && ctx.check_deadline().is_ok() {
        let mut again = fresh.clone();
        let mut step2 = false;
        let alts = std::mem::take(&mut *chains.alternates.borrow_mut());
        let r2 = attempt_in(ctx, job, chains, pre, &mut again, depth, &mut step2);
        // (the other pairings of both attempts, those of this one first)
        chains.alternates.borrow_mut().extend(alts);
        if r2.is_ok() {
            (r, step) = (r2, step2);
            *cuts = again;
        }
    }
    split(ctx, &mut r, &mut step, cuts);
    // A short loop in a nested callee may finish within the depth limit
    // even when no relation across the suspended callers was found.
    // Retry a failed step without watching the last loop added, starting
    // from the original cuts. No bound is assumed. Every path must reach
    // a checked cut or exit correctly, and a truncated path fails the retry.
    if let Err(Stop::Mismatch(..)) = &r
        && step
        && cuts.len() > fresh.len()
        && let Some(last) = cuts.last()
        && !last.retired
        && chains.sites.get(cut_chain(last.c_block)).is_some_and(|s| s.len() > 1)
        && ctx.check_deadline().is_ok()
    {
        let mut again = fresh.clone();
        let mut retry_step = false;
        let alts = std::mem::take(&mut *chains.alternates.borrow_mut());
        chains.unroll.set(Some(last.c_block));
        let result = attempt_in(ctx, job, chains, pre, &mut again, depth, &mut retry_step);
        chains.unroll.set(None);
        *chains.alternates.borrow_mut() = alts;
        if result.is_ok() {
            (r, step) = (result, retry_step);
            *cuts = again;
        }
    }
    ctx.prof_exit();
    if let Err(Stop::Truncated(w)) = &r
        && (out_of_depth(w) || w.contains("too many paths"))
        && chains.crowded.borrow().len() < 2
    {
        chains.crowded.borrow_mut().push((fresh.clone(), cuts.clone()));
    }
    let f = match r {
        Ok(proof) => return Ok(proof),
        Err(e) => Failure::of(&e, step, cuts),
    };
    // Once more for each other pairing of a loop the attempt added a cut point at, with that
    // pairing among the cut points from the start.  This is the same induction with other
    // cut points, nothing else: the cut point is checked in the base case and in every step
    // that arrives at it, and a step is run from it, like every other.  Its relation was
    // guessed from a path of the base case or of a step from one of the cut points the
    // attempt started with, whose numbers are the same here (so the unknowns of that step it
    // may mention are not ones it makes itself, see `Lazy`); it gets the next number.
    let alternates = std::mem::take(&mut *chains.alternates.borrow_mut());
    let mut worst = f;
    for (seg, mut alt) in alternates {
        if seg as usize > fresh.len() || ctx.check_deadline().is_err() {
            continue;
        }
        let mut more = fresh.clone();
        alt.id = more.len();
        more.push(alt);
        let mut step = false;
        let r = attempt_in(ctx, job, chains, pre, &mut more, depth, &mut step);
        chains.alternates.borrow_mut().clear();
        match r {
            Ok(proof) => {
                *cuts = more;
                return Ok(proof);
            }
            Err(e) => {
                let g = Failure::of(&e, step, &more);
                if std::env::var_os("CVERIF_DEBUG").is_some() {
                    eprintln!("loop proof with an alternative cut point failed: {g:?}");
                }
                if g.rank > worst.rank {
                    worst = g;
                }
            }
        }
    }
    Err(worst)
}

/// The attempts noted in `Chains::crowded` again, with cut points at the joins inside the
/// function's own loops as well (`inner`): the step from a loop head then ends at the first
/// of those it arrives at, and the cost of going round is the sum of the stretches between
/// them instead of their product.
fn retry_inner(ctx: &mut Ctx, job: &Job, pre: &[T], chains: &Chains) -> Result<Proof, Failure> {
    let saved = (ctx.limits, ctx.seg);
    let list = std::mem::take(&mut *chains.crowded.borrow_mut());
    let mut worst = Failure::new("unsupported-shape", "no attempt was made", 0);
    for (fresh, cuts) in list {
        let Some(mut more) = inner(ctx, job, chains, pre, &fresh, &cuts) else {
            continue;
        };
        let mut joined = more.clone();
        align_inner_loop_heads(job, chains, &mut joined, cuts.len());
        let mut step = false;
        // The join solver stops at first arrivals. Use the loop solver for computations
        // that require other stopping rules, including peeled or unrolled loops.
        let mut addresses = HashSet::new();
        let simple = joined.iter().all(|c| {
            addresses.insert(c.m_pc)
                && c.m_from.is_empty()
                && !c.retired
                && !c.finish
                && c.lead == 1
                && c.ratio == 1
                && !c.sync
        });
        // Only attempt_in accounts for reads of the final relation after
        // a possible second return (rt_arrivals_read).
        if simple && !job.rt_fn {
            match joins::attempt(ctx, job, pre, joined, &chains.sites) {
                Ok(proof) => {
                    ctx.limits = saved.0;
                    ctx.seg = saved.1;
                    ctx.decisions.clear();
                    return Ok(proof);
                }
                Err(e) => {
                    if std::env::var_os("CVERIF_DEBUG").is_some() {
                        eprintln!("inner join segments did not prove: {e:?}");
                    }
                }
            }
        }
        match attempt_in(ctx, job, chains, pre, &mut more, 16, &mut step) {
            Ok(proof) => {
                ctx.limits = saved.0;
                ctx.seg = saved.1;
                ctx.decisions.clear();
                return Ok(proof);
            }
            Err(e) => {
                let f = Failure::of(&e, step, &more);
                if std::env::var_os("CVERIF_DEBUG").is_some() {
                    eprintln!("loop proof with cut points at inner joins failed: {f:?}");
                }
                if f.rank >= worst.rank {
                    worst = f;
                }
            }
        }
    }
    ctx.limits = saved.0;
    ctx.seg = saved.1;
    ctx.decisions.clear();
    Err(worst)
}

/// Refine guesses about where the binary actually returns to a loop. A backward
/// branch that enters a block for the first time can be a branch into shared code.
fn align_inner_loop_heads(job: &Job, chains: &Chains, cuts: &mut Vec<Cut>, existing: usize) {
    let headers = flow::loop_headers(job.image, chains.range);
    if headers.is_empty() {
        return;
    }
    let mut loops = HashMap::new();
    for c in cuts.iter() {
        if let Some((_, body)) = chains.body(job.prog, c.c_block) {
            loops.entry(cut_chain(c.c_block)).or_insert_with(|| c_loops(body));
        }
    }
    let enclosing = |block: usize| {
        loops
            .get(&cut_chain(block))?
            .iter()
            .filter(|l| l.inside.contains(&(block & BLOCK_MASK)))
            .min_by_key(|l| l.inside.len())
    };
    let entries = chains.entry_cuts.borrow();
    for old in cuts.iter_mut() {
        let chain = cut_chain(old.c_block);
        if chain == 0 || headers.contains(&old.m_pc) {
            continue;
        }
        if let Some(l) = enclosing(old.c_block)
            && let Some(c) = entries.iter().find(|c| {
                headers.contains(&c.m_pc) && cut_chain(c.c_block) == chain && (c.c_block & BLOCK_MASK) == l.head
            })
        {
            let id = old.id;
            *old = c.clone();
            old.id = id;
        }
    }
    let on_loop: HashSet<usize> = cuts
        .iter()
        .filter(|c| headers.contains(&c.m_pc))
        .map(|c| c.c_block)
        .collect();
    cuts.retain(|c| {
        c.id >= existing
            || headers.contains(&c.m_pc)
            || !enclosing(c.c_block).is_some_and(|l| {
                on_loop
                    .iter()
                    .any(|&b| cut_chain(b) == cut_chain(c.c_block) && l.cands.contains(&(b & BLOCK_MASK)))
            })
    });
}

/// The cut points of an attempt (`fresh`, as it started, and `cuts`, as it ended, with the
/// cut points it added) together with cut points at the joins inside the function's own
/// loops that none of them is at (`joins::join_cuts`), or None if there are none to add.
///
/// This is the induction of the module comment with more cut points, nothing else: a cut
/// point at a join is a pair (statement, address) like a loop head, its relation is guessed
/// from paths sampled from the entry (by `joins`, as for a function cut at its joins), and
/// it is checked like every other one in the base case and in every step that arrives at it,
/// with a step of its own explored from it.  The function is proved only in a round in which
/// every path of the base case and of every step, from every cut point, arrived or left
/// correctly with nothing refuted.  A cut point that is not where execution passes, or whose
/// relation cannot be made to hold, costs the proof, never soundness; and a difference is
/// never reported from here (only a whole path from the entry reports one).
fn inner(ctx: &mut Ctx, job: &Job, chains: &Chains, pre: &[T], fresh: &[Cut], cuts: &[Cut]) -> Option<Vec<Cut>> {
    if !job.joins || !lazy_ok(job, chains) || ctx.check_deadline().is_err() {
        return None;
    }
    if chains.joined.borrow().is_none() {
        let body = job.prog.funcs[job.fid as usize].body.as_ref()?;
        let mut blocks: HashSet<usize> = c_loops(body).iter().flat_map(|l| l.inside.iter().copied()).collect();
        // The cases can contain inlined loops with joins of their own.
        // Split the shared work leading to the switch first.
        if chains.dispatch {
            let mut before = HashSet::new();
            let mut stack = vec![0];
            while let Some(b) = stack.pop() {
                if before.insert(b) && !matches!(body.blocks[b].term, Term::Switch(..)) {
                    stack.extend(successors(&body.blocks[b].term));
                }
            }
            blocks.retain(|b| before.contains(b));
        }
        let seeds = chains.join_seeds.borrow();
        let found = joins::join_cuts(ctx, job, pre, chains, Some(&blocks), &seeds, &[]);
        if std::env::var_os("CVERIF_DEBUG").is_some() {
            match &found {
                Ok(c) => eprintln!("inner joins: {} cut points", c.len()),
                Err(e) => eprintln!("inner joins: {e:?}"),
            }
        }
        *chains.joined.borrow_mut() = Some(found.unwrap_or_default());
    }
    let joined = chains.joined.borrow();
    // (the cut points the attempt added as it went, after those it started with)
    let mut out: Vec<Cut> = fresh.to_vec();
    for (o, c) in out.iter_mut().zip(cuts) {
        o.retired = c.retired;
    }
    out.extend(cuts.iter().skip(fresh.len()).cloned());
    let before = out.len();
    let joined = joined.as_ref()?;
    // A source join can have several machine addresses. Keep all the copies
    // together, since the source stops at the join whichever way it was entered.
    let conflicts: HashSet<usize> = joined
        .iter()
        .filter(|c| out.iter().any(|o| o.c_block == c.c_block || o.m_pc == c.m_pc))
        .map(|c| c.c_block)
        .collect();
    for c in joined {
        if conflicts.contains(&c.c_block) {
            continue;
        }
        let mut c = c.clone();
        c.id = out.len();
        out.push(c);
    }
    (out.len() > before && out.len() <= chains.cut_max).then_some(out)
}

/// One attempt with the cut points `cuts` (see `rounds`).
///
/// What the attempt turns round (`Ctx::flip_order`) on a difference of a path that starts
/// from the entry is kept, as the exploration path by path keeps it: such a path assumes
/// nothing, and the difference is one that path shows from any start.  What it turns round
/// on any other difference is dropped when it ends: a path of a step starts from a state the
/// relation of its cut point allows, and the relation is a guess until the attempt succeeds
/// (a pairing that is not the binary's, a fact that does not hold); an arrival is checked
/// against that guess.  Most differences of an attempt that fails come from the guess, not
/// from the order.  Kept, the orders turned round there would be those of the next attempt
/// and of the exploration that goes on after the induction (an expression turned round once
/// is evaluated in the other order everywhere, see `OrderPref`), and the few points that may
/// be turned round per function (`ORDER_FLIPS`) would be spent: a difference the order makes
/// would then be reported where a fresh exploration turns the point round.  (Which orders
/// are explored never decides whether a proof holds, see `Ctx::order_point`: this only keeps
/// one attempt from deciding what the next can prove.)
fn attempt_in(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    cuts: &mut Vec<Cut>,
    depth: usize,
    step: &mut bool,
) -> R<Proof> {
    let orders = ctx.orders();
    let mut from_entry = Vec::new();
    let w0 = ctx.work();
    crate::workprof::note(|| format!("{{{}", cuts.len()));
    let r = rounds(ctx, job, chains, pre, cuts, depth, step, &mut from_entry);
    crate::workprof::note(|| {
        let how = match &r {
            Ok(_) => "ok".to_string(),
            Err(e) => {
                let f = Failure::of(e, *step, cuts);
                let d: String = f.detail.chars().take(70).collect();
                format!("{}:{}", f.code, d.replace(' ', "_"))
            }
        };
        format!("}}{}:{how}", ctx.work() - w0)
    });
    ctx.set_orders(orders, from_entry);
    r
}

/// `attempt_in` itself: rounds of the base case and the steps until one refutes nothing.
#[allow(clippy::too_many_arguments)]
fn rounds(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    cuts: &mut Vec<Cut>,
    depth: usize,
    step: &mut bool,
    from_entry: &mut Vec<OrderTurn>,
) -> R<Proof> {
    ctx.limits.max_depth = depth;
    // (raised for the paths of a body deeper than `depth`, see below)
    let mut depth = depth;
    // A pairing of several source iterations per machine iteration (an unrolled loop) or found
    // by value: one of several guesses at the same loop, most of them wrong.  A path of its
    // step on which the two sides do not even reach the same places (the binary returns where
    // the source goes round again) says the pairing is wrong, and the other paths of the step
    // would run the source's iterations from states nothing constrains (costly with a loop
    // condition that multiplies): such a failure ends the attempt at once, so that the budget
    // is left for the other pairings.  (Failing sooner never proves more.)
    let eager = cuts.iter().any(|c| c.ratio > 1 || c.sync);
    // Copies retired for want of a relation, which may be added again (see `Lazy::revive`).
    let mut revive: Vec<(usize, u32, u32)> = Vec::new();
    // Segments end where the binary has made the source's decisions, once the attempt has a
    // copy of a loop head entered by given ways (see "Segments that end where the binary has
    // made the source's decisions" in the module comment).
    let mut dyn_mode = false;
    // (at every cut block, or only at those with copies entered by given ways, see below)
    let mut dyn_all = false;
    // Whether the binary may go round without passing each cut address (`flow::cycle_avoids`).
    let mut avoided: HashMap<u32, bool> = HashMap::new();
    // The cut points of such addresses, retired once segments end where the binary has made
    // the source's decisions: their blocks stay where the source stops (see below).
    let mut markers: Vec<(usize, u32)> = Vec::new();
    // Facts `share_choices` gave a cut point already (by index into `cuts`).
    let mut shared: Vec<(usize, VFact)> = Vec::new();
    // (whether the last round added cut points)
    let mut adding = false;
    // Count the second arrival on both sides in the base case only (see below).
    let mut second_arrival = false;
    let most = round_max(chains);
    for _round in 0..most {
        let round_w0 = ctx.work();
        let copy = !eager && cuts.iter().any(|c| !c.retired && !c.m_from.is_empty());
        // (Only for the function's own loops: a callee's loop the binary has inline is
        // left to the copies alone.)
        // (And loops whose body branches on more than its test, the arms of a scanner: in a
        // plain loop a copy is a rotation or an unrolling, which the copies handle.)
        let scanner = |c: &Cut| cut_chain(c.c_block) == 0 && branchy(job, chains, c.c_block);
        let own = cuts.iter().all(scanner);
        // (Or, where another loop is plain (a loop copying a prefix after a loop of digits),
        // only where the source stops at the blocks that have copies, those of such loops
        // alone: the plain loop's segments end at its cut addresses as before.)
        // (And the blocks of cut points whose address the binary's loop may go round without
        // passing, in the attempt that allows it, see `attempt`.)
        // (`avoidable`: the blocks of such cut points in any attempt, for the diagnosis below)
        let mut avoidable: Vec<usize> = Vec::new();
        if !eager {
            for c in cuts.iter().filter(|c| !c.retired && c.m_from.is_empty() && scanner(c)) {
                let away = *avoided
                    .entry(c.m_pc)
                    .or_insert_with(|| flow::cycle_avoids(job.image, chains.range, c.m_pc))
                    && split_loop(job, chains, c.c_block);
                if away {
                    avoidable.push(c.c_block);
                }
            }
        }
        let split: Vec<usize> = if chains.split_ok.get() {
            avoidable.clone()
        } else {
            Vec::new()
        };
        let copy = copy || !split.is_empty();
        let copied: Vec<usize> = (cuts.iter())
            .filter(|c| !c.retired && !c.m_from.is_empty())
            .map(|c| c.c_block)
            .chain(split.iter().copied())
            .chain(markers.iter().map(|m| m.0))
            .collect();
        // (only in the attempt for addresses the binary's loop may go round without passing)
        let own_copied = chains.split_ok.get()
            && !copied.is_empty()
            && cuts.iter().filter(|c| copied.contains(&c.c_block)).all(scanner);
        if copy && (own || own_copied) && chains.dyn_ok.get() && !dyn_mode {
            dyn_mode = true;
            // In separate loops a copied header in one loop tells us
            // nothing about the others. Keep their fixed addresses so
            // a segment does not run past the next iteration looking
            // for the source's decisions in an unrelated loop.
            dyn_all = own
                && chains.body(job.prog, cuts[0].c_block).is_some_and(|(_, body)| {
                    c_loops(body)
                        .iter()
                        .any(|l| cuts.iter().all(|c| l.inside.contains(&c.c_block)))
                });
            chains.saw_copy.set(true);
            // (Leaving a third of what is left of the budget to the attempt without, see
            // `attempt`: a cap on the work, which only ever proves less.  Not in the attempt
            // for addresses the binary may go round without passing, the last one.)
            let (work, limit) = (ctx.work(), ctx.work_limit);
            if limit != u64::MAX && limit > work && !chains.split_ok.get() {
                ctx.work_limit = work + (limit - work) * 2 / 3;
            }
        }
        // The cut points whose address the binary's loop may go round without passing, once
        // their segments end where the binary has made the source's decisions: retired, the
        // source still stopping at their block, where the binary's arrival is at a copy that
        // has a cut point of its own (`Lazy::add_dyn`, which adds it where there is none: the
        // round then proves nothing).  So no step starts from the address the pairing chose,
        // which may lie half-way through the binary's iteration, and no arrival is taken
        // there but by the rule of the copies.  (A choice of where segments end and where
        // they start, as every other: every segment still ends at a cut point that is not
        // retired, with its relation holding, or leaves as the source does.)
        if dyn_mode {
            for c in cuts.iter_mut() {
                if !c.retired && c.m_from.is_empty() && split.contains(&c.c_block) {
                    c.retired = true;
                    markers.push((c.c_block, c.m_pc));
                }
            }
        }
        let blocks: Vec<usize> = (cuts.iter().filter(|c| !c.retired).map(|c| c.c_block))
            .chain(markers.iter().map(|m| m.0))
            .collect();
        let pcs: Vec<u32> = (cuts.iter().filter(|c| !c.retired).map(|c| c.m_pc))
            .chain(markers.iter().map(|m| m.1))
            .collect();
        // The base case of cut points of several blocks paired with different numbers of the
        // source's arrivals (a loop whose binary peeled its first iteration off, the loop after
        // it not): the source stops at each block's own (see `CExec::cut_leads`), the lead of
        // the first cut point at the block. Use these counts where the binary's loop may
        // go round without passing a cut address, or the path shows a peeled store.
        let mut leads: Vec<(usize, usize)> = Vec::new();
        for c in cuts.iter().filter(|c| !c.retired) {
            if !leads.iter().any(|l| l.0 == c.c_block) {
                leads.push((c.c_block, c.lead));
            }
        }
        if (!chains.split_ok.get() && !cuts.iter().any(|c| c.peeled && !c.retired))
            || cuts[0].sync
            || cuts.iter().any(|c| c.ratio > 1)
            || leads.iter().all(|l| l.1 == leads[0].1)
        {
            leads.clear();
        }
        let dyn_blocks: Vec<usize> = match (dyn_mode, dyn_all) {
            (false, _) => Vec::new(),
            (true, true) => blocks.clone(),
            (true, false) => copied,
        };
        let from = cut_edges(cuts);
        // Loops without a cut point, where one may be added (see `Lazy`).
        let watch = if eager || !lazy_ok(job, chains) {
            Vec::new()
        } else {
            let watch = uncut_loops(job, chains, cuts);
            if watch.is_empty() || chains.room(cuts.len()) {
                watch
            } else {
                Vec::new()
            }
        };
        let watch_blocks: Vec<usize> = watch.iter().map(|l| l.cands[0]).collect();
        if std::env::var_os("CVERIF_DEBUG_PATHS").is_some() {
            eprintln!("  round {_round} starts with:");
            for c in cuts.iter().filter(|c| !c.retired) {
                eprintln!("  from {:x?}", c.m_from);
                show_cut(ctx, c);
            }
        }

        let mut lazy = Lazy {
            revive: revive.clone(),
            ..Lazy::default()
        };
        let mut proof = Proof { ..Proof::default() };
        // A path of the step that fails outright while the relation is still being weakened:
        // it started from a state some wrong guess allowed (a register taken for a variable
        // that the one path explored did not change, as most arms of a dispatch loop leave
        // most variables alone).  The failure counts only if the round refutes nothing.
        let mut pending: Option<Stop> = None;
        // The pending failure is a difference inside a segment of the step (see the end of
        // the round), not one at an arrival or the prover giving up.
        let mut pending_diff = false;
        // Arrivals after a call that may have returned a second time on the path.
        let mut rt_arrivals: Vec<(usize, Vec<RtReader>)> = Vec::new();
        // The starts (`Ctx::seg`) whose arrivals refuted something at each cut point.
        let mut refuted_by: BTreeMap<usize, BTreeSet<u32>> = BTreeMap::new();
        if let Some(ct) = &job.ct {
            ct.borrow_mut().begin_round();
        }
        // Constant time: the steps of the round have started (from `Cut::ct_start`).
        let mut stepped = false;
        for start in std::iter::once(None).chain((0..cuts.len()).map(Some)) {
            if start.is_some_and(|j| cuts[j].retired) {
                continue;
            }
            ctx.seg = start.map_or(0, |j| j as u32 + 1);
            *step = start.is_some();
            // Constant time: every step of the round starts from what the arrivals seen so
            // far (those of the base case of this round included) took as secret.
            if start.is_some() && !stepped {
                stepped = true;
                for c in cuts.iter_mut() {
                    c.ct_start = c.ct_seen.clone();
                }
            }
            // The start state is built with nothing known but what every path starts with:
            // the path condition and the language's facts the last path explored left behind
            // (that a pointer it stored through is apart from an object it read, say) are of
            // that path alone, and a value of the start state read under them (a load
            // through the world memory's log) would be wrong in the states where they fail,
            // so that the step, assuming it, would leave those states out.
            if start.is_some() {
                ctx.restart(pre);
            }
            let init = match start {
                Some(j) => Some(start_state(ctx, job, &cuts[j]).ok_or_else(|| fail("no start state"))?),
                None => None,
            };
            // Which iteration of the source the machine code's first arrival corresponds to,
            // when that is not a fixed number: the value of an induction variable says.
            let key = match start {
                None if cuts[0].sync => sync_key(&cuts[0]),
                _ => None,
            };
            if start.is_none() && cuts[0].sync && key.is_none() {
                return Err(fail("no induction variable to synchronise on"));
            }
            // (Each cut point paired by value by its own variable, see `key_at`.  One paired
            // by count stays with the first cut point's key, as before: its own would be the
            // first guess of a relation that the arrivals have yet to refine.)
            let keys: Vec<KeyAt> = match key {
                Some(_) => (cuts.iter().filter(|c| c.sync))
                    .filter_map(|c| Some((c.c_block, c.m_pc, c.m_from.clone(), sync_key(c)?)))
                    .collect(),
                None => Vec::new(),
            };
            let key_fn = key.as_ref().map(|first| {
                let keys = &keys;
                move |ctx: &mut Ctx, cx: &CExec, m: &Machine| -> Option<T> {
                    let own = match (cx.cut_snaps.last(), m.cut_snaps.last()) {
                        (Some(c), Some(s)) => key_at(keys, c.block, s.pc, s.via),
                        _ => None,
                    };
                    let (m_place, j, cand, c_place) = own.unwrap_or(first);
                    let c = c_read(ctx, job, &cx.mem, *c_place);
                    let got = m_read(ctx, job, (&m.regs, &m.fregs), &m.mem, *m_place);
                    let vals = vec![c; *j + 1];
                    let want = expected(ctx, cand, &vals, &[], &[], ctx.tm.width(got))?;
                    Some(ctx.tm.eq(got, want))
                }
            });
            let mut exprs: Vec<(Expr, bool, usize)> = Vec::new();
            if let Some(j) = start {
                // Once the base case has refuted something, the step would start from a
                // relation already known to be wrong.
                if cuts.iter().any(|c| c.refuted()) {
                    break;
                }
                if cuts[j].pred.is_some() {
                    let inner = cuts[j].frames.len() - 1;
                    exprs.extend(cuts[j].pred_exprs.iter().map(|(e, w)| (e.clone(), *w, inner)));
                }
                exprs.extend(cuts[j].facts.iter().cloned());
                let inner = cuts[j].frames.len() - 1;
                exprs.extend(cuts[j].assumed.iter().map(|(e, _)| (e.clone(), true, inner)));
            }
            // Entering a later loop from the step also runs its peeled first iteration.
            // On the back edge of that loop the two sides advance one iteration together.
            let mut incoming: Vec<_> = cuts
                .iter()
                .filter(|c| {
                    // Returning from an inner case resumes the
                    // dispatch after its peeled iteration.
                    c.peeled
                        && !c.retired
                        && start.is_some_and(|j| {
                            cuts[j].ratio == 1
                                && cuts[j].c_block != c.c_block
                                && !chains.guarded_dispatch.contains(&c.c_block)
                        })
                })
                .map(|c| (c.c_block, c.lead))
                .collect();
            // A machine iteration can consume several source iterations.
            // Count them only on a return to this loop. If the scan ends
            // partway through the group, stop at the next loop's entry.
            if let Some(j) = start
                && cuts[j].ratio > 1
                && cuts.len() > 1
            {
                incoming.push((cuts[j].c_block, cuts[j].ratio));
            }
            ctx.decisions.clear();
            let mut n = 0;

            let segment_work = ctx.work();
            loop {
                ctx.restart(pre);
                if let Some(j) = start {
                    ct_step(ctx, job, &cuts[j]);
                }
                // (the loops this round has given cut points: see `c::exec::PENDING`)
                let pending_blocks = lazy.blocks.clone();
                let extra = usize::from(second_arrival && start.is_none() && leads.is_empty());
                let ctl = SegCtl {
                    chains: &chains.sites,
                    init: init.as_ref(),
                    assume: exprs.iter().map(|(e, w, at)| (*at, e, *w)).collect(),
                    c_cuts: &blocks,
                    m_cuts: &pcs,
                    call_copies: Some(&chains.call_copies),
                    m_from: &from,
                    stop: match start {
                        None if cuts[0].sync || !leads.is_empty() => 1,
                        None => cuts[0].lead + extra,
                        Some(_) if !incoming.is_empty() => 1,
                        Some(j) => cuts[j].ratio,
                    },
                    m_stop: 1 + extra,
                    // A remainder (or the exit test a rotated loop makes before its head) is
                    // shorter than one round of the machine loop.  (With one iteration per
                    // round, letting the source run on mostly delays the failure of a wrong
                    // pairing: only in the retries of `retry_finishing`.)
                    finish: if eager {
                        cuts.iter().map(|c| c.ratio).max().unwrap_or(1)
                    } else {
                        usize::from(cuts.iter().any(|c| c.finish))
                    },
                    sync: key_fn.as_ref().map(|f| f as &SyncKey),
                    visits: false,
                    // (The base case stops at the first arrival at any cut point only when the
                    // first cut point's arrival is the first.)
                    revisit: if start.is_some() || (cuts[0].lead + extra == 1 && !cuts[0].sync) {
                        &watch_blocks
                    } else {
                        &[]
                    },
                    pending: &pending_blocks,
                    prefix: None,
                    halt_avoid: &[],
                    halt_graph: None,
                    to_cut: false,
                    probe: false,
                    sample: false,
                    steer: None,
                    pass_on_return: dyn_mode,
                    dyn_copies: &dyn_blocks,
                    split: chains.split_ok.get(),
                    leads: if start.is_none() { &leads } else { &incoming },
                };
                let mut r = run_seg(ctx, job, &ctl);
                // A comparison nested inside a loop with several entries
                // can stop on the first unequal byte. A path through the
                // body even once locates the two loads where both pointers
                // are live. Try a cut before them, then check every path
                // again with that cut in the next round.
                if !eager
                    && !dyn_mode
                    && !chains.call_copies.is_empty()
                    && let Ok(end) = &r
                    && let Some(&b) = end.cx.revisit_seen.iter().find(|b| chains.enclosing.contains_key(b))
                    && !lazy.blocks.contains(&b)
                    && let Some(&(pc, _)) = end.m.covered.iter().find(|&&(pc, _)| paired_reads(job.image, pc))
                {
                    let assume: Vec<_> = exprs.iter().map(|(e, w, at)| (*at, e, *w)).collect();
                    let n = lazy.cuts.len();
                    let at = ctx.decisions.len();
                    let added = lazy.add_copy_at(
                        ctx,
                        job,
                        chains,
                        pre,
                        (init.as_ref(), &assume),
                        (b, at, pc, pc, true),
                        cuts,
                    );
                    ctx.limits.max_depth = depth;
                    if added && lazy.cuts.len() > n {
                        lazy.blocks.push(b);
                        break;
                    }
                    // The sampling attempt may have restarted the context.
                    ctx.restart(pre);
                    r = run_seg(ctx, job, &ctl);
                }
                // A path of the base case that failed where the source stopped at the block of
                // a cut point whose address the binary's loop may go round without passing, and
                // the binary went on and jumped back (`CopyMiss`): what the attempt with the
                // segments from that block ending where the binary has made the source's
                // decisions is for (see `attempt`).  Only which attempts are made.
                if start.is_none()
                    && r.is_err()
                    && !avoidable.is_empty()
                    && let Some(miss) = job.copy_miss.get()
                    && avoidable.contains(&miss.block)
                {
                    chains.saw_split.set(true);
                }
                // A path that arrived at a loop this round has given a cut point (`Lazy::add`):
                // left to the next round, which has the cut point and explores it again from
                // the start.  Sound: a round that adds a cut point proves nothing (it changes
                // the cut points, see the end of the round), so leaving a path of it unexplored
                // leaves no obligation unchecked; it only saves unrolling the loop once more.
                if matches!(&r, Err(Stop::Truncated(w)) if w == PENDING) {
                    debug_assert!(lazy.pending());
                    r = Err(Stop::Undefined);
                }
                if std::env::var_os("CVERIF_DEBUG_PATHS").is_some() {
                    eprintln!(
                        "    path from {start:?} {:?}: {:?}",
                        &ctx.decisions[..ctx.pos.min(ctx.decisions.len())],
                        r.as_ref().map(|e| e.cut)
                    );
                }
                // A path that went round a loop without a cut point until it ran out of depth:
                // the loop gets one (see `Lazy`), and the rest of the path is not explored.
                // (The round then changes the cut points, so that no proof is taken from it,
                // and every path of the next is explored with the new cut point.)  Where no
                // cut point can be set up from a step, the step may have started from a state
                // a wrong guess allows: as any other failure of a path of the step, that
                // counts only in a round that refutes nothing (see `pending`).
                if let Err(Stop::Truncated(_)) = &r
                    && let Some((block, at)) = job.revisited.get()
                    && let Some(l) = watch.iter().find(|l| l.cands[0] == block)
                    && ctx.check_deadline().is_ok()
                {
                    let assume: Vec<(usize, &Expr, bool)> = exprs.iter().map(|(e, w, at)| (*at, e, *w)).collect();
                    let added = lazy.add(ctx, job, chains, pre, (init.as_ref(), &assume), (l, at), cuts);
                    ctx.limits.max_depth = depth;
                    if added || start.is_some() {
                        if !added {
                            pending
                                .get_or_insert(std::mem::replace(&mut r, Err(Stop::Undefined)).err().expect("failed"));
                        }
                        ctx.decisions.truncate(at);
                        r = Err(Stop::Undefined);
                    }
                }
                // A path on which the source arrived at a cut point and the binary went round
                // a loop of its own instead, without arriving at the cut address: a copy of
                // the loop head (see `Lazy::add_copy`).
                // (Also a path on which the binary, having jumped back there, then left the
                // function where the source stopped at the cut point: the copy is where the
                // binary has the rest of the source's loop head, its exit test among it.)
                // (The path is run again up to that jump, the binary's decisions after the
                // source stopped included: also where the path ran out of depth, the binary
                // may branch on its way to the copy, as where gcc threads the jumps from the
                // end of a `switch`'s body into its arms.  Run again only up to the source's
                // arrival, such a path never reaches the copy.  Which decisions are replayed
                // only chooses where a cut point is guessed: the cut point added is checked as
                // every other, see `Lazy`.)
                let returned = matches!(&r, Err(Stop::Unsupported(w)) if w.ends_with("the binary returns where the source reaches a loop head"));
                // A path of a step on which the binary returns where the source goes round
                // again, after an order point of the source where the other order could be
                // told apart: mostly `f(...)->v = p->t[i].v` where the binary reads the value
                // after the call and the source, in the order explored, before it; where the
                // call's result may be `&p->t[i]`, the two then store different values, and
                // the next test of the loop goes one way on one side and the other way on the
                // other.  The path's subtree is explored again in the other order there, as
                // for a difference (see `Ctx::flip_order`), before the path is taken for a
                // copy of the loop head the cut points miss (below).
                //
                // Sound as every flip: which order is used is the source's choice at each
                // evaluation (C11 6.5.2.2p10, 6.5.16p3), not one per expression for the whole
                // execution, so a binary that behaves as the source does with some choice at
                // each evaluation is correct, whether or not the compiler fixed one order per
                // expression.  In a step the choice is a function of the cut point the
                // segment starts from (`Ctx::order_scope`) and of the decisions made since:
                // both are determined by the execution so far (the cut point is the last one
                // the source passed), so the base case and the steps together still describe
                // one source execution per input, with its choices fixed in advance; the
                // relation at a cut point is checked of every arrival in the order its path
                // was explored in, and assumed of nothing about orders.  The paths explored
                // before in the order dropped are all explored again (`flip_order`), so a
                // round that proves still has every path of every segment arrive or leave
                // correctly.  (Only in a step: in the base case such a path is the loop the
                // binary rotated, whose copy of the head the cut points then get, and a
                // difference the order makes shows at the arrival.)
                if returned && start.is_some() && ctx.flip_order() {
                    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                        eprintln!("    step from cut {start:?}: the binary returns, order turned round");
                    }
                    continue;
                }
                // (Not where segments end at the source's decisions: there an arrival is never
                // late, and the copies are found where the paths end, see `Lazy::add_dyn`.)
                if (returned
                    || matches!(&r, Err(Stop::Truncated(w)) if out_of_depth(w))
                    || matches!(&r, Err(Stop::Mismatch(..))) && job.copy_miss.get().is_some_and(|m| m.call.is_some()))
                    && !eager
                    && !dyn_mode
                    && lazy_ok(job, chains)
                    && let Some(miss) = job.copy_miss.get()
                    && let Some(at) = (miss.back.map(|b| b.1).into_iter())
                        .chain(miss.test.map(|t| t.1))
                        .chain(miss.call.map(|_| miss.at))
                        .max()
                        .map(|a| a.max(miss.at))
                    && cuts.iter().any(|c| c.c_block == miss.block)
                    && ctx.check_deadline().is_ok()
                {
                    let assume: Vec<(usize, &Expr, bool)> = exprs.iter().map(|(e, w, at)| (*at, e, *w)).collect();
                    let added = lazy.add_copy(ctx, job, chains, pre, (init.as_ref(), &assume), miss, cuts);
                    ctx.limits.max_depth = depth;
                    if added && returned {
                        chains.returned.set(true);
                    }
                    if added {
                        ctx.decisions.truncate(at);
                        r = Err(Stop::Undefined);
                    }
                }
                // A path that ran out of depth while this round has already found cut points
                // to add (or ways into copies of the loop head): it may well go round one of
                // the loops those cut, as where gcc's specialised inner loops of a scanner go
                // round between copies of its head.  The rest of the paths from this start are
                // not explored in this round; the next, with the new cut points, explores them
                // again.  (Sound: the round changes the cut points, so that no proof is taken
                // from it; every path of the last round, which changes nothing, still has to
                // arrive at a cut point with its relation holding, or leave correctly.)
                if matches!(&r, Err(Stop::Truncated(w)) if out_of_depth(w)) && lazy.pending() {
                    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                        eprintln!(
                            "    path from cut {start:?} {:?}: out of depth, left to the next round",
                            &ctx.decisions[..ctx.pos.min(ctx.decisions.len())]
                        );
                    }
                    break;
                }
                // A path that ran out of depth without going round a loop without a cut point:
                // a long body (an interpreter's exception handler), explored again with more
                // depth, up to a bound.  (The depth only bounds the work: every path still
                // has to arrive or leave correctly.)
                if matches!(&r, Err(Stop::Truncated(w)) if out_of_depth(w))
                    && job.revisited.get().is_none()
                    && depth < DEPTH_MAX
                    && ctx.check_deadline().is_ok()
                {
                    depth = (depth * 2).min(DEPTH_MAX);
                    ctx.limits.max_depth = depth;
                    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                        eprintln!("    depth raised to {depth}");
                    }
                    continue;
                }
                // (A difference where the order of evaluation could be told apart: the
                // path's subtree again in the other order, see `Ctx::flip_order`.)
                // (One from the entry is kept after the attempt, see `attempt_in`.)
                // When the source stopped at a proposed cut on entry, an
                // extra binary call can just mean the cut is misplaced.
                // Try other cuts before changing argument order. Otherwise
                // moving a load across an earlier call can make the wrong
                // callee appear to be the reason induction failed.
                if matches!(r, Err(Stop::Mismatch(..)))
                    && (start.is_some() || job.cut_miss.get().0.is_none())
                    && let Some(turn) = ctx.turn_order()
                {
                    if start.is_none() {
                        from_entry.push(turn);
                    }
                    continue;
                }
                match r {
                    Ok(mut end) => {
                        if let Some(j) = start
                            && end.m.first_reads.get() & cuts[j].stale != 0
                        {
                            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                                eprintln!(
                                    "  stale read from cut {j}: {:#x} (path ends at {:?})",
                                    end.m.first_reads.get() & cuts[j].stale,
                                    end.cut
                                );
                            }
                            return Err(fail(
                                "a stack address changes in the loop in a way that is not understood",
                            ));
                        }
                        if let Some(j) = start
                            && !cuts[j].stale_mem.is_empty()
                            && stale_cell_read(&end.m, &cuts[j].stale_mem)
                        {
                            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                                eprintln!(
                                    "  stale frame cell read from cut {j}: {:?} (path ends at {:?})",
                                    cuts[j].stale_mem, end.cut
                                );
                            }
                            return Err(fail(
                                "a stack address changes in the loop in a way that is not understood",
                            ));
                        }
                        // (An arrival at a copy that has no cut point yet: it gets one, see
                        // `Lazy::add_dyn`, and the round proves nothing.)
                        if dyn_mode
                            && let Some((b, pc)) = end.cut
                            && dyn_blocks.contains(&b)
                            && let Some(via) = end.m.via()
                            && cut_at(cuts, b, pc, Some(via)).is_none()
                            && ctx.check_deadline().is_ok()
                        {
                            if lazy.add_dyn(ctx, job, chains, end, (b, pc, via), cuts) {
                                n += 1;
                                if !ctx.next_path() {
                                    break;
                                }
                                continue;
                            }
                            pending.get_or_insert(fail("no relation at a copy of the loop head"));
                            n += 1;
                            if !ctx.next_path() {
                                break;
                            }
                            continue;
                        }
                        if let Some((b, pc)) = end.cut {
                            // (A block of the source may have several cut points, one per copy
                            // of the loop head in the binary: the relation there is the
                            // disjunction of theirs, and an arrival has to satisfy one of
                            // them, the one of the address the binary arrived at.)
                            // (In the step, from a state a guess not refuted yet allows, as any
                            // other failure of a path of the step: see `pending`.)
                            match cut_at(cuts, b, pc, end.m.via()) {
                                None if start.is_some() => {
                                    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() && pending.is_none() {
                                        eprintln!(
                                            "    step from cut {start:?} path {:?}: arrives at ({b:x}, {pc:#x})",
                                            &ctx.decisions[..ctx.pos]
                                        );
                                    }
                                    pending.get_or_insert(fail("the two sides arrive at different loops"));
                                }
                                None => return Err(fail("the two sides arrive at different loops")),
                                Some(j) => {
                                    let readers = std::mem::take(&mut end.rt_readers);
                                    let before = cuts[j].refutations();
                                    let r = arrive(ctx, job, &mut cuts[j], &mut end);
                                    if cuts[j].refuted_since(&before) {
                                        refuted_by.entry(j).or_default().insert(ctx.seg);
                                    }
                                    if std::env::var_os("CVERIF_DEBUG_PATHS").is_some() {
                                        let c = &cuts[j];
                                        eprintln!(
                                            "    arrival at ({b:x}, {pc:#x}) from {:x?} via {:x?} by start {start:?} miss {:x?}: refuted c {:?} m {:?} facts {:?}",
                                            c.m_from,
                                            end.m.via(),
                                            job.copy_miss.get(),
                                            c.fail_c.difference(&before.c).collect::<Vec<_>>(),
                                            c.fail_m.difference(&before.m).collect::<Vec<_>>(),
                                            c.fail_facts.difference(&before.facts).collect::<Vec<_>>(),
                                        );
                                    }
                                    // A difference at the arrival on a path where the order of
                                    // evaluation the language leaves open could be told apart
                                    // (`f()->x = a[i]`, with the call able to write `a[i]` as
                                    // far as anyone knows): the path's subtree again in the
                                    // other order, as for a difference inside the segment (see
                                    // `Ctx::flip_order`).  Either order is the source's
                                    // behaviour; every path of the subtree still has to
                                    // arrive or leave correctly in the order chosen.  What the
                                    // arrival refuted in the order dropped is forgotten.
                                    if matches!(r, Err(Stop::Mismatch(..))) && ctx.flip_order() {
                                        cuts[j].restore_refutations(before);
                                        continue;
                                    }
                                    // An arrival that refutes part of the relation, where the
                                    // binary had made the source's decisions of its iteration on
                                    // the way, then went round a loop of its own: it went on
                                    // past a copy of the loop head the cut points miss (gcc's
                                    // jump threading) and arrived an iteration or more later
                                    // than the source.  The copy gets a cut point instead (see
                                    // `Lazy::add_copy`), and the arrival is forgotten with what
                                    // it refuted: the round then changes the cut points and
                                    // proves nothing, and the path is explored again in the
                                    // next.  (Forgetting what an arrival refuted only leaves the
                                    // relation as strong as before, to be checked again by every
                                    // arrival of the rounds to come.)
                                    if !eager
                                        && !dyn_mode
                                        && cuts[j].refuted_since(&before)
                                        && lazy_ok(job, chains)
                                        && let Some(miss) = job.copy_miss.get()
                                        && miss.went_round
                                        && miss.block == b
                                        && let Some((_, test_at, _)) = miss.test
                                        && ctx.check_deadline().is_ok()
                                    {
                                        let at = test_at.max(miss.at);
                                        let assume: Vec<(usize, &Expr, bool)> =
                                            exprs.iter().map(|(e, w, at)| (*at, e, *w)).collect();
                                        let miss = super::CopyMiss { back: None, ..miss };
                                        let added =
                                            lazy.add_copy(ctx, job, chains, pre, (init.as_ref(), &assume), miss, cuts);
                                        ctx.limits.max_depth = depth;
                                        if added {
                                            cuts[j].restore_refutations(before);
                                            ctx.decisions.truncate(at);
                                            n += 1;
                                            if !ctx.next_path() {
                                                break;
                                            }
                                            continue;
                                        }
                                    }
                                    if !readers.is_empty() {
                                        rt_arrivals.push((j, readers));
                                    }
                                    match r {
                                        Err(e @ (Stop::Mismatch(..) | Stop::Inconclusive(_))) if start.is_some() => {
                                            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() && pending.is_none() {
                                                eprintln!(
                                                    "    step from cut {start:?} path {:?}: at the arrival: {e:?}",
                                                    &ctx.decisions[..ctx.pos]
                                                );
                                            }
                                            pending.get_or_insert(e);
                                        }
                                        r => r?,
                                    }
                                }
                            }
                        }
                        proof.paths += 1;
                        proof.cov.extend(end.res.cov);
                        proof.bytes.extend(end.res.insns);
                        proof.bytes.extend(end.res.data);
                    }
                    Err(Stop::Undefined) => {}
                    Err(e @ (Stop::Mismatch(..) | Stop::Inconclusive(_) | Stop::Unsupported(_)))
                        if start.is_some() && !(eager && matches!(e, Stop::Unsupported(_))) =>
                    {
                        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() && pending.is_none() {
                            eprintln!(
                                "    step from cut {start:?} path {:?}: {e:?}",
                                &ctx.decisions[..ctx.pos]
                            );
                        }
                        if pending.is_none() {
                            pending_diff = matches!(e, Stop::Mismatch(..));
                        }
                        pending.get_or_insert(e);
                    }
                    Err(e) => {
                        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                            eprintln!(
                                "    {} path {:?}: {e:?} (revisited {:?}, watching {watch_blocks:x?}, copy miss {:x?})",
                                if start.is_some() { "step" } else { "base case" },
                                ctx.decisions,
                                job.revisited.get(),
                                job.copy_miss.get()
                            );
                        }
                        return Err(e);
                    }
                }
                // A step that has refuted part of a relation, in one of the first rounds: the
                // round changes the relation, so that it proves nothing, and the steps after
                // this one are not run (see above); the rest of this one is not either.  The
                // next round runs it from the start with the relation weakened, and its paths
                // up to here ask what they asked, which the prover remembers.  (Sound as the
                // steps not run: only a round that refutes nothing proves anything, every path
                // of it explored.)  A relation that loses its wrong guesses one path at a time
                // needs a round per path this way: after the first rounds every path of a step
                // is explored, to refute all it can at once.
                if _round < EARLY_ROUNDS && start.is_some() && cuts.iter().any(|c| c.refuted()) {
                    break;
                }
                n += 1;
                if n % 25 == 0 && std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                    eprintln!("    {n} paths from {start:?}, work {}", ctx.work());
                }
                if n > 400 {
                    // A call that can return twice precludes a proof cut at
                    // joins. A peeled dispatch can still be discovering its
                    // inner loops. In either case, retry with any new cut.
                    // This round cannot prove anything while a cut is pending.
                    let peeled = cuts
                        .first()
                        .is_some_and(|c| c.lead == 2 && chains.guarded_dispatch.contains(&c.c_block));
                    if (job.rt_fn || peeled) && lazy.pending() {
                        break;
                    }
                    // Once every loop has a cut, many paths from the entry
                    // can be cheap to check. Allow up to four batches there
                    // or where joins are unavailable, within the same work
                    // and time limits. Otherwise try different cuts sooner.
                    let entry = start.is_none() && watch.is_empty() && !lazy.pending();
                    // A peeled dispatch can cover hundreds of paths even
                    // after its last inner loop is found. Let a larger work
                    // budget pay for those paths, especially when checking
                    // certificates. Keep the same cap on the path count.
                    let allowance = if peeled {
                        (ctx.work_limit / 8).clamp(40_000, 120_000)
                    } else {
                        40_000
                    };
                    if !(entry || job.rt_fn || peeled)
                        || n > 1600
                        || ctx.work().saturating_sub(segment_work) > allowance
                    {
                        return Err(Stop::Truncated("too many paths through a loop body".into()));
                    }
                }
                if !ctx.next_path() {
                    break;
                }
            }
        }
        // The binary may have loaded a field before stores that precede the loop, while
        // the source first reads it in the body. At the first arrival those stores could
        // still have changed the field: the type-based rule can tell two accesses apart
        // only once both have happened. If the base case lost such a relation, try the
        // second arrival on both sides before weakening it. As with a copy added below,
        // this round proves nothing. The next checks every path from entry again, including
        // paths that exit before either arrival. Every step still takes one iteration.
        if _round == 0
            && refuted_by.get(&0).is_some_and(|by| by.contains(&0))
            && !eager
            && !lazy.pending()
            && job.ct.is_none()
            && !job.rt_fn
            && let [cut] = cuts.as_mut_slice()
            && cut.lead == 1
            && !cut.grew
            && cut.lost_field_load(ctx)
        {
            if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                eprintln!("  base case: count second arrivals to check a hoisted field");
            }
            second_arrival = true;
            cut.restore_refutations(Refutations::default());
            continue;
        }
        // A copy entered by given ways (`Cut::m_from`) at which the round refuted every
        // candidate that tied a location of the binary to the source: the way in may not be
        // a boundary of the source's iterations after all (where the binary went, the source
        // may be at one place or another, as the binary has yet to test what decides it).
        // The steps from such a copy start from states nothing ties to the source, and their
        // arrivals refute the relations of the others: of the copies left with nothing, the
        // one whose steps refuted the relations of the most others (then the one refuted from
        // the most starts) is taken for the wrong one.  Its arrivals no longer count
        // (`Cut::retired`), and what the round refuted, from segments cut there, is forgotten
        // as below.  It may be added again, with a relation guessed afresh from another path,
        // twice at most (`Lazy::revive`).  (Sound as any choice of cut points; one per round,
        // of which there are at most 60.)  Only in a round that added no cut point: in one
        // that did, the arrivals may have come late, and what they refuted is forgotten
        // anyway.
        if !eager && !dyn_mode && lazy_ok(job, chains) && !lazy.pending() {
            // (a source location the round leaves no value for, which no location of the
            // binary is tied to any more)
            let untied = |c: &Cut| {
                let moving = |j: usize| {
                    (0..c.c_locs[j].cands.len()).all(|n| c.fail_c.contains(&(j, n)))
                        && c.m_locs.iter().enumerate().any(|(i, l)| {
                            l.cands
                                .iter()
                                .enumerate()
                                .any(|(n, k)| cand_reads(k, j) && c.fail_m.contains(&(i, n)))
                        })
                };
                let held = |j: usize| {
                    c.m_locs.iter().enumerate().any(|(i, l)| {
                        l.cands
                            .iter()
                            .enumerate()
                            .any(|(n, k)| cand_reads(k, j) && !c.fail_m.contains(&(i, n)))
                    })
                };
                (0..c.c_locs.len()).any(|j| moving(j) && !held(j))
            };
            let worst = (0..cuts.len())
                .filter(|&j| !cuts[j].retired && !cuts[j].m_from.is_empty() && !lazy.retire.contains(&j))
                .filter(|&j| untied(&cuts[j]))
                .max_by_key(|&j| {
                    let seg = j as u32 + 1;
                    let damage = refuted_by
                        .iter()
                        .filter(|(k, by)| **k != j && by.contains(&seg))
                        .count();
                    (damage, refuted_by.get(&j).map_or(0, |s| s.len()), j)
                });
            if let Some(j) = worst {
                if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                    eprintln!(
                        "  cut point {j} at {:#x}: nothing ties the binary to the source (refuted from {:?}), retired",
                        cuts[j].m_pc,
                        refuted_by.get(&j)
                    );
                }
                lazy.retire.push(j);
                lazy.copied = true;
                // (at most twice for the same copy)
                let (b, pc, from) = (cuts[j].c_block, cuts[j].m_pc, cuts[j].m_from.clone());
                if cuts
                    .iter()
                    .filter(|c| (c.c_block, c.m_pc) == (b, pc) && c.m_from == from)
                    .count()
                    < 3
                {
                    revive.extend(from.iter().map(|&v| (b, pc, v)));
                }
            }
        }
        // A round that found a copy of a loop head the cut points missed (or retired one):
        // its arrivals may have come an iteration or more late, past that copy (gcc's jump
        // threading), and what they refuted is no evidence against the relation.  It is
        // forgotten, and the next round, with the copy cut, checks the relation again.
        // (Refuting less only keeps the relation as strong as it was; every arrival of the
        // rounds to come checks it, and only a round that changes nothing proves anything.)
        if lazy.copied {
            for cut in cuts.iter_mut() {
                cut.restore_refutations(Refutations::default());
            }
        }
        crate::workprof::note(|| {
            let mut w = String::new();
            for c in cuts.iter() {
                for (k, n) in [
                    ('c', c.fail_c.len()),
                    ('m', c.fail_m.len()),
                    ('f', c.fail_facts.len()),
                    ('v', c.fail_vfacts.len()),
                    ('i', c.fail_inputs.len()),
                    ('o', c.fail_old.len()),
                    ('p', usize::from(c.fail_pred)),
                    ('w', usize::from(c.fail_world)),
                    ('s', c.fail_stable_cells.len()),
                    ('g', usize::from(c.grew)),
                ] {
                    if n > 0 {
                        w.push_str(&format!("{k}{n}"));
                    }
                }
            }
            if !lazy.cuts.is_empty() {
                w.push_str(&format!("L{}", lazy.cuts.len()));
            }
            if !lazy.retire.is_empty() {
                w.push('X');
            }
            if pending.is_some() {
                w.push(if pending_diff { '!' } else { '?' });
            }
            format!("r{_round}:{}{w}", ctx.work() - round_w0)
        });
        // (Whether the round changes more than what it drops from the relations, see below.)
        let reshaped = !lazy.cuts.is_empty() || !lazy.retire.is_empty() || lazy.copied || cuts.iter().any(|c| c.grew);
        // Drop what was refuted; done when nothing was.
        let mut changed = !lazy.cuts.is_empty();
        adding = changed;
        if changed && std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
            for c in &lazy.cuts {
                eprintln!("  round {_round}: cut point added at ({:x}, {:#x})", c.c_block, c.m_pc);
            }
        }
        for j in std::mem::take(&mut lazy.retire) {
            cuts[j].retired = true;
            changed = true;
        }
        cuts.append(&mut lazy.cuts);
        revive.retain(|&(b, pc, v)| {
            !cuts
                .iter()
                .any(|c| !c.retired && c.c_block == b && c.m_pc == pc && c.m_from.contains(&v))
        });
        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
            for cut in cuts.iter() {
                eprintln!(
                    "  round {_round} cut ({}, {:#x}): refuted source {:?} machine {:?} facts {:?} vfacts {:?}/{} inputs {:?}/{} pred {} world {} grew {}",
                    cut.c_block,
                    cut.m_pc,
                    cut.fail_c,
                    cut.fail_m,
                    cut.fail_facts,
                    cut.fail_vfacts,
                    cut.vfacts.len(),
                    cut.fail_inputs,
                    cut.inputs.len(),
                    cut.fail_pred,
                    cut.fail_world,
                    cut.grew
                );
            }
        }
        for cut in cuts.iter_mut() {
            // (highest index first, so that the others keep their places)
            for (i, n) in std::mem::take(&mut cut.fail_c).into_iter().rev() {
                cut.c_locs[i].cands.remove(n);
                changed = true;
            }
            for (i, n) in std::mem::take(&mut cut.fail_m).into_iter().rev() {
                cut.m_locs[i].cands.remove(n);
                changed = true;
            }
            let dead = std::mem::take(&mut cut.fail_vfacts);
            if !dead.is_empty() {
                let mut k = 0;
                cut.vfacts.retain(|_| {
                    k += 1;
                    !dead.contains(&(k - 1))
                });
                changed = true;
            }
            let dead = std::mem::take(&mut cut.fail_inputs);
            if !dead.is_empty() {
                let mut k = 0;
                cut.inputs.retain(|_| {
                    k += 1;
                    !dead.contains(&(k - 1))
                });
                changed = true;
            }
            let dead = std::mem::take(&mut cut.fail_pures);
            if !dead.is_empty() {
                let mut k = 0;
                cut.pures.retain(|_| {
                    k += 1;
                    !dead.contains(&(k - 1))
                });
                changed = true;
            }
            for k in std::mem::take(&mut cut.fail_stable_cells).into_iter().rev() {
                cut.stable_cells.remove(k);
                changed = true;
            }
            let dead = std::mem::take(&mut cut.fail_facts);
            if !dead.is_empty() {
                let mut k = 0;
                cut.facts.retain(|_| {
                    k += 1;
                    !dead.contains(&(k - 1))
                });
                changed = true;
            }
            if std::mem::take(&mut cut.fail_pred) {
                cut.pred = None;
                changed = true;
            }
            if std::mem::take(&mut cut.fail_world) {
                cut.world_same = false;
                changed = true;
            }
            let dead = std::mem::take(&mut cut.fail_old);
            if !dead.is_empty() {
                cut.not_old.extend(dead);
                changed = true;
            }
            changed |= std::mem::take(&mut cut.grew);
            let (fc, fm) = (std::mem::take(&mut cut.ct_fail_c), std::mem::take(&mut cut.ct_fail_m));
            changed |= !fc.is_empty() || !fm.is_empty();
            cut.ct_c.extend(fc);
            cut.ct_m.extend(fm);
            if std::mem::take(&mut cut.ct_fail_world) {
                cut.ct_world = true;
                changed = true;
            }
            // An arrival of a step took more as secret than the steps started with: the
            // steps again from the larger join (see `ct::Checker::begin_step_from`).
            if stepped && !cut.ct_start.covers(&cut.ct_seen) {
                changed = true;
            }
        }
        let shared_more = share_choices(cuts, &mut shared);
        changed |= shared_more;
        // A path of a step that differs inside its segment, in a round whose only change is
        // what it drops from the relations: the attempt fails now rather than rounds later.
        // Dropping facts only adds start states (a location loses a candidate and is freer,
        // see `start_state`), so the state the path differed from is still one the next round
        // starts from, with the same cut points, and the same difference stops the round that
        // refutes nothing.  (Not a difference at an arrival, which a later round may take for a
        // cell the binary stores late, see `arrive`; not the prover giving up; and not in a
        // round that adds cut points, retires one, forgets refutations or adds facts, which
        // change the segments or the start states otherwise.)  Failing sooner never proves
        // more: this only leaves the budget to the attempts after this one.
        if changed
            && pending_diff
            && !reshaped
            && !shared_more
            && job.ct.is_none()
            && let Some(e) = pending.take()
        {
            crate::workprof::note(|| "ff".into());
            return Err(e);
        }
        if !changed {
            if pending.is_none() {
                rt_arrivals_read(job, cuts, &rt_arrivals);
            }
            return match pending {
                Some(e) => Err(e),
                None => Ok(proof),
            };
        }
    }
    if adding {
        chains.rounds_full.set(most);
    }
    Err(Stop::Truncated("the loop relation did not stabilise".into()))
}

/// A read of an unsigned count through a pointer parameter, such as
/// p->table.count. The pointer must not change, and the stores of the
/// body must be disjoint from that field (checked in size_assumption).
/// Rely on type-based disjointness only for known strict GCC builds,
/// with neither unions nor may_alias types along the access path.
/// (The unit of every frame, below: what another unit was built with, or
/// Rust code elsewhere in the program, takes nothing from GCC's rule there.)
fn count_field(job: &Job, frames: &[Frame], e: &Expr) -> Option<u32> {
    let p = job.prog;
    if job.env.aliasing != crate::c::exec::Aliasing::Compiler
        || !matches!(
            p.ty(e.ty),
            Type::Int {
                signed: false,
                size: 4,
                ..
            }
        )
    {
        return None;
    }
    for frame in frames {
        let fid = frame.fid as usize;
        let u = p
            .func_def_unit
            .get(fid)
            .copied()
            .flatten()
            .or_else(|| p.func_unit.get(fid).copied())? as usize;
        if !p.unit_gcc_aliasing.get(u).copied().unwrap_or(false)
            || p.unit_aliasing_guessed.get(u).copied().unwrap_or(false)
        {
            return None;
        }
    }
    let EK::Load(x) = &e.kind else { return None };
    let mut v = x.as_ref();
    while let EK::Member(base, _) = &v.kind {
        let Type::Record(r) = p.ty(base.ty) else { return None };
        if p.records[*r as usize].is_union
            || p.records[*r as usize].anon.iter().any(|a| a.union)
            || p.is_volatile(v.ty)
            || p.is_atomic(v.ty)
        {
            return None;
        }
        v = base;
    }
    if p.aliases_all(x.ty) || p.aliases_all(v.ty) {
        return None;
    }
    let EK::Deref(addr) = &v.kind else { return None };
    let EK::Load(ptr) = &addr.kind else { return None };
    let EK::Local(id) = ptr.kind else { return None };
    let f = &p.funcs[frames.last()?.fid as usize];
    ((id as usize) < f.nparams
        && !p.is_volatile(ptr.ty)
        && !p.is_atomic(ptr.ty)
        && !p.is_volatile(v.ty)
        && !p.is_atomic(v.ty))
    .then_some(id)
}

/// An inline predicate whose return expression always computes p[i].
/// Only a direct, followed call and an unmodified 32-bit unsigned
/// parameter count. Conditional operands need not evaluate their index.
fn predicate_stride(job: &Job, callee: &Expr, args: &[Expr], index: u32) -> Option<u32> {
    use crate::c::ast::OpKind;
    let EK::Addr(x) = &callee.kind else { return None };
    let EK::Func(fid) = x.kind else { return None };
    let p = job.prog;
    let f = &p.funcs[fid as usize];
    if !f.is_static || f.opaque || job.opaque[fid as usize] || f.unsupported.is_some() {
        return None;
    }
    let first = f.body.as_ref()?.blocks.first()?;
    let Term::Ret(Some(ret)) = &first.term else { return None };
    fn pure(p: &Program, e: &Expr) -> bool {
        match &e.kind {
            EK::Const(_) | EK::Local(_) => true,
            EK::Load(x) => !p.is_volatile(x.ty) && !p.is_atomic(x.ty) && pure(p, x),
            EK::Member(..)
            | EK::Deref(_)
            | EK::Cast(_)
            | EK::LogNot(_)
            | EK::Bin(..)
            | EK::PtrAdd(..)
            | EK::LogAnd(..)
            | EK::LogOr(..) => e.children().into_iter().all(|x| pure(p, x)),
            _ => false,
        }
    }
    if !pure(p, ret)
        || first
            .ops
            .iter()
            .any(|op| !matches!(&op.kind, OpKind::Eval(e) if pure(p,e)))
    {
        return None;
    }
    fn size(e: &Expr, j: u32) -> Option<u32> {
        match &e.kind {
            EK::PtrAdd(_, i, z) if matches!(&i.kind, EK::Load(x) if matches!(x.kind, EK::Local(k) if k == j)) => {
                Some(*z)
            }
            EK::LogAnd(x, _) | EK::LogOr(x, _) => size(x, j),
            _ => e.children().into_iter().find_map(|x| size(x, j)),
        }
    }
    args.iter().take(f.nparams).enumerate().find_map(|(j, a)| {
        if matches!(&a.kind, EK::Load(x) if matches!(x.kind, EK::Local(k) if k == index))
            && matches!(
                p.ty(f.locals[j].ty),
                Type::Int {
                    signed: false,
                    size: 4,
                    ..
                }
            )
        {
            size(ret, j as u32)
        } else {
            None
        }
    })
}

/// What the size limit of objects says about a counted loop, as a condition on the source's
/// state that holds at every point of the loop in an execution without undefined behaviour.
///
/// The loop must be `while (i < n) { ... }` with `i` and `n` unsigned 32-bit locals, not volatile, whose
/// address is never taken, or an invariant count field (see `count_field`). In the body,
/// calls other than pure index predicates (see `predicate_stride`) are excluded, `n` cannot change, and
/// every way round (the body may branch, but no block of it leaves the loop and none goes round
/// a loop of its own) increments `i` by one exactly once and computes some `p + i` with
/// elements of `size` bytes (the least such size of all the ways is the one used).  Then,
/// from any point of the loop where
/// `i < n`, nothing can stop the loop before the iteration with `i == n - 1` has run (or it
/// is running), and that iteration computes a pointer `(n - 1) * size` bytes or more into an
/// object, or the behaviour is undefined (C11 6.5.6p8).  An object lies in the address
/// space with the address one past its end (which C requires to exist and compare above
/// every element): on this ABI pointers are 32 bits (AAPCS), so it is at most `2^32 - 1`
/// bytes and `(n - 1) * size <= 2^32 - 1`: `i >= n || n <= (2^32 - 1) / size + 1` (or
/// `n <= (2^32 - 1) / size` where every way round also reads or writes the element `p[i]`
/// itself, whose bytes are then all in the object).  That
/// is what the address space allows, nothing assumed of the compiler (GCC's own limit,
/// `PTRDIFF_MAX`, is not: an object larger than that is not undefined in C).  Compilers
/// rely on a bound when they replace the test `i < n` by a comparison of a walking pointer
/// with an end pointer, which is the same test only if `n * size` does not wrap: where
/// this bound does not show it, such a loop is not proved.
///
/// A straight-line body that accesses an element at an index of the form
/// `i + offset` or `offset - i` through an unchanged pointer also gives a
/// bound. The remaining iterations access distinct elements in one object,
/// so `(n - i) * size` must fit even when `n * size` need not fit.
fn size_assumption(job: &Job, chains: &Chains, l: &CLoop) -> Option<(Expr, bool)> {
    use crate::c::ast::OpKind;
    let p = job.prog;
    let (_, body) = chains.body(p, l.head)?;
    let frames = chains.frames.get(cut_chain(l.head))?;
    let l = &l.local();
    let Term::Br(cond, t, e) = &body.blocks[l.head].term else {
        return None;
    };
    if (l.head != 0 && l.inside.contains(&0)) || !l.inside.contains(t) || l.inside.contains(e) {
        return None;
    }
    let EK::Bin(BinOp::Lt, a, b) = &cond.kind else {
        return None;
    };
    let local = |x: &Expr| match &x.kind {
        EK::Load(v) => match v.kind {
            EK::Local(i)
                if p.is_integer(x.ty)
                    && p.bits(x.ty) == 32
                    && !p.is_signed(x.ty)
                    && !p.is_volatile(v.ty)
                    && !p.is_atomic(v.ty) =>
            {
                Some(i)
            }
            _ => None,
        },
        _ => None,
    };
    let i = local(a)?;
    let n = local(b).or_else(|| count_field(job, frames, b))?;
    let field = local(b).is_none();
    // Everything evaluated in the loop, and what the rest of the function does with `i` and `n`.
    struct Seen {
        field: bool,
        i: u32,
        n: u32,
        bad: bool,
        steps: usize,
        size: Option<u32>,
        /// The element size of a `p[i]` accessed whole (read or written), not only computed.
        dsize: Option<u32>,
    }
    fn walk(job: &Job, e: &Expr, always: bool, in_loop: bool, s: &mut Seen) {
        let p = job.prog;
        let is = |x: &Expr, v: u32| matches!(x.kind, EK::Local(w) if w == v);
        // (`p[i]` as an lvalue: the element itself, of `size` bytes, at `p + i`)
        // Casting to signed can turn a large positive index into
        // a small negative displacement from an interior pointer.
        let element = |x: &Expr, s: &Seen| -> Option<u32> {
            let EK::Deref(a) = &x.kind else { return None };
            let EK::PtrAdd(_, idx, size) = &a.kind else {
                return None;
            };
            let mut y: &Expr = idx;
            while let EK::Cast(z) = &y.kind {
                if !matches!(
                    p.ty(p.unqual(y.ty)),
                    Type::Int {
                        size: 4,
                        signed: false,
                        ..
                    }
                ) {
                    return None;
                }
                y = z;
            }
            match &y.kind {
                EK::Load(v) if is(v, s.i) && p.size_of(x.ty) == Some(*size) => Some(*size),
                _ => None,
            }
        };
        if in_loop
            && always
            && let EK::Load(x) | EK::Assign(x, _) | EK::AssignOp(x, _, _) = &e.kind
            && let Some(z) = element(x, s)
        {
            s.dsize = Some(s.dsize.map_or(z, |w| w.max(z)));
        }
        match &e.kind {
            EK::Addr(x) if is(x, s.i) || is(x, s.n) => s.bad = true,
            // A parameter with no assignment and no address taken
            // keeps the pointer passed in at entry. Its target cannot
            // be a local of this activation. The only indirect stores
            // allowed in this loop are through integer lvalues of an
            // incompatible, non-character type.
            EK::Assign(x, _) | EK::AssignOp(x, _, _) if s.field && is(x, s.n) => s.bad = true,
            EK::Asm(..) | EK::AsmBlock(..) if s.field => s.bad = true,
            _ if !in_loop => {}
            EK::Assign(x, _) | EK::AssignOp(x, _, _) if s.field && !matches!(x.kind, EK::Local(_)) => {
                s.bad |= crate::c::exec::access_base(x) != x.ty
                    || !matches!(x.kind, EK::Deref(_))
                    || p.aliases_all(x.ty)
                    || !matches!(p.ty(x.ty), Type::Int { size: 2 | 8, .. });
            }
            EK::Call(f, args) if always && s.field => match predicate_stride(job, f, args, s.i) {
                Some(z) => s.size = Some(s.size.map_or(z, |w| w.max(z))),
                None => s.bad = true,
            },
            EK::Call(..) | EK::Asm(..) | EK::VaArg(..) | EK::VaStart(..) | EK::Alloca(..) | EK::Compound { .. } => {
                s.bad = true
            }
            EK::Assign(x, _) if is(x, s.i) || is(x, s.n) => s.bad = true,
            EK::AssignOp(x, v, _) if is(x, s.n) || (is(x, s.i) && !always) => {
                let _ = v;
                s.bad = true
            }
            EK::AssignOp(x, v, _) if is(x, s.i) => match &v.kind {
                EK::Bin(BinOp::Add, a, b) if matches!(a.kind, EK::Prev) => {
                    let mut one: &Expr = b;
                    while let EK::Cast(y) = &one.kind {
                        one = y;
                    }
                    if matches!(one.kind, EK::Const(1)) {
                        s.steps += 1
                    } else {
                        s.bad = true
                    }
                }
                _ => s.bad = true,
            },
            EK::PtrAdd(_, idx, size) if always => {
                // (the index itself, not a narrower view of it)
                let mut x: &Expr = idx;
                let mut whole = true;
                while let EK::Cast(y) = &x.kind {
                    whole &= matches!(
                        p.ty(p.unqual(x.ty)),
                        Type::Int {
                            size: 4,
                            signed: false,
                            ..
                        }
                    );
                    x = y;
                }
                if let EK::Load(v) = &x.kind
                    && is(v, s.i)
                    && whole
                {
                    s.size = Some(s.size.map_or(*size, |z| z.max(*size)));
                }
            }
            _ => {}
        }
        match &e.kind {
            // Only the first operand is evaluated every time.
            EK::LogAnd(a, b) | EK::LogOr(a, b) => {
                walk(job, a, always, in_loop, s);
                walk(job, b, false, in_loop, s);
            }
            EK::Cond(a, b, c) => {
                walk(job, a, always, in_loop, s);
                walk(job, b, false, in_loop, s);
                walk(job, c, false, in_loop, s);
            }
            _ => e.children().into_iter().for_each(|c| walk(job, c, always, in_loop, s)),
        }
    }
    let mut s = Seen {
        field,
        i,
        n,
        bad: false,
        steps: 0,
        size: None,
        dsize: None,
    };
    // Per block of the loop: the increments of `i`, the element size of a `p + i` it
    // computes every time it runs, and that of a `p[i]` it accesses every time it runs.
    let mut per: BTreeMap<usize, (usize, Option<u32>, Option<u32>)> = BTreeMap::new();
    for (k, b) in body.blocks.iter().enumerate() {
        let in_loop = l.inside.contains(&k);
        let (steps, size, dsize) = (s.steps, s.size, s.dsize);
        (s.steps, s.size, s.dsize) = (0, None, None);
        for op in &b.ops {
            match &op.kind {
                OpKind::Eval(e) => walk(job, e, true, in_loop, &mut s),
                OpKind::Init { var, items, .. } => {
                    s.bad |= (in_loop && *var == i) || ((in_loop || field) && *var == n);
                    items.iter().for_each(|x| walk(job, &x.1, true, in_loop, &mut s));
                }
            }
        }
        match &b.term {
            Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => walk(job, e, true, in_loop, &mut s),
            _ => {}
        }
        if in_loop {
            per.insert(k, (s.steps, s.size, s.dsize));
        }
        (s.steps, s.size, s.dsize) = (steps + s.steps, size.max(s.size), dsize.max(s.dsize));
    }
    // The body may branch (an `if` in it), as long as every way round the loop, from the
    // head back to it, increments `i` exactly once and computes some `p + i`, and nothing
    // in it leaves the loop or goes round a loop of its own (which might never end): the
    // ways round are the paths of an acyclic graph, followed with what each has seen so far.
    // (A way that increments twice, or not at all, or computes no `p + i`, gives no bound.)
    let head = l.head;
    let mut sizes: Option<u32> = None;
    // (the least element size of a `p[i]` accessed on every way round, if every way has one)
    let mut dsizes: Option<Option<u32>> = None;
    // (block, increments so far, element sizes seen so far): every state is explored once
    let mut seen: HashSet<(usize, usize, Option<u32>, Option<u32>)> = HashSet::new();
    let at_head = per.get(&head).copied().unwrap_or((0, None, None));
    // At a cut before a header increment, the next test may fail
    // without computing the indexed address even when i < n.
    if at_head.0 != 0 {
        return None;
    }
    let mut work = vec![(*t, at_head.0, at_head.1, at_head.2)];
    let mut uses_relative = false;
    while let Some((k, steps, size, dsize)) = work.pop() {
        if k == head {
            // (back at the head: one way round)
            let (z, dsize) = match size {
                Some(z) => (z, dsize),
                None => {
                    if field {
                        return None;
                    }
                    let z = relative_access(p, body, l, i)?;
                    uses_relative = true;
                    (z, Some(z))
                }
            };
            if steps != 1 {
                return None;
            }
            sizes = Some(sizes.map_or(z, |w| w.min(z)));
            dsizes = Some(match (dsizes, dsize) {
                (None, d) => d,
                (Some(Some(w)), Some(d)) => Some(w.min(d)),
                _ => None,
            });
            continue;
        }
        if !l.inside.contains(&k) {
            return None;
        }
        if !seen.insert((k, steps, size, dsize)) {
            continue;
        }
        if seen.len() > 4096 {
            return None;
        }
        let (st, sz, dz) = per.get(&k).copied().unwrap_or((0, None, None));
        let (steps, size, dsize) = ((steps + st).min(2), size.max(sz), dsize.max(dz));
        let b = &body.blocks[k];
        if matches!(b.term, Term::Ret(_) | Term::Unreachable) {
            return None;
        }
        for next in successors(&b.term) {
            work.push((next, steps, size, dsize));
        }
    }
    // No cycle inside the body other than through the head.
    if body_has_cycle(body, l, *t) {
        return None;
    }
    let dsize = dsizes.flatten();
    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
        eprintln!(
            "counted loop at block {}: size {:?} accessed {:?} bad {} steps {}",
            l.head, sizes, dsize, s.bad, s.steps
        );
    }
    let size = sizes.filter(|&z| z >= 2 && !s.bad)?;
    let with = |kind: EK| Expr {
        kind,
        ty: cond.ty,
        loc: cond.loc,
    };
    // Where every way round also accesses the element `p[i]` itself (reads or writes its
    // `dsize` bytes), the iteration with `i == n - 1` accesses `dsize` bytes that end
    // `n * dsize` bytes or more into an object, which are all inside it (C11 6.5.6p8, 6.5.3.2p4:
    // an access outside the object is undefined), so `n * dsize <= 2^32 - 1` as well: one
    // element fewer than the pointer alone allows.  (A `p` that is not at the start of its
    // object puts the element further in: the bound only grows tighter.  An increment of `i`
    // made before the access in the way round has it access `p[n]`: further in again.)
    let bound = match dsize {
        Some(d) if d >= 1 => (((1u64 << 32) - 1) / size as u64 + 1).min(((1u64 << 32) - 1) / d as u64),
        _ => ((1u64 << 32) - 1) / size as u64 + 1,
    };
    let limit = Expr {
        kind: EK::Const(bound),
        ty: b.ty,
        loc: b.loc,
    };
    let done = with(EK::Bin(BinOp::Le, b.clone(), a.clone()));
    let count = if uses_relative {
        Box::new(Expr {
            kind: EK::Bin(BinOp::Sub, b.clone(), a.clone()),
            ty: b.ty,
            loc: cond.loc,
        })
    } else {
        b.clone()
    };
    let small = with(EK::Bin(BinOp::Le, count, Box::new(limit)));
    Some((with(EK::Bin(BinOp::Or, Box::new(done), Box::new(small))), field))
}

/// The size of an element accessed on every iteration at a fixed base and an
/// index with exactly one occurrence of the induction variable as an addend or
/// subtrahend. The body must follow a single sequence, so the same access
/// executes before or after the increment on every iteration.
fn relative_access(p: &Program, body: &Body, l: &CLoop, index: u32) -> Option<u32> {
    fn local(e: &Expr) -> Option<u32> {
        match e.kind {
            EK::Local(v) => Some(v),
            _ => None,
        }
    }
    fn changes(e: &Expr, in_loop: bool, changed: &mut HashSet<u32>) {
        let v = match &e.kind {
            EK::Addr(v) => local(v),
            EK::Assign(v, _) | EK::AssignOp(v, _, _) if in_loop => local(v),
            _ => None,
        };
        changed.extend(v);
        for child in e.children() {
            changes(child, in_loop, changed);
        }
    }
    fn depends(p: &Program, e: &Expr, index: u32, changed: &HashSet<u32>) -> Option<bool> {
        if p.bits(e.ty) != 32 || !p.is_integer(e.ty) {
            return None;
        }
        match &e.kind {
            EK::Const(_) => Some(false),
            EK::Cast(v) => depends(p, v, index, changed),
            EK::Load(v) if !p.is_volatile(v.ty) => {
                let v = local(v)?;
                if v == index {
                    Some(true)
                } else {
                    (!changed.contains(&v)).then_some(false)
                }
            }
            EK::Bin(BinOp::Add | BinOp::Sub, a, b) => {
                let a = depends(p, a, index, changed)?;
                let b = depends(p, b, index, changed)?;
                (!(a && b)).then_some(a || b)
            }
            _ => None,
        }
    }
    fn accessed(p: &Program, e: &Expr, index: u32, changed: &HashSet<u32>) -> Option<u32> {
        if let EK::Load(x) | EK::Assign(x, _) | EK::AssignOp(x, _, _) = &e.kind
            && let EK::Deref(a) = &x.kind
            && let EK::PtrAdd(base, offset, size) = &a.kind
            && let EK::Load(v) = &base.kind
            && let Some(base) = local(v)
            && !p.is_volatile(v.ty)
            && !changed.contains(&base)
            && p.size_of(x.ty) == Some(*size)
            && depends(p, offset, index, changed) == Some(true)
        {
            return Some(*size);
        }
        match &e.kind {
            EK::LogAnd(a, _) | EK::LogOr(a, _) | EK::Cond(a, _, _) => accessed(p, a, index, changed),
            _ => e
                .children()
                .into_iter()
                .filter_map(|c| accessed(p, c, index, changed))
                .max(),
        }
    }

    let head = &body.blocks[l.head];
    if !head.ops.is_empty()
        || body.blocks.iter().enumerate().any(|(at, b)| {
            !l.inside.contains(&at) && successors(&b.term).iter().any(|t| *t != l.head && l.inside.contains(t))
        })
    {
        return None;
    }
    let Term::Br(_, mut at, _) = head.term else {
        return None;
    };
    let mut path = Vec::new();
    while at != l.head {
        if path.contains(&at) || !l.inside.contains(&at) {
            return None;
        }
        path.push(at);
        let Term::Jump(next) = body.blocks[at].term else {
            return None;
        };
        at = next;
    }
    let mut changed = HashSet::new();
    for (at, block) in body.blocks.iter().enumerate() {
        let in_loop = l.inside.contains(&at);
        for op in &block.ops {
            if let crate::c::ast::OpKind::Init { var, .. } = &op.kind
                && in_loop
            {
                changed.insert(*var);
            }
        }
        for op in 0..=block.ops.len() {
            for e in crate::c::exec::op_exprs(block, op) {
                changes(e, in_loop, &mut changed);
            }
        }
    }
    path.into_iter()
        .flat_map(|at| {
            let block = &body.blocks[at];
            (0..block.ops.len()).flat_map(|op| crate::c::exec::op_exprs(block, op))
        })
        .filter_map(|e| accessed(p, e, index, &changed))
        .max()
}

/// Whether the blocks of loop `l` other than its head, entered at `from`, have a cycle of
/// their own (a loop inside the body).
fn body_has_cycle(body: &Body, l: &CLoop, from: usize) -> bool {
    // (0 not seen, 1 on the current way, 2 done)
    let mut state: BTreeMap<usize, u8> = BTreeMap::new();
    let mut stack: Vec<(usize, Vec<usize>)> = vec![(from, successors(&body.blocks[from].term))];
    state.insert(from, 1);
    while let Some((k, next)) = stack.last_mut() {
        match next.pop() {
            Some(x) if x == l.head || !l.inside.contains(&x) => {}
            Some(x) => match state.get(&x).copied().unwrap_or(0) {
                0 => {
                    state.insert(x, 1);
                    let succ = successors(&body.blocks[x].term);
                    stack.push((x, succ));
                }
                1 => return true,
                _ => {}
            },
            None => {
                state.insert(*k, 2);
                stack.pop();
            }
        }
    }
    false
}

/// The loops of the functions the source follows into from the innermost function of call
/// stack `k` (calls it makes that the binary does not make: it has them inline), each with
/// its cut blocks named by the call stack (see `Chains`), at most three calls deep.  Only
/// calls an activation can stop inside of and be resumed from are followed (`resumable`).
/// Calls whose arguments are all constants come last, after every other call of the
/// function and what it leads to: what such a callee does is most often settled without a
/// branch (`MP_ERROR_TEXT("...")` is a chain of `strcmp` with a string literal, folded by
/// the compiler), and its loops would otherwise take the places of call stacks (at most
/// `stack_max`) before the calls whose loops the binary has inline are reached.  A call
/// that leads to a loop and finds no place left is noted (`Chains::stacks_full`) for the
/// report.  (Which loops are candidates decides only what can be proved: every cut is
/// proved as it is.)
fn callee_loops(job: &Job, chains: &mut Chains, k: usize, out: &mut Vec<CLoop>) {
    let mut room = Stacks {
        max: stack_max(job, chains.range),
        led: HashMap::new(),
    };
    callee_loops_in(job, chains, k, out, false, &mut room);
    callee_loops_in(job, chains, k, out, true, &mut room);
}

/// The call stacks `callee_loops` may register.
struct Stacks {
    /// See `stack_max`.
    max: usize,
    /// What `leads_to_loop` found of a function called at a depth.
    led: HashMap<(u32, usize), bool>,
}

/// Does following `g`, called from call stack `frames` with `depth` calls on it, lead to a
/// loop `callee_loops` would register: one of its own, or of a function it calls in turn?
/// Asked once per function and depth (`led`): this is for the report only, and the answer
/// depends on the call stack only where a function calls itself through others.
fn leads_to_loop(job: &Job, frames: &[Frame], g: u32, depth: usize, led: &mut HashMap<(u32, usize), bool>) -> bool {
    if let Some(&known) = led.get(&(g, depth)) {
        return known;
    }
    let p = job.prog;
    let Some(body) = &p.funcs[g as usize].body else {
        return false;
    };
    let mut found = !c_loops(body).is_empty();
    if !found && depth < 3 {
        let mut frames = frames.to_vec();
        frames.push(Frame {
            fid: g,
            suffix: String::new(),
        });
        'calls: for (b, blk) in body.blocks.iter().enumerate() {
            for op in 0..=blk.ops.len() {
                for call in 0..crate::c::exec::site_calls(blk, op).len() {
                    let site = Site { block: b, op, call };
                    let Some((_, h)) = crate::c::exec::resumable(p, g, &site) else {
                        continue;
                    };
                    let h = (job.env.alias_of.get(h as usize).copied().flatten()).unwrap_or(h);
                    if followed(job, &frames, h) && leads_to_loop(job, &frames, h, depth + 1, led) {
                        found = true;
                        break 'calls;
                    }
                }
            }
        }
    }
    led.insert((g, depth), found);
    found
}

/// May `callee_loops` follow a call of `g` made from call stack `frames`?
fn followed(job: &Job, frames: &[Frame], g: u32) -> bool {
    let gf = &job.prog.funcs[g as usize];
    gf.body.as_ref().is_some_and(|b| b.blocks.len() <= BLOCK_MASK)
        && !gf.opaque
        && !job.opaque.get(g as usize).copied().unwrap_or(true)
        && gf.unsupported.is_none()
        && !frames.iter().any(|f| f.fid == g)
}

/// One pass of `callee_loops`: without the calls whose arguments are all constants, or
/// (`last`) with them, going through the call stacks the first pass registered again.
fn callee_loops_in(job: &Job, chains: &mut Chains, k: usize, out: &mut Vec<CLoop>, last: bool, room: &mut Stacks) {
    let p = job.prog;
    let fid = chains.frames[k].last().expect("an activation").fid;
    let Some(body) = &p.funcs[fid as usize].body else {
        return;
    };
    for (b, blk) in body.blocks.iter().enumerate() {
        for op in 0..=blk.ops.len() {
            for call in 0..crate::c::exec::site_calls(blk, op).len() {
                let site = Site { block: b, op, call };
                let Some((e, g)) = crate::c::exec::resumable(p, fid, &site) else {
                    if !last && std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                        eprintln!(
                            "callee loops: the call at {site:?} of {} cannot be resumed: {:?}",
                            p.funcs[fid as usize].name,
                            crate::c::exec::op_exprs(&body.blocks[b], op)
                        );
                    }
                    continue;
                };
                let mut sites = chains.sites[k].clone();
                sites.push(site);
                if last && let Some(kk) = chains.sites.iter().position(|s| *s == sites) {
                    // (registered by the first pass)
                    if chains.sites[kk].len() < 3 {
                        callee_loops_in(job, chains, kk, out, last, room);
                    }
                    continue;
                }
                if !last && matches!(&e.kind, EK::Call(_, args) if args.iter().all(constant_arg)) {
                    continue;
                }
                let g = (job.env.alias_of.get(g as usize).copied().flatten()).unwrap_or(g);
                let gf = &p.funcs[g as usize];
                let Some(gbody) = &gf.body else { continue };
                if !followed(job, &chains.frames[k], g) {
                    continue;
                }
                if chains.sites.len() >= room.max {
                    if !chains.stacks_full && leads_to_loop(job, &chains.frames[k], g, sites.len(), &mut room.led) {
                        chains.stacks_full = true;
                    }
                    continue;
                }
                let kk = chains.sites.len();
                chains.sites.push(sites);
                let mut frames = (*chains.frames[k]).clone();
                frames.push(Frame {
                    fid: g,
                    suffix: format!("c{kk}"),
                });
                chains.frames.push(std::rc::Rc::new(frames));
                let had = out.len();
                for mut l in c_loops(gbody) {
                    let id = |b: usize| b | kk << CHAIN_SHIFT;
                    l.cands.iter_mut().for_each(|b| *b = id(*b));
                    l.inside.iter_mut().for_each(|b| *b = id(*b));
                    l.head = id(l.head);
                    out.push(l);
                }
                if chains.sites[kk].len() < 3 {
                    callee_loops_in(job, chains, kk, out, last, room);
                }
                if out.len() == had {
                    // (a call stack that leads to no loop)
                    chains.sites.truncate(kk);
                    chains.frames.truncate(kk);
                }
            }
        }
    }
}

/// How a function the source follows and that has a loop stands to the binary (see
/// `callee_with_loop`), most telling first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum CalleeLoop {
    /// None of the others: the binary may have it inline, but no loop of it could be cut.
    Other,
    /// Reached through a function the binary calls from this one: the source follows that
    /// one only because comparing its call failed in an earlier attempt (or calls are not
    /// compared), and the binary has no loop of it to cut.
    Called,
    /// Reached only through calls whose arguments are all constants (`MP_ERROR_TEXT`'s
    /// chain of `strcmp` with string literals): its loop runs on known values, and costs
    /// paths no more than straight code does.
    Constant,
}

/// Is `e` a constant argument (a number, a string literal, a function's address)?
fn constant_arg(e: &Expr) -> bool {
    match &e.kind {
        EK::Const(_) | EK::FConst(_) => true,
        EK::Addr(x) => matches!(x.kind, EK::Str(_) | EK::Func(_)),
        EK::Cast(x) | EK::Neg(x) | EK::BitNot(x) | EK::LogNot(x) => constant_arg(x),
        EK::Bin(_, a, b) => constant_arg(a) && constant_arg(b),
        _ => false,
    }
}

/// A function with a loop among those `fid` mentions (calls, most of the time), directly or
/// through other functions the source follows: where the loop of a function without one may
/// be, with how it is reached (the most telling way, and of several functions the one
/// reached the most telling way).  (A callee compared as a call, `opaque`, is not executed:
/// its loops are not the function's, and neither are those of what it calls.)  `called`:
/// whether the binary calls a function from this one.  Only says what the report of a
/// function that is not proved names as the obstacle.
fn callee_with_loop<'p>(
    p: &'p Program,
    fid: u32,
    opaque: &[bool],
    called: impl Fn(u32) -> bool,
) -> Option<(&'p str, CalleeLoop)> {
    use crate::c::ast::OpKind;
    // (Functions mentioned by `e`, each with whether it is called with constant arguments.)
    fn mentions(e: &Expr, out: &mut Vec<(u32, bool)>) {
        if let EK::Call(f, args) = &e.kind
            && let EK::Addr(g) = &f.kind
            && let EK::Func(id) = g.kind
        {
            out.push((id, args.iter().all(constant_arg)));
            for a in args {
                mentions(a, out);
            }
            return;
        }
        if let EK::Func(id) = e.kind {
            out.push((id, false));
        }
        for c in e.children() {
            mentions(c, out);
        }
    }
    // Each function reached, with the most telling way it is reached by.
    let mut how: HashMap<u32, CalleeLoop> = HashMap::from([(fid, CalleeLoop::Other)]);
    let mut work = vec![(fid, 0)];
    let mut found: Vec<u32> = Vec::new();
    while let Some((f, depth)) = work.pop() {
        let Some(body) = &p.funcs[f as usize].body else {
            continue;
        };
        if body.blocks.is_empty() {
            continue;
        }
        if f != fid && !c_loops(body).is_empty() && !found.contains(&f) {
            found.push(f);
        }
        if depth >= 4 {
            continue;
        }
        let mut seen = Vec::new();
        for b in &body.blocks {
            for op in &b.ops {
                match &op.kind {
                    OpKind::Eval(e) => mentions(e, &mut seen),
                    OpKind::Init { items, .. } => items.iter().for_each(|i| mentions(&i.1, &mut seen)),
                }
            }
            match &b.term {
                Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => mentions(e, &mut seen),
                _ => {}
            }
        }
        let from = how[&f];
        for (g, konst) in seen {
            if opaque.get(g as usize).copied().unwrap_or(false) {
                continue;
            }
            let c = if konst {
                CalleeLoop::Constant
            } else if called(g) {
                CalleeLoop::Called
            } else {
                CalleeLoop::Other
            };
            let c = c.max(from);
            if how.get(&g).is_none_or(|&had| c < had) {
                how.insert(g, c);
                work.push((g, depth + 1));
            }
        }
    }
    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
        let all: Vec<(&str, CalleeLoop)> = found.iter().map(|g| (&*p.funcs[*g as usize].name, how[g])).collect();
        eprintln!("callees with loops: {all:?}");
    }
    let g = found.into_iter().min_by_key(|g| how[g])?;
    Some((&p.funcs[g as usize].name, how[&g]))
}

/// Candidate pairings for loop `l`: a cut block of the source with a machine address that was
/// reached about as often on the explored path, best first.
fn loop_pairs(ctx: &mut Ctx, job: &Job, ex: &Explored, l: &CLoop, plain: bool, stage: usize) -> Vec<Pair> {
    let pairs = loop_pairs_scored(ctx, job, ex, l, plain, stage);
    pairs.into_iter().map(|p| p.1).collect()
}

/// Score advantage of a candidate reached by a backward jump.
const BACK_EDGE_BONUS: usize = 3;

/// What the rank of a pairing of one round with one is raised by where the loop has a pairing
/// found by value (see `loop_pairs_scored`): more than those rank at.
const ONE_TO_ONE_AFTER: usize = 70;

/// `loop_pairs` with the rank of each pairing (lower first): how well the counts of
/// arrivals and the events at them agree, whether the address is a loop head of the binary,
/// and the like, read off the path alone.  Pairings of different paths compare by it.
fn loop_pairs_scored(
    ctx: &mut Ctx,
    job: &Job,
    ex: &Explored,
    l: &CLoop,
    plain: bool,
    stage: usize,
) -> Vec<(usize, Pair)> {
    let mut pairs: Vec<(usize, Pair)> = Vec::new();
    // (the blocks and addresses paired by value, several rounds of the loop with one of the
    // binary's, at the head of a loop of the binary's: see `own`)
    let mut by_value: Vec<(usize, u32)> = Vec::new();
    // Did the binary go from its first arrival at `pc` to its second without going round
    // another loop of its own?  Then `pc` is where a loop of its own goes round, and the rounds
    // of the source between the two are rounds of that loop.  An address of a loop around
    // the one the path went round is passed once for several rounds of the inner loop, and
    // the values show as much: that is no unrolled loop (`fmt_out`'s padding loops, each
    // inside the loop over the format).
    let own = |pc: u32| {
        let mut at = (0..ex.m.len()).filter(|&i| ex.m[i].pc == pc);
        let (Some(a), Some(b)) = (at.next(), at.next()) else {
            return false;
        };
        !ex.back
            .iter()
            .any(|&t| t != pc && ex.m[a..b].iter().filter(|s| s.pc == t).count() >= 2)
    };
    // (see `out_of_step`)
    let mut prover = crate::bv::Prover::new();
    prover.set_limits(OUT_OF_STEP_PROPS, None);
    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
        let c: Vec<(usize, u32)> = ex.c.iter().map(|s| (s.block, s.nev)).collect();
        let m: Vec<(u32, u32)> = ex.m.iter().map(|s| (s.pc, s.nev)).collect();
        eprintln!("loop cands {:x?}: source {c:x?} binary {m:x?}", l.cands);
    }
    for (order, &block) in l.cands.iter().enumerate() {
        let nc = ex.c.iter().filter(|s| s.block == block).count();
        if nc == 0 {
            continue;
        }
        let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
        for s in &ex.m {
            *counts.entry(s.pc).or_default() += 1;
        }
        let c_ev: Vec<u32> = ex.c.iter().filter(|s| s.block == block).map(|s| s.nev).collect();
        for (pc, nm) in counts {
            let is_back = ex.back.contains(&pc);
            if plain && (nm >= 2 || is_back) {
                // The two sides have performed the same events whenever they are
                // at corresponding points; `lead` is 2 where the machine code only
                // gets there after the source has been there once.
                let m_ev: Vec<u32> = ex.m.iter().filter(|s| s.pc == pc).map(|s| s.nev).collect();
                let peeled = order == 0 && is_back && nc == nm + 1 && peeled_store(ex, block, pc);
                for lead in if peeled { [2, 1] } else { [1, 2] } {
                    if nc < lead || !c_ev[lead - 1..].iter().zip(&m_ev).all(|(a, b)| a == b) {
                        continue;
                    }
                    let pair = Pair {
                        block,
                        pc,
                        lead,
                        ratio: 1,
                        sync: false,
                    };
                    // (A place the path passed once is not shown to be in the loop's
                    // every iteration: an arm of a dispatch loop the path took on its
                    // way out.  Nor are relations that move guessed from a single arrival:
                    // `i - 1` in a register is the constant 0 there, so a pairing with one
                    // comes after one with two arrivals even where that is not a target of
                    // a backward jump.  gcc 14 at -O2 enters `dotted_join`'s second loop
                    // past its store of `'.'`, the target of its backward jump being the
                    // store: only the block after the store in the source, with the address
                    // the entry jumps to, is reached twice on the short path explored.)
                    // (A pairing that puts a store into an object of dynamic size on one side
                    // of the arrival in the source and on the other in the binary is likely
                    // the wrong block of the loop, see `dyn_store_gap`.)
                    let mut score = (nc + 1 - lead).abs_diff(nm) * 4
                        + 8 * dyn_store_gap(ctx, ex, block, pc, lead)
                        + 6 * usize::from(out_of_step(ctx, &mut prover, ex, (block, pc, lead)))
                        + order
                        + BACK_EDGE_BONUS * usize::from(!is_back)
                        + 8 * usize::from(nc < 2 || nm < 2);
                    // On the long path (no short one went round the loop: the binary is
                    // unrolled), a block boundary that is not a loop head comes after the
                    // unrolled pairings.
                    if stage == 1 && !is_back {
                        score += 200;
                    }
                    pairs.push((score + 2 * (lead - 1), pair));
                    break;
                }
                // The binary's first arrival one event short of the source's, every other with
                // the same events: the source's first round makes a call the binary leaves out
                // (clang tests `s[0] != 0` where the first round of `for (i = 0; i <
                // strlen(s); i++)` calls `strlen`, see `verify::skippable`).  Only an order of
                // trial: the segments check that what is left out may be.
                if !pairs.last().is_some_and(|p| p.1.block == block && p.1.pc == pc)
                    && nc >= 2
                    && m_ev.len() >= 2
                    && c_ev[0] == m_ev[0] + 1
                    && c_ev[1..].iter().zip(&m_ev[1..]).all(|(a, b)| a == b)
                {
                    let pair = Pair {
                        block,
                        pc,
                        lead: 1,
                        ratio: 1,
                        sync: false,
                    };
                    let score = nc.abs_diff(nm) * 4
                        + 6 * usize::from(out_of_step(ctx, &mut prover, ex, (block, pc, 1)))
                        + order
                        + BACK_EDGE_BONUS * usize::from(!is_back)
                        + 12;
                    pairs.push((score, pair));
                }
            }
            // (At the target of a backward jump only, as for the other unrolled pairings: a
            // block boundary inside the unrolled body passes the same counts and would crowd
            // out the loop head.)
            // (On the short path too, where it shows the binary arriving twice without going
            // round another loop in between: clang's loop of four copies with a test after
            // each is gone round within its few decisions.  The pairing of one round with one
            // that such a path gives otherwise, the only one, fails slowly, and with a small
            // budget the long path is never explored.)
            if is_back
                && nm >= 2
                && nc > nm
                && (stage == 1 || own(pc))
                && let Some((a1, a2)) = align(ctx, job, ex, block, pc)
                && a2 > a1 + 1
            {
                // Unrolled, possibly with a remainder loop before or after: the iterations of
                // the source the machine's arrivals correspond to, found by value.
                if own(pc) {
                    by_value.push((block, pc));
                }
                for sync in [false, true] {
                    let pair = Pair {
                        block,
                        pc,
                        lead: a1 + 1,
                        ratio: a2 - a1,
                        sync,
                    };
                    pairs.push((60 + order + usize::from(sync), pair));
                }
            }
            if stage == 1 && is_back && nm >= 2 && nc > nm {
                // `ratio` source iterations per machine iteration, after `lead` of them.
                let (low, high) = (nc.div_ceil(nm + 1).max(2), (nc - 1) / (nm - 1));
                for ratio in (low..=high).rev().take(4) {
                    let span = (nm - 1) * ratio;
                    for lead in 1..=ratio {
                        if lead + span <= nc {
                            let pair = Pair {
                                block,
                                pc,
                                lead,
                                ratio,
                                sync: false,
                            };
                            pairs.push((100 + order + 2 * lead, pair));
                        }
                    }
                }
            }
        }
    }
    // Where the values show a round of a loop of the binary's to be several of the loop's at
    // a block (`own`), the pairing of one round with one at that address and block is not tried:
    // the path explored contradicts it, and its step fails one relation at a time, a round of
    // the binary against one of the source, at many times the cost of the proof.  The other
    // pairings of one round with one come after those found by value: on a path that goes
    // round the loop a few times only their counts differ little, they are several (one for
    // each address the binary jumps back to, the heads of its other loops too), and ranked
    // first they leave the plans that cut every loop no place for the pairings found by
    // value.  (Only which cut points are tried, and in what order.)
    if !by_value.is_empty() {
        pairs.retain(|p| p.1.ratio > 1 || !by_value.contains(&(p.1.block, p.1.pc)));
        for p in pairs.iter_mut().filter(|p| p.1.ratio == 1) {
            p.0 += ONE_TO_ONE_AFTER;
        }
    }
    pairs.sort_by_key(|p| (p.0, p.1.pc, p.1.ratio, p.1.lead));
    pairs.truncate(if stage == 0 { 8 } else { 30 });
    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
        eprintln!("loop head {} pairs {:x?}", l.head, pairs);
    }
    pairs
}

/// Is cut block `block` one of a loop of the function's own with no loop inside it (none of
/// its own, none of a callee the source follows), the loop a compiler may split in several
/// of the binary (see "One loop of the source, several of the binary" in the module comment)?
/// A loop with one inside it is several loops of the binary already, one inside the other.
fn split_loop(job: &Job, chains: &Chains, block: usize) -> bool {
    if cut_chain(block) != 0 {
        return false;
    }
    let Some((_, body)) = chains.body(job.prog, block) else {
        return false;
    };
    let mut loops = c_loops(body);
    loops.retain(|l| l.inside.contains(&block));
    loops.sort_by_key(|l| l.inside.len());
    loops.first().is_some_and(|l| innermost(job, chains, l))
}

/// The pairings of loop `l` (with their ranks, see `loop_pairs_scored`) in the order to try
/// them where the binary's loop may go round without passing their address (gcc -O2's digit
/// loop split in two, see `flow::cycle_avoids`): such a pairing is proved, if at all, with
/// the segments from its block ending where the binary has made the source's decisions (see
/// "One loop of the source, several of the binary" in the module comment), which needs a
/// block that every cycle of the source's loop passes, best one where the arms of the body
/// join (the binary's copies of the iteration are made where the arms' decisions are, and
/// the source's join comes right after them).  Such a block comes first, one that some cycle
/// of the source avoids last.  Only the order in which pairings are tried.
fn split_order(job: &Job, chains: &Chains, l: &CLoop, pairs: &mut [(usize, Pair)]) {
    if cut_chain(l.head) != 0 || !innermost(job, chains, l) {
        return;
    }
    let Some((_, body)) = chains.body(job.prog, l.head) else {
        return;
    };
    let succ = |b: usize| successors(&body.blocks[b].term);
    // (is there a cycle among the loop's blocks other than `skip`?)
    let cyclic_without = |skip: usize| {
        let nodes: Vec<usize> = l.inside.iter().copied().filter(|&b| b != skip).collect();
        let mut indeg: HashMap<usize, usize> = nodes.iter().map(|&b| (b, 0)).collect();
        for &b in &nodes {
            for t in succ(b) {
                if let Some(d) = indeg.get_mut(&t) {
                    *d += 1;
                }
            }
        }
        let mut work: Vec<usize> = nodes.iter().copied().filter(|b| indeg[b] == 0).collect();
        let mut peeled = 0;
        while let Some(b) = work.pop() {
            peeled += 1;
            for t in succ(b) {
                if let Some(d) = indeg.get_mut(&t) {
                    *d -= 1;
                    if *d == 0 {
                        work.push(t);
                    }
                }
            }
        }
        peeled < nodes.len()
    };
    let mut avoided: HashMap<u32, bool> = HashMap::new();
    let mut changed = false;
    for (score, p) in pairs.iter_mut() {
        let b = p.block & BLOCK_MASK;
        if !l.inside.contains(&b)
            || !*avoided
                .entry(p.pc)
                .or_insert_with(|| flow::cycle_avoids(job.image, chains.range, p.pc))
        {
            continue;
        }
        changed = true;
        if cyclic_without(b) {
            *score += 12;
        } else {
            let joins = (l.inside.iter()).filter(|&&q| succ(q).contains(&b)).count() >= 2;
            if joins {
                *score = score.saturating_sub(4);
            }
        }
    }
    if changed {
        pairs.sort_by_key(|p| (p.0, p.1.pc, p.1.ratio, p.1.lead));
    }
    // A path that always took the same arm can give that arm and the
    // loop body the same score. Prefer a tied address on every cycle.
    // The arm can even win by the backward jump bonus when the sampled
    // path jumps forward to the common header. Allow for this only when
    // keeping the same source block and iteration alignment.
    if let [(best, p), (next, _), ..] = &*pairs
        && *next <= best + BACK_EDGE_BONUS
    {
        let heads = flow::cycle_cut(job.image, chains.range, p.pc);
        if let Some(i) = pairs.iter().position(|(s, q)| {
            (s == best || (*s == best + BACK_EDGE_BONUS && *q == Pair { pc: q.pc, ..*p })) && heads.contains(&q.pc)
        }) {
            pairs[..=i].rotate_right(1);
        }
    }
}

/// How far apart the stores into objects of dynamic size (`alloca` blocks, variable-length
/// arrays) are at the second arrivals of the pairing of `block` with `pc` (with `lead`) on the
/// path explored: the source's into those objects, against the binary's at offsets of its
/// frame that it computes.  Where the binary moved such a store across its loop head (gcc
/// -Os makes `if (i > 0) *p++ = '.';` a store at the end of each iteration but the last),
/// the source's block after the store goes with the binary's loop head, not the loop's first
/// block, though both are reached as often with the same calls made.  Zero where the
/// function has no such object.  (Only the order in which pairings are tried: each is
/// checked as every other.)
fn dyn_store_gap(ctx: &mut Ctx, ex: &Explored, block: usize, pc: u32, lead: usize) -> usize {
    let Some(c) = ex.c.iter().filter(|s| s.block == block).nth(lead) else {
        return 0;
    };
    if c.dyns.is_empty() {
        return 0;
    }
    let Some(m) = ex.m.iter().filter(|s| s.pc == pc).nth(1) else {
        return 0;
    };
    let src: u64 = (c.dyns.iter())
        .map(|d| c.mem.private_stores.get(&d.base).copied().unwrap_or(0))
        .sum();
    let mut bin = 0u64;
    // (By base, in order: `const_diff` may build terms, whose numbers then do not depend on
    // a hashed map's order.)
    let mut bases: Vec<T> = m.mem.private.keys().copied().collect();
    bases.sort_unstable();
    for base in bases {
        for w in &m.mem.private[&base] {
            if ctx.tm.const_diff(w.addr, base).is_none() {
                bin += 1;
            }
        }
    }
    src.abs_diff(bin) as usize
}

/// Does the pairing of `block` with `pc` (with `lead`) put the two sides at different points
/// of the iteration's decisions on the path explored?  Between the arrivals the pairing
/// takes as one iteration (the source's `lead`-th and the next, the binary's first two), the
/// source decided a condition that the binary's branches up to its arrival do not decide
/// (the source's block lies past a test in the body that the binary makes after its
/// address: gcc -O2's `dict_update` tests the key at the bottom of its loop and jumps back
/// to the tests of the value and of the end, its loop head, which the source's block after
/// all three decisions is paired with), or the binary branched on a condition that the
/// source's decisions up to its arrival do not decide (the binary's address lies past its
/// own loop test, the source's block before the source's: MicroPython's `mp_binary_op` -Os
/// tests `i < tuple->len` at the address its loop jumps back to, which is paired with the
/// body's first block as well as with the test's).  Where the binary arrives with a
/// decision still to make, an execution that decides it the other way arrives at the
/// binary's cut point without arriving at the source's (a loop run zero times, a raise from
/// the body): the base case or the step fails there, after the paths before it.
///
/// Only the order in which pairings are tried.  The questions go to a prover of their own
/// (`prover`, with a small budget of its own: an answer it does not find in time says
/// nothing), so that they change nothing of what the function's own prover knows, nor its
/// effort.  False where the path does not show both arrivals, or the binary's decisions
/// were not kept.
fn out_of_step(
    ctx: &mut Ctx,
    prover: &mut crate::bv::Prover,
    ex: &Explored,
    (block, pc, lead): (usize, u32, usize),
) -> bool {
    use crate::bv::Verdict;
    let mut cs = ex.c.iter().filter(|s| s.block == block).skip(lead - 1);
    let mut ms = ex.m.iter().filter(|s| s.pc == pc);
    let (Some(c1), Some(c2), Some(m1), Some(m2)) = (cs.next(), cs.next(), ms.next(), ms.next()) else {
        return false;
    };
    let (c1, c2) = (c1.known.0, c2.known.0);
    if c2 > ex.c_known.min(ex.pc_len) || c1 > c2 || m2.lits > ex.m_lits.len() || m1.lits > m2.lits {
        return false;
    }
    let ub = &ex.known[ex.pc_len..];
    let lits: Vec<T> = (ex.m_lits[..m2.lits].iter())
        .map(|&(c, taken)| if taken { c } else { ctx.tm.not(c) })
        .collect();
    // (a decision of the source's iteration that the binary's up to its arrival leave open)
    let mut known: Vec<T> = ex.known[..c1].iter().chain(ub).chain(&lits).copied().collect();
    for &x in &ex.known[c1..c2] {
        if matches!(prover.prove(&mut ctx.tm, &known, x), Verdict::Refuted(_)) {
            return true;
        }
    }
    // (a decision of the binary's iteration that the source's up to its arrival leave open)
    known.clear();
    known.extend(ex.known[..c2].iter().chain(ub));
    for &y in &lits[m1.lits..] {
        if matches!(prover.prove(&mut ctx.tm, &known, y), Verdict::Refuted(_)) {
            return true;
        }
    }
    false
}

/// The effort (propagations) the prover of `out_of_step` may spend on the pairings of one
/// path.
const OUT_OF_STEP_PROPS: u64 = 2_000_000;

/// Pairings of a cut block of loop `l` with two or three addresses of the binary together: the
/// compiler made copies of the loop's head (jump threading, a loop rotated differently on each
/// way into it), and the path explored passed through several.  Each set is targets of
/// backward jumps whose arrivals, taken together in order, are the source's arrivals at the
/// block with the same events performed.
fn group_plans(ex: &Explored, l: &CLoop) -> Vec<Vec<Pair>> {
    let mut out = Vec::new();
    let back: Vec<u32> = ex.back.iter().copied().take(6).collect();
    let n = back.len();
    for &block in &l.cands {
        let c_ev: Vec<u32> = ex.c.iter().filter(|s| s.block == block).map(|s| s.nev).collect();
        if c_ev.len() < 2 {
            continue;
        }
        for mask in 1u32..(1 << n) {
            if !(2..=3).contains(&mask.count_ones()) {
                continue;
            }
            let group: Vec<u32> = (0..n).filter(|i| mask >> i & 1 == 1).map(|i| back[i]).collect();
            let m_ev: Vec<(u32, u32)> = (ex.m.iter())
                .filter(|s| group.contains(&s.pc))
                .map(|s| (s.pc, s.nev))
                .collect();
            if group.iter().any(|pc| !m_ev.iter().any(|m| m.0 == *pc)) {
                continue;
            }
            for lead in 1..=2usize {
                if c_ev.len() < lead || m_ev.len() < 2 {
                    continue;
                }
                if c_ev[lead - 1..].iter().zip(&m_ev).all(|(a, m)| *a == m.1)
                    && (c_ev.len() + 1 - lead).abs_diff(m_ev.len()) <= 1
                {
                    out.push(
                        group
                            .iter()
                            .map(|&pc| Pair {
                                block,
                                pc,
                                lead,
                                ratio: 1,
                                sync: false,
                            })
                            .collect(),
                    );
                    break;
                }
            }
        }
    }
    out.truncate(4);
    out
}

/// Guesses from loop induction for use by the join finder, kept within
/// the same function and its original term arena.
pub(super) struct JoinRetry(JoinGuesses);

enum JoinGuesses {
    Plans(Box<Chains>),
    Paths(Vec<joins::Seed>),
}

/// Two byte pointers advanced immediately before reading them.
fn paired_reads(image: &Image, pc: u32) -> bool {
    use crate::thumb::decode::{Addr, Offset, Op, decode};
    let load = |pc| {
        image
            .read(pc, 4)
            .and_then(|buf| decode(buf, pc, false))
            .is_some_and(|i| {
                matches!(
                    i.op,
                    Op::Load {
                        size: 1,
                        addr: Addr::Base {
                            index: true,
                            wback: true,
                            offset: Offset::Imm(1),
                            ..
                        },
                        ..
                    }
                )
            })
    };
    load(pc) && load(pc.wrapping_add(4))
}

/// A nested loop in an inlined function may have several entries in
/// the binary. Look for copies of a call at the start of the outer
/// body. These addresses only guide sampling, never call matching.
fn call_entries(job: &Job, chains: &mut Chains, loops: &[CLoop]) {
    use crate::thumb::decode::{Op, decode};
    let mut calls = BTreeMap::<u32, Vec<u32>>::new();
    for l in loops.iter().filter(|l| !l.innermost(loops)) {
        let b = l.cands[0];
        let Some((_, body)) = chains.body(job.prog, b) else {
            continue;
        };
        let blk = &body.blocks[b & BLOCK_MASK];
        let Some(call) = crate::c::exec::site_calls(blk, 0).into_iter().next() else {
            continue;
        };
        let EK::Call(f, ..) = &call.kind else { continue };
        let EK::Addr(g) = &f.kind else { continue };
        let EK::Func(fid) = g.kind else { continue };
        let Some(addr) = job.env.func_addr[fid as usize] else {
            continue;
        };
        if calls.is_empty() {
            let Some(graph) = flow::successors(job.image, chains.range) else {
                return;
            };
            for &pc in graph.keys() {
                if let Some(Op::Bl { target }) = job
                    .image
                    .read(pc, 4)
                    .and_then(|buf| decode(buf, pc, false))
                    .map(|i| i.op)
                {
                    calls.entry(target).or_default().push(pc);
                }
            }
        }
        let Some(pcs) = calls.get(&(addr & !1)).filter(|v| v.len() > 1) else {
            continue;
        };
        chains.call_copies.insert(b, pcs.clone());
        for o in loops.iter().filter(|o| o.head != l.head && l.inside.contains(&o.head)) {
            chains.enclosing.insert(o.cands[0], b);
        }
    }
}

/// Prove the whole function by induction over its loops.
pub(super) fn prove(
    ctx: &mut Ctx,
    job: &Job,
    pre: &[T],
    range: Code,
    join_retry: &mut Option<JoinRetry>,
) -> Result<Proof, Failure> {
    // (A jump backwards between instructions on no cycle goes round no loop: see
    // `flow::acyclic`.)
    let (acyclic, loop_free) = flow::acyclic(job.image, range);
    job.acyclic.get_or_init(|| std::sync::Arc::new(acyclic));
    // (a loop in a function called from here is a loop of this function only where the
    // binary has the callee inline: where it calls it, it is a call on both sides)
    // (What the report names as the obstacle when there is no loop to cut.)
    let calls = super::binary_callees(job.image, &job.env.veneers, range);
    let acyclic_leaf = loop_free && calls.as_ref().is_some_and(BTreeSet::is_empty);
    let calls = calls.unwrap_or_default();
    let called = |g: u32| {
        let name = &*job.prog.funcs[g as usize].name;
        let addr = job.env.func_addr.get(g as usize).copied().flatten();
        (calls.iter()).any(|&a| {
            Some(a) == addr.map(|x| x & !1) || job.image.func_at(a).is_some_and(|s| base_name(&s.name) == name)
        })
    };
    let no_loop = || match callee_with_loop(job.prog, job.fid, &job.opaque, called) {
        Some((g, CalleeLoop::Other)) => Failure::new(
            "callee-loop",
            format!(
                "the function's own body has no loop; {g}, which it calls, has one, and no loop of a callee can be cut (the call is not one a step can resume)"
            ),
            0,
        ),
        Some((g, CalleeLoop::Called)) => Failure::new(
            "callee-called",
            format!(
                "the function's own body has no loop; {g}, which has one, is followed in a call the binary makes, because comparing the call failed (or calls are not compared), and no loop of a callee can be cut"
            ),
            0,
        ),
        Some((g, CalleeLoop::Constant)) => Failure::new(
            "no-source-loop",
            format!(
                "the function's own body has no loop, and a callee it follows has one only where every argument is a constant ({g}): what bounds it is the number of its paths"
            ),
            0,
        ),
        None => Failure::new(
            "no-source-loop",
            "neither the function nor a callee it follows has a loop (one compared as a call does not count): what bounds it is the number of its paths",
            0,
        ),
    };
    let body = job.prog.funcs[job.fid as usize].body.as_ref().ok_or_else(no_loop)?;
    let own = c_loops(body);
    // The loops of the functions the source follows into, which the binary has inline.
    let mut chains = Chains::new(job.fid);
    chains.range = range;
    chains.between = between_loops(job, body, &own, range);
    let mut inlined = Vec::new();
    if !super::trying() {
        callee_loops(job, &mut chains, 0, &mut inlined);
    }
    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
        eprintln!(
            "loops: {} of its own, {} inside callees, call stacks {:?} ({:?})",
            own.len(),
            inlined.len(),
            chains.sites,
            chains
                .frames
                .iter()
                .map(|f| f
                    .iter()
                    .map(|x| &*job.prog.funcs[x.fid as usize].name)
                    .collect::<Vec<_>>())
                .collect::<Vec<_>>()
        );
    }
    if own.is_empty() && inlined.is_empty() {
        return Err(no_loop());
    }
    // A fully unrolled loop may still jump backwards to shared code.
    // In an acyclic leaf there is no instruction to pair with successive
    // iterations. Resume ordinary path exploration instead of trying to
    // invent an invariant at such a jump.
    if acyclic_leaf {
        return Err(Failure::new(
            "no-looping-path",
            "the machine code has no cycle where the source loops",
            0,
        ));
    }
    chains.cut_max = cut_max(own.len() + inlined.len());
    if lazy_ok(job, &chains) && !own.is_empty() && !inlined.is_empty() {
        call_entries(job, &mut chains, &inlined);
    }
    // A jump back on one outcome of the test can skip the initial
    // guard. An unconditional back edge usually leads to the test
    // itself and is already handled by the ordinary head pairing.
    if own.is_empty()
        && inline_loops(&inlined)
        && let Some(graph) = flow::successors(job.image, range)
    {
        let headers = flow::headers_in(&graph, range.start());
        for (&from, edges) in &graph {
            for &to in edges {
                if headers.contains(&to) && flow::conditional_back(job.image, from, to) {
                    chains.inline_headers.insert(to);
                }
            }
        }
        // Prefer rotated-loop sampling only where conditional back
        // edges predominate. With a jump back to the guard, the usual
        // head pairing can also cover the path taking zero iterations.
        if chains.inline_headers.len() * 2 <= headers.len() {
            chains.inline_headers.clear();
            if headers.len() >= 2 && chains.sites.iter().any(|site| site.len() > 1) {
                chains.guard_headers = headers;
            }
        } else {
            // A group of scans reached through a helper needs the same
            // evidence of rotation. With ordinary guard headers a cut at
            // the helper call can miss the guard's zero-trip path.
            for k in 1..chains.sites.len() {
                if let Some(pair) = parent_loop(job, &chains, k)
                    && let Some((_, body)) = chains.body(job.prog, k << CHAIN_SHIFT)
                    && c_loops(body).len() >= 3
                {
                    chains.helpers.insert(k, pair);
                }
            }
            if !chains.helpers.is_empty() {
                chains.inline_headers.clear();
            }
        }
    }
    chains.dispatch = !inlined.is_empty() && dispatch_loop(job, &chains, &own);
    if inlined.is_empty() && dispatch_loop(job, &chains, &own) {
        chains.guarded_dispatch = own
            .iter()
            .filter(|l| {
                l.cands.first() != Some(&l.head)
                    && !l.innermost(&own)
                    && l.inside
                        .iter()
                        .any(|&b| matches!(body.blocks[b].term, Term::Switch(..)))
            })
            .filter_map(|l| l.cands.first().copied())
            .collect();
    }
    let multiple = own.len() > 1 && inlined.is_empty();
    let r = prove_all(ctx, job, pre, range, &chains, own, inlined);
    // Random samples often miss paths through several loops. Reuse
    // ones the induction found even when we have no inlined cuts.
    if r.is_err()
        && multiple
        && job.joins
        && !job.rt_fn
        && lazy_ok(job, &chains)
        && ctx.check_deadline().is_err()
        && !chains.join_seeds.borrow().is_empty()
    {
        *join_retry = Some(JoinRetry(JoinGuesses::Paths(chains.join_seeds.take())));
    }
    match r {
        Err(f) if !chains.crowded.borrow().is_empty() => {
            if ctx.check_deadline().is_ok() {
                return retry_inner(ctx, job, pre, &chains)
                    .map_err(|g| chains.limit_reached(if g.rank > f.rank { g } else { f }));
            }
            let f = chains.limit_reached(f);
            // The standalone join finder only samples the caller. Preserve
            // the inlined loops discovered before the induction ran out of
            // work so it can also cut the loops inside the callees.
            // Only spend the join budget here if a saved attempt actually
            // reached a loop in a callee. Otherwise use the caller's joins.
            let in_callee = chains
                .crowded
                .borrow()
                .iter()
                .any(|(_, cuts)| cuts.iter().any(|c| cut_chain(c.c_block) != 0));
            if job.joins && !job.rt_fn && lazy_ok(job, &chains) && in_callee {
                *join_retry = Some(JoinRetry(JoinGuesses::Plans(Box::new(chains))));
            }
            Err(f)
        }
        r => r.map_err(|f| chains.limit_reached(f)),
    }
}

/// A search inlined into a loop may leave on a match, enter a common test
/// after a failed comparison, and take either of two paths the first and
/// subsequent times the search fails. Pair the arms by visits on a path
/// that took them all. Unlike a single cut at the top of the loop this
/// lets each path use the registers where that arm keeps the loop state.
fn arm_plan(job: &Job, chains: &Chains, ex: &Explored, arms: [usize; 4]) -> Option<Vec<Pair>> {
    let mut prev = 0;
    let mut cuts: Vec<Pair> = Vec::new();
    let joins = flow::join_targets(job.image, chains.range);
    let acyclic = job.acyclic.get()?;
    let graph = flow::successors(job.image, chains.range)?;
    for (index, block) in arms.into_iter().enumerate() {
        let events = ex.c.iter().filter(|s| s.block == block).map(|s| s.nev);
        // Look for joins inside the loop. The last two arms leave the
        // same test, so the second may be a fallthrough rather than a join.
        let targets = |pc| {
            if index == 3 {
                // One side may reload spilled registers before joining
                // the other incoming paths at the first arm.
                let first = |mut at| {
                    for _ in 0..=4 {
                        if at == cuts[2].pc {
                            return true;
                        }
                        let Some([next]) = graph.get(&at).map(Vec::as_slice) else {
                            break;
                        };
                        at = *next;
                    }
                    false
                };
                graph
                    .values()
                    .any(|ss| matches!(ss[..], [a, b] if (a == pc && first(b)) || (b == pc && first(a))))
            } else {
                joins.contains(&pc)
            }
        };
        let (i, m) = ex.m.iter().enumerate().skip(prev).find(|(_, m)| {
            targets(m.pc)
                && acyclic.binary_search(&m.pc).is_err()
                && !cuts.iter().any(|c| c.pc == m.pc)
                && ex.m.iter().filter(|x| x.pc == m.pc).map(|s| s.nev).eq(events.clone())
        })?;
        prev = i + 1;
        cuts.push(Pair {
            block,
            pc: m.pc,
            lead: 1,
            ratio: 1,
            sync: false,
        });
    }
    Some(cuts)
}

/// `prove` with the loops found.
fn prove_all(
    ctx: &mut Ctx,
    job: &Job,
    pre: &[T],
    range: Code,
    chains: &Chains,
    own: Vec<CLoop>,
    inlined: Vec<CLoop>,
) -> Result<Proof, Failure> {
    let mut deferred = Vec::new();
    if let [outer] = &own[..]
        && inlined.len() == 2
        && lazy_ok(job, chains)
    {
        let saved = (ctx.limits, ctx.seg);
        let result = search::arms(ctx, job, chains, pre, outer, &inlined).and_then(|(ex, arms)| {
            let plan = arm_plan(job, chains, &ex, arms)?;
            let from = Sources {
                ex: &ex,
                alt: None,
                side: &[],
                by_loop: &[],
            };
            try_plan(ctx, job, chains, pre, (&own, &[]), &mut Vec::new(), &plan, &from).ok()
        });
        ctx.limits = saved.0;
        ctx.seg = saved.1;
        if let Some(proof) = result {
            return Ok(proof);
        }
    }
    if own.is_empty() {
        let r = prove_loops(ctx, job, pre, range, inlined, chains, &mut deferred);
        return r.or_else(|f| retry_finishing(ctx, job, pre, chains, deferred).ok_or(f));
    }
    // The test of each of the function's own loops calls first a function the binary has
    // inline, with a loop of its own (`while ((e = dict_iter_next(d, &cur)) != NULL)`, a
    // search loop calling `strchr`): the callees' loops alone first.  The compiler makes one
    // loop of the two, whose head is the callee's: the own loop's head, where the source has
    // tested nothing yet, would be paired with the address the callee's loop is at.
    // (Only where to cut: a cycle of an own loop that does not go round a callee's loop where
    // the attempt has a cut point is unrolled until the depth limit fails the attempt.)
    let mut callees_failed = None;
    if !inlined.is_empty() && own.iter().all(|l| tests_by_callee_loop(chains, l, &inlined)) {
        let mut deferred_callees = Vec::new();
        match prove_loops(ctx, job, pre, range, inlined.clone(), chains, &mut deferred_callees) {
            Ok(proof) => return Ok(proof),
            Err(g) => callees_failed = Some(g),
        }
        if ctx.check_deadline().is_err() {
            let g = callees_failed.unwrap_or_else(|| Failure::new("unsupported-shape", "no attempt was made", 0));
            return retry_finishing(ctx, job, pre, chains, deferred_callees).ok_or(g);
        }
    }
    // The function's own loops alone first, as they are most of the time all there is to it;
    // with those of its callees if that fails.
    // (with the call stacks of its callees' loops, where cut points may be added: see `Lazy`)
    let first = prove_loops(ctx, job, pre, range, own.clone(), chains, &mut deferred);
    let first = match (first, callees_failed) {
        (Err(f), Some(g)) if g.rank > f.rank => Err(g),
        (r, _) => r,
    };
    let Err(f) = first else { return first };
    if inlined.is_empty() || ctx.check_deadline().is_err() {
        return retry_finishing(ctx, job, pre, chains, deferred).ok_or(f);
    }
    let mut all = own;
    all.extend(inlined);
    let mut deferred_all = Vec::new();
    let r = match prove_loops(ctx, job, pre, range, all, chains, &mut deferred_all) {
        Ok(proof) => return Ok(proof),
        Err(g) if g.rank > f.rank => g,
        Err(_) => f,
    };
    if let Some(proof) = retry_finishing(ctx, job, pre, chains, deferred) {
        return Ok(proof);
    }
    retry_finishing(ctx, job, pre, chains, deferred_all).ok_or(r)
}

/// The attempts that failed because the binary left the function where the source went round
/// once more, again with the source allowed to run on to its next arrival (`Cut::finish`).
/// Last, after every other attempt: where the pairing is wrong, the retry gets further before
/// it fails, and would take the budget from the other pairings.  The base case and the step
/// still have to hold on every path: running the source on only chooses where its arrival is
/// compared, and an arrival that is not the binary's fails like any other.
fn retry_finishing(ctx: &mut Ctx, job: &Job, pre: &[T], chains: &Chains, list: Vec<Vec<Cut>>) -> Option<Proof> {
    let saved = (ctx.limits, ctx.seg);
    let mut out = None;
    for mut cuts in list {
        if ctx.check_deadline().is_err() {
            break;
        }
        match attempt(ctx, job, chains, pre, &mut cuts, 16) {
            Ok(proof) => {
                out = Some(proof);
                break;
            }
            Err(e) => {
                if std::env::var_os("CVERIF_DEBUG").is_some() {
                    eprintln!("loop proof with the source running on failed: {e:?}");
                }
            }
        }
    }
    ctx.limits = saved.0;
    ctx.seg = saved.1;
    ctx.decisions.clear();
    out
}

/// The relation of a cut point, for `CVERIF_DEBUG_LOOPS`.
fn show_cut(ctx: &Ctx, cut: &Cut) {
    eprintln!(
        "cut ({}, {:#x}) lead {} ratio {} pred {:?} world_same {}",
        cut.c_block, cut.m_pc, cut.lead, cut.ratio, cut.pred, cut.world_same
    );
    for (side, locs) in [("source", &cut.c_locs), ("machine", &cut.m_locs)] {
        for (i, l) in locs.iter().enumerate() {
            let cands: Vec<String> = l
                .cands
                .iter()
                .map(|c| match c {
                    Cand::Inv(v) => format!("= {}", ctx.tm.show(*v)),
                    Cand::Rel(j, view) => format!("= {view:?}(source {j})"),
                    Cand::Cat(lo, hi) => format!("= source {hi} : source {lo}"),
                    Cand::Val(k, view) => format!("= {view:?}(expr {k})"),
                    Cand::Stride(j, k, x, a) => format!("= source {j} + {a}*(source {k}-source {x})"),
                    Cand::Two(j, a, k, neg, x, d) => format!(
                        "= {}*source {j} {} source {k} + {x:?} + {}",
                        *a as u32 as i32,
                        if *neg { "-" } else { "+" },
                        *d as u32 as i32
                    ),
                    Cand::Lin2(j, _, a, base, d) => {
                        format!("= {}*source {j} + {base:?} + {}", *a as u32 as i32, ctx.tm.show(*d))
                    }
                    Cand::LinE(k, a, base, d) => {
                        format!("= {}*expr {k} + {base:?} + {}", *a as u32 as i32, ctx.tm.show(*d))
                    }
                    Cand::Obj(b, off) => format!("= object {} + {off}", ctx.tm.show(*b)),
                    Cand::Into(k, w) => format!("= into dynamic {k} {w}"),
                    Cand::LocalPtr(b, size) => format!("= into {} up to {size}", ctx.tm.show(*b)),
                    Cand::DynAt(k, d) => format!("= block {k} + {}", *d as u32 as i32),
                    Cand::DynPtr(k, j, d) => format!("= source {j} in block {k} + {}", *d as u32 as i32),
                    Cand::Lin(j, _, a, b) => {
                        format!("= {}*source {j} + {}", *a as u32 as i32, ctx.tm.show(*b))
                    }
                })
                .collect();
            let place = match l.place {
                Place::Mem { base, off, size } => format!("{}+{off}:{size}", ctx.tm.show(base)),
                p => format!("{p:?}"),
            };
            eprintln!("  {side} {i} {place}: {}", cands.join(" | "));
        }
    }
    for v in &cut.vfacts {
        eprintln!("  vfact {v:?}");
    }
    for &(addr, size, val) in &cut.stable_cells {
        eprintln!("  stable cell {}:{size} = {}", ctx.tm.show(addr), ctx.tm.show(val));
    }
    if std::env::var_os("CVERIF_DEBUG_FACTS").is_some() {
        for (k, (e, w, _)) in cut.facts.iter().enumerate() {
            fn b(e: &Expr) -> String {
                match &e.kind {
                    EK::Const(k) => format!("{k}"),
                    EK::Local(v) => format!("v{v}"),
                    EK::Load(x) | EK::Cast(x) => b(x),
                    EK::Deref(x) => format!("*({})", b(x)),
                    EK::PtrAdd(x, i, _) => format!("{}+{}", b(x), b(i)),
                    EK::Bin(op, x, y) => format!("({} {op:?} {})", b(x), b(y)),
                    EK::LogNot(x) => format!("!{}", b(x)),
                    _ => "?".into(),
                }
            }
            eprintln!("  fact {k} {w} {}", b(e));
        }
    }
    for &(f, model) in &cut.inputs {
        eprintln!("  input{} {}", if model { " (model)" } else { "" }, ctx.tm.show(f));
    }
    for f in &cut.pures {
        let args: Vec<String> = f.args.iter().map(|&a| ctx.tm.show(a)).collect();
        eprintln!("  pure machine {} = {}({})", f.m, f.name, args.join(", "));
    }
}

/// The bounds on source variables (`VFact::AtMost`) guessed at one cut point of a plan, guessed
/// at every other cut point of the plan that has the variable among its locations.  A bound
/// that a later loop needs (a count the binary keeps scaled by the element size, the scaled
/// end compared with a pointer) is guessed only at that loop's cut, from the relations found
/// there, but it can only be proved there if the loops before carry it: the arrival at the
/// later loop comes from a step of the one before, which starts from that one's relation
/// alone.  (gcc -Os keeps `m + 4 * n` as the end of the fifth of nine loops over `m[0..n]`;
/// without `n <= 0x3fffffff` at the fourth, the step from the fourth leaves the source in the
/// fifth and the binary past it, `4 * n` wrapping round to 0.)  Like every fact, a guess the
/// base case and the step prove, dropped where an arrival refutes it.
/// Which of two fixed values a source variable holds by a condition on the inputs
/// (`VFact::EitherIf`), guessed at one cut point, guessed at every other cut point of the
/// attempt that has the variable among its locations.  A later loop's arrivals come from the
/// steps of the one before, where the variable is an unknown of which only the guess speaks:
/// guessed there from its own arrivals, the guess could only be one of two constants refuted
/// by an unknown (`mp_obj_int_formatted`'s sign at the prefix loop after the digit loop).
/// Each fact is given to a cut point once (`shared`), so that one an arrival refutes there is
/// not given again.  Like every fact, a guess the base case and the step prove, dropped where
/// an arrival refutes it; true where a cut point grew.
fn share_choices(cuts: &mut [Cut], shared: &mut Vec<(usize, VFact)>) -> bool {
    let mut found: Vec<(Place, T, T, T)> = Vec::new();
    for cut in cuts.iter() {
        for f in &cut.vfacts {
            if let VFact::EitherIf(VRef::C(j), x, y, c) = *f
                && !found.contains(&(cut.c_locs[j].place, x, y, c))
            {
                found.push((cut.c_locs[j].place, x, y, c));
            }
        }
    }
    let mut grew = false;
    for (n, cut) in cuts.iter_mut().enumerate() {
        if cut.retired {
            continue;
        }
        for &(place, x, y, c) in &found {
            if let Some(j) = cut.c_locs.iter().position(|l| l.place == place) {
                let f = VFact::EitherIf(VRef::C(j), x, y, c);
                if !cut.vfacts.contains(&f) && !shared.contains(&(n, f)) {
                    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                        eprintln!("  shared with ({}, {:#x}): {f:?}", cut.c_block, cut.m_pc);
                    }
                    shared.push((n, f));
                    cut.vfacts.push(f);
                    grew = true;
                }
            }
        }
    }
    grew
}

fn share_bounds(cuts: &mut [Cut]) {
    let mut found: Vec<(Place, u64)> = Vec::new();
    for cut in cuts.iter() {
        for f in &cut.vfacts {
            if let VFact::AtMost(VRef::C(j), k) = *f
                && !found.contains(&(cut.c_locs[j].place, k))
            {
                found.push((cut.c_locs[j].place, k));
            }
        }
    }
    for cut in cuts.iter_mut() {
        for &(place, k) in &found {
            if let Some(j) = cut.c_locs.iter().position(|l| l.place == place) {
                let f = VFact::AtMost(VRef::C(j), k);
                if !cut.vfacts.contains(&f) {
                    cut.vfacts.push(f);
                }
            }
        }
    }
}

/// A search inside a retry loop can leave by several exits to a common
/// block, then start a second loop. If GCC eliminates the outer retry,
/// the inner loops alone can account for every binary loop header.
/// Try cutting where the exits meet too, so the paths out of the search
/// do not each have to prove the code before the second loop.
fn between_loops(job: &Job, body: &Body, loops: &[CLoop], range: Code) -> Option<(Pair, BTreeSet<u32>)> {
    if loops.len() < 3 {
        return None;
    }
    let inner = loops.iter().filter(|l| l.innermost(loops)).count();
    if inner < 2 || inner == loops.len() {
        return None;
    }
    let mut incoming = vec![0; body.blocks.len()];
    let mut seen = HashSet::new();
    let mut pending = vec![0];
    while let Some(b) = pending.pop() {
        if seen.insert(b) {
            for s in successors(&body.blocks[b].term) {
                incoming[s] += 1;
                pending.push(s);
            }
        }
    }
    // Two predecessors are common even for a single if. Only guess
    // a unique join of three or more paths outside all the loops.
    let mut joins = incoming
        .into_iter()
        .enumerate()
        .filter(|(s, n)| *n >= 3 && loops.iter().all(|l| !l.inside.contains(s)));
    let (block, count) = joins.next()?;
    if joins.next().is_some() {
        return None;
    }
    let graph = flow::successors(job.image, range)?;
    let headers = flow::headers_in(&graph, range.start());
    if headers.len() != inner {
        return None;
    }
    let mut incoming = BTreeMap::new();
    for next in graph.values() {
        for &a in next {
            *incoming.entry(a).or_insert(0) += 1;
        }
    }
    let mut matches = incoming
        .into_iter()
        .filter(|(a, n)| *n == count && !headers.contains(a));
    let (pc, _) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some((
        Pair {
            block,
            pc,
            lead: 1,
            ratio: 1,
            sync: false,
        },
        headers,
    ))
}

/// Two disjoint Rust loops that test a guard and branch again on
/// entering the body, as in a scan from each end of a slice.
fn paired_scans(job: &Job, loops: &[CLoop]) -> bool {
    let [a, b] = loops else { return false };
    job.prog.rust.contains_key(&job.fid)
        && !a.inside.contains(&b.head)
        && !b.inside.contains(&a.head)
        && job.prog.funcs[job.fid as usize].body.as_ref().is_some_and(|body| {
            loops.iter().all(|l| {
                cut_chain(l.head) == 0 && l.cands[0] != l.head && matches!(body.blocks[l.cands[0]].term, Term::Br(..))
            })
        })
}

/// The plans of cut points to attempt from the pairings `by_loop` of each loop with the
/// binary, found on the path `ex` (with `side`, some of them on other paths, see
/// `prove_loops`): one loop at a time, then several together, the likeliest first.  With
/// `plain`, from the first path explored, which alone gives the plans of a loop with several
/// copies of its head and the cut where the arms of a dispatch meet.  (Only which cut points
/// are tried and in what order: each plan is checked as every other.)
///
/// The plans of several loops together are made from every path, the long one too where
/// the short one came first.  The pairings of an unrolled loop are only read off the long
/// path (`loop_pairs_scored`), and a function with two such loops is proved with both cut:
/// a plan that cuts one of them unrolls the other until its allowance is gone.  Whether the
/// long path is the first one depends on how far the search for a short one gets within its
/// allowance, a share of the work budget (`explore`): were these plans only made from the
/// first path, a function proved with a small budget, where the short search finds no path
/// on which the binary jumps backwards, would not be with a larger one, where it finds one
/// that shows no period (clang's `-funroll-loops` on two fills of the same pixels, one per
/// value).
#[allow(clippy::too_many_arguments)]
fn plans_of(
    job: &Job,
    chains: &Chains,
    ex: &Explored,
    loops: &[CLoop],
    by_loop: &[Vec<Pair>],
    side: &[(usize, Explored)],
    plain: bool,
) -> Vec<Vec<Pair>> {
    let per_loop: Vec<Vec<Pair>> = by_loop.iter().filter(|p| !p.is_empty()).cloned().collect();
    // One loop at a time first, then all loops together.
    let mut plans: Vec<Vec<Pair>> = per_loop.iter().flatten().map(|&p| vec![p]).collect();
    if plain {
        // A loop the binary has several copies of the head of.
        for l in loops {
            plans.extend(group_plans(ex, l));
        }
    }
    if per_loop.len() >= 2 {
        // With several loops, the likeliest cut of each together comes first: a loop
        // without a cut point can only be unrolled.
        // (the likeliest of each whose address and block no earlier loop took)
        let mut first: Vec<Pair> = Vec::new();
        for pairs in &per_loop {
            if let Some(&p) = pairs
                .iter()
                .find(|p| first.iter().all(|q| q.pc != p.pc && q.block != p.block))
            {
                first.push(p);
            }
        }
        let leading = first.len() == per_loop.len();
        // (The same with the innermost loops choosing first, and without a loop all
        // of whose cycles go through a block they took: the outer loop of a worklist
        // that the path explored left at its first test takes the address of the
        // loop inside it, which then takes that of the next, and so on.  Only where
        // to cut: the plan is checked as every other.)
        let mut order: Vec<usize> = (0..loops.len()).filter(|&i| !by_loop[i].is_empty()).collect();
        order.sort_by_key(|&i| loops[i].inside.len());
        let mut inner: Vec<Pair> = Vec::new();
        let mut whole = true;
        for i in order {
            let blocks: Vec<usize> = inner.iter().map(|p| p.block).collect();
            if cycles_cut(job, chains, &loops[i], &blocks) {
                continue;
            }
            match by_loop[i]
                .iter()
                .find(|p| inner.iter().all(|q| q.pc != p.pc && q.block != p.block))
            {
                Some(&p) => inner.push(p),
                None => whole = false,
            }
        }
        let mut front = 0;
        if leading {
            plans.insert(0, first.clone());
            front += 1;
        }
        // (Only where it pairs a loop otherwise: without a loop of the other alone, it
        // is that plan with a loop the step must go round without a cut point.)
        let same = |a: &[Pair], b: &[Pair]| a.len() == b.len() && a.iter().all(|p| b.contains(p));
        if whole && !inner.is_empty() && !(leading && inner.iter().all(|p| first.contains(p))) {
            plans.retain(|p| !same(p, &inner));
            plans.insert(0, inner);
            front += 1;
        }
        // A sample can take the same arm of a branch on every iteration,
        // making that arm look like a loop head. On another path it can
        // be skipped indefinitely. Before trying one loop at a time (and
        // unrolling the rest), also pair the same addresses with blocks
        // that cut every cycle, as in prefix_plan.
        if first.len() == loops.len() && side.is_empty() && disjoint_own_loops(loops) {
            let every: Option<Vec<Pair>> = first
                .iter()
                .zip(loops)
                .zip(by_loop)
                .map(|((p, l), pairs)| {
                    pairs
                        .iter()
                        .copied()
                        .find(|q| q.pc == p.pc && cycles_cut(job, chains, l, &[q.block]))
                })
                .collect();
            if let Some(every) = every
                && !plans[..front].iter().any(|p| same(p, &every))
            {
                plans.insert(front, every);
                front += 1;
            }
        }
        // Loops that are copies of one another (the same loop written several times
        // over, one after the other): the right cut of each is at the same block of
        // its body, at an address of the same kind, which the combinations below,
        // truncated, reach only for the first two pairings of the first loop.  So
        // with three loops or more, all with as many cut blocks, for each of the
        // first loop's likeliest pairings, the best-ranked pairing of every other
        // loop like it (its block in the same place among the loop's cut blocks, its
        // address the target of a backward jump or not as that one's), right after
        // the likeliest plans.  (gcc -O2 makes `for (j = n - 1; j >= 0; j--)` loops
        // tested at the bottom, where the loop test before the store, which ranks
        // first, goes with the source's block after it; gcc -Os tests the last loop
        // at the target of its backward jump, which ranks first there.  Only where to
        // cut: the plan is checked as every other.)
        let mine: Vec<usize> = (0..loops.len()).filter(|&i| !by_loop[i].is_empty()).collect();
        let width = mine.first().map_or(0, |&i| loops[i].cands.len());
        // (how many such plans are put first)
        let mut alike = 0;
        if mine.len() >= 3 && mine.iter().all(|&i| loops[i].cands.len() == width) {
            let kind = |i: usize, p: &Pair| {
                let place = loops[i].cands.iter().position(|&b| b == p.block);
                // (The first arrival of a pairing found by value is found by value in the base
                // case too, and which arrival it was on the path explored is of that path:
                // the remainder gcc runs before each of three fills is as long as the count
                // on the path round that fill.  Whether the address is the target of a
                // backward jump is known on the path the loop is paired from.)
                let lead = if p.sync { 0 } else { p.lead };
                let of = side.iter().find(|s| s.0 == i).map_or(ex, |s| &s.1);
                (place, of.back.contains(&p.pc), lead, p.ratio, p.sync)
            };
            for t in by_loop[mine[0]].iter().take(4) {
                let want = kind(mine[0], t);
                let mut diag: Vec<Pair> = Vec::new();
                for &i in &mine {
                    if let Some(&p) = by_loop[i]
                        .iter()
                        .find(|p| kind(i, p) == want && diag.iter().all(|q| q.pc != p.pc && q.block != p.block))
                    {
                        diag.push(p);
                    }
                }
                if diag.len() == mine.len() && !plans[..front].iter().any(|p| same(p, &diag)) {
                    plans.retain(|p| !same(p, &diag));
                    plans.insert(front, diag);
                    front += 1;
                    alike += 1;
                }
            }
        }
        let mut combos: Vec<Vec<Pair>> = vec![Vec::new()];
        for pairs in &per_loop {
            let mut next = Vec::new();
            for c in &combos {
                for &p in pairs.iter().take(4) {
                    if c.iter().any(|q: &Pair| q.pc == p.pc) {
                        continue;
                    }
                    let mut c = c.clone();
                    c.push(p);
                    next.push(c);
                }
            }
            combos = next;
            combos.truncate(24);
        }
        if !side.is_empty() || loops.iter().any(|l| l.head >> CHAIN_SHIFT != 0) {
            // (Loops of callees are mostly inside the function's own, or the other way
            // round: one loop alone is unrolled in the other, without end.  A loop
            // paired from another path is one the path explored does not go round,
            // which a plan without it has to unroll, query by query, until it is cut
            // (see `Lazy`).)
            // (The plans of one kind of pairing for every loop stay first with those before
            // them: they are plans of several loops too.)
            let lone = plans.len() - if alike > 0 { front } else { usize::from(leading) };
            let tail: Vec<Vec<Pair>> = plans.drain(plans.len() - lone..).collect();
            plans.extend(combos);
            plans.extend(tail);
        } else {
            plans.extend(combos);
        }
        // Pair each rotated loop at its body entry, after the initial
        // test, leaving the bounded retry to the ordinary step checker.
        if let Some((join, headers)) = &chains.between
            && ex.c.iter().any(|c| c.block == join.block)
            && ex.m.iter().any(|m| m.pc == join.pc)
        {
            let mut paired = Vec::new();
            for (l, pairs) in loops.iter().zip(by_loop) {
                if !l.innermost(loops) {
                    continue;
                }
                if let Some(&p) = pairs.iter().find(|p| {
                    l.cands.first() == Some(&p.block)
                        && p.block != l.head
                        && p.lead == 1
                        && p.ratio == 1
                        && !p.sync
                        && headers.contains(&p.pc)
                        && !paired.iter().any(|q: &Pair| q.pc == p.pc)
                }) {
                    paired.push(p);
                }
            }
            if paired.len() == headers.len() {
                paired.push(*join);
                paired.sort_by_key(|p| ex.c.iter().position(|c| c.block == p.block).unwrap_or(usize::MAX));
                plans.insert(0, paired);
            }
        }
    }
    // A dispatch that ends on a test at the top of the next iteration
    // may have duplicated that test. Cut where the arms meet and leave
    // the inner loops to the ordinary lazy search.
    if chains.dispatch
        && plain
        && let Some(body) = job.prog.funcs[job.fid as usize].body.as_ref()
    {
        for (l, pairs) in loops.iter().zip(by_loop) {
            if cut_chain(l.head) != 0
                || l.cands.first() != Some(&l.head)
                || !l
                    .inside
                    .iter()
                    .any(|&b| matches!(body.blocks[b].term, Term::Switch(..)))
            {
                continue;
            }
            if let Some(&p) = pairs.iter().find(|p| {
                p.block != l.head
                    && p.lead == 1
                    && p.ratio == 1
                    && successors(&body.blocks[p.block].term).contains(&l.head)
            }) {
                plans.retain(|v| v != &[p]);
                plans.insert(0, vec![p]);
                break;
            }
        }
    }
    // Prefer the first guarded block of a peeled dispatch. The
    // first iteration may already know which arm it will enter.
    if !chains.guarded_dispatch.is_empty() {
        for (l, pairs) in loops.iter().zip(by_loop) {
            if let Some(&p) = pairs.iter().find(|p| {
                l.cands.first() == Some(&p.block)
                    && p.block != l.head
                    && p.lead == 2
                    && p.ratio == 1
                    && !p.sync
                    && chains.guarded_dispatch.contains(&p.block)
            }) {
                plans.retain(|v| v != &[p]);
                plans.insert(0, vec![p]);
                break;
            }
        }
    }
    // Sampled from the first byte through the first byte of the
    // next unrolled group, the numbers of returns to each body give
    // its unrolling factor, even if the first scan uses an offset and
    // the second a remaining length. A single cut would leave the other
    // loop uncut. Try the two pairings in order of execution.
    if paired_scans(job, loops) {
        let mut back = ex.back.iter().filter_map(|&pc| {
            let n = ex.m.iter().filter(|s| s.pc == pc).count();
            (n >= 2).then_some((pc, n))
        });
        let mut pair = |i: usize| {
            let (pc, visits) = back.next()?;
            let block = loops[i].cands[0];
            let n = ex.c.iter().filter(|s| s.block == block).count();
            let p = by_loop[i].iter().find(|p| {
                p.block == block
                    && p.pc == pc
                    && p.lead == 1
                    && p.ratio > 1
                    && !p.sync
                    && 1 + (visits - 1) * p.ratio == n
            })?;
            Some(*p)
        };
        if let (Some(a), Some(b)) = (pair(0), pair(1))
            && back.next().is_none()
        {
            plans.insert(0, vec![a, b]);
        }
    }
    plans
}

/// The paths a plan's cut points are built from (see `prove_loops`): the path explored, the
/// other part's best path when the plan is from it, and the paths that go round a loop the
/// path explored does not reach (`side`, with the pairings by loop that say which).
struct Sources<'a> {
    ex: &'a Explored,
    alt: Option<&'a Explored>,
    side: &'a [(usize, Explored)],
    by_loop: &'a [Vec<Pair>],
}

impl Sources<'_> {
    /// The path the cut point of `pair` is built from.
    fn of(&self, pair: &Pair) -> &Explored {
        // (a pairing taken from another path is built from that path)
        match self.alt {
            Some(e) => e,
            None => (self.side.iter())
                .find(|(i, _)| self.by_loop[*i].contains(pair))
                .map_or(self.ex, |(_, e)| e),
        }
    }
}

/// What the size limit of objects says about a loop (by index, see `size_assumption`).
type LoopSize = (usize, (Expr, bool));

/// One plan of `prove_loops`: its cut points built from the paths explored, and the attempt
/// with them (again with what the size limit of objects says, see `size_assumption`).  On
/// failure, the cut points as built, for an attempt resumed later.
#[allow(clippy::too_many_arguments)]
fn try_plan(
    ctx: &mut Ctx,
    job: &Job,
    chains: &Chains,
    pre: &[T],
    (loops, sizes): (&[CLoop], &[LoopSize]),
    deferred: &mut Vec<Vec<Cut>>,
    plan: &[Pair],
    from: &Sources,
) -> Result<Proof, (Failure, Vec<Cut>)> {
    let mut cuts = Vec::new();
    for (id, &pair) in plan.iter().enumerate() {
        let group: Vec<u32> = plan.iter().filter(|q| q.block == pair.block).map(|q| q.pc).collect();
        let Some(cut) = build_cut(ctx, job, chains, from.of(&pair), id, pair, &group) else {
            break;
        };
        cuts.push(cut);
    }
    if cuts.len() != plan.len() {
        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
            eprintln!("no relation can be set up at {plan:x?}");
        }
        let f = Failure::new(
            "no-cut-pair",
            "no relation can be set up at the candidate cut points",
            3,
        );
        return Err((f, Vec::new()));
    }
    share_bounds(&mut cuts);
    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
        for cut in &cuts {
            show_cut(ctx, cut);
        }
    }
    let fresh = cuts.clone();
    chains.returned.set(false);
    chains.cut_short.set(false);
    let mut r = attempt(ctx, job, chains, pre, &mut cuts, 16);
    // (A cut point the attempt went without because the budget ran out while it
    // was set up: the attempt ran out of budget, whatever it then failed on.)
    if r.is_err() && chains.cut_short.take() {
        r = Err(Failure::new("budget", "work limit while setting up a cut point", 4));
    }
    // The binary leaves the function where the source goes round once more: a
    // rotated loop's exit test before its head, which the source makes after it.
    // Tried again at the end, letting the source run on (`retry_finishing`).
    // (Also where such a path was given a copy of the loop head instead.)
    if let Err(e) = &r
        && ((e.code == "events"
            && e.detail
                .contains("the binary returns where the source reaches a loop head"))
            || chains.returned.get())
        && fresh.iter().all(|c| c.ratio == 1 && !c.sync)
        && deferred.len() < 4
    {
        let mut again = fresh.clone();
        for c in again.iter_mut() {
            c.finish = true;
        }
        deferred.push(again);
    }
    if r.is_err() && !sizes.is_empty() {
        // Once more with what the size limit of objects says about the loops
        // the cut points are in.
        cuts = fresh.clone();
        let mut any = false;
        for cut in cuts.iter_mut() {
            for (l, a) in sizes {
                if loops[*l].inside.contains(&cut.c_block) {
                    cut.assumed.push(a.clone());
                    any = true;
                }
            }
        }
        if any {
            r = attempt(ctx, job, chains, pre, &mut cuts, 16);
        }
    }
    crate::workprof::note(|| {
        let at: Vec<String> = plan.iter().map(|p| format!("{:x}", p.pc & 0xffff)).collect();
        let how = match &r {
            Ok(_) => "ok".to_string(),
            Err(e) => e.code.to_string(),
        };
        format!("a[{}]{how}@{}", at.join(","), ctx.work())
    });
    match r {
        Ok(proof) => Ok(proof),
        Err(e) => Err((e, fresh)),
    }
}

/// A wrapper around callees with many inlined loops. One path can
/// bypass most of them, just as in a dispatch loop.
fn inline_loops(loops: &[CLoop]) -> bool {
    loops.len() >= 6 && loops.iter().all(|l| cut_chain(l.head) != 0)
}

/// A switch in a loop with many inner loops (a bytecode interpreter with a
/// decoder in each arm, or a parser with several loops per arm). A whole
/// path shows few of these in the same execution.
/// Start with one trip around the dispatch, cutting the inner loops as the
/// proof reaches them. As with every plan, all arms must then be proved.
fn dispatch_loop(job: &Job, chains: &Chains, loops: &[CLoop]) -> bool {
    const MIN_INNER: usize = 4;
    if loops.len() <= MIN_INNER || !lazy_ok(job, chains) || loops.iter().any(|l| cut_chain(l.head) != 0) {
        return false;
    }
    let Some(body) = job.prog.funcs[job.fid as usize].body.as_ref() else {
        return false;
    };
    loops.iter().any(|outer| {
        outer
            .inside
            .iter()
            .any(|&b| matches!(&body.blocks[b].term, Term::Switch(_, cases, _) if cases.len() >= 2))
            && loops
                .iter()
                .filter(|inner| inner.head != outer.head && outer.inside.contains(&inner.head))
                .count()
                >= MIN_INNER
    })
}

/// Prove the function by induction over `loops` (see `Chains` for their cut blocks).
fn prove_loops(
    ctx: &mut Ctx,
    job: &Job,
    pre: &[T],
    range: Code,
    loops: Vec<CLoop>,
    chains: &Chains,
    deferred: &mut Vec<Vec<Cut>>,
) -> Result<Proof, Failure> {
    let debug = std::env::var_os("CVERIF_DEBUG").is_some();
    let sizes: Vec<LoopSize> = (0..loops.len())
        .filter_map(|l| Some((l, size_assumption(job, chains, &loops[l])?)))
        .collect();
    let mut worst: Option<Failure> = None;
    let note = |f: Failure, worst: &mut Option<Failure>| {
        if worst.as_ref().is_none_or(|w| f.rank > w.rank) {
            *worst = Some(f);
        }
    };
    let saved = (ctx.limits, ctx.seg);
    let work0 = ctx.work();
    // The stage that cuts every loop where a path *prefix* shows it going round once.
    // (A function too large for a whole path has used the budget looking for one: this
    // stage has half as much again, a fixed amount of work like the rest.)
    let whole = (ctx.work_limit, ctx.max_terms, ctx.deadline);
    let extra = whole.0.saturating_sub(work0) / 2;
    let dispatch_limit = whole.0.saturating_add(whole.0.saturating_sub(work0));
    let allow = |ctx: &mut Ctx, renew: bool| {
        if whole.0 != u64::MAX {
            ctx.set_budget(whole.0.max(ctx.work() + extra), whole.1, whole.2);
            ctx.prover.forget_unknown();
            if renew {
                // (with a solver that holds none of the circuits of the attempts before:
                // this stage's questions do not pay for theirs)
                ctx.prover.renew();
            }
        }
    };
    let before_attempt = |e| {
        let w = match e {
            Stop::Truncated(w) => w,
            e => format!("{e:?}"),
        };
        Failure::new("budget", format!("{w} before any attempt"), 3)
    };
    let prefix_stage = |ctx: &mut Ctx, first: bool| {
        crate::workprof::note(|| format!("P@{}", ctx.work()));
        // (With a solver of the samples' own made afresh, as the function's is (see `allow`):
        // which path a steered prefix takes is the model of that solver, which depends on
        // every question it was asked before; those of the attempts that failed are not to
        // decide which cut points this stage finds.)
        ctx.sample_prover = None;
        ctx.prof_enter(|| "prefix-stage".into());
        let plan = prefix_plan(ctx, job, chains, pre, &loops, range, debug);
        let r = plan.filter(|(_, more)| {
            // A jump back inside a decoder can end the binary prefix before
            // it returns to the dispatch. If the source actually went round
            // an inner loop, give the whole path search the first attempt.
            !first
                || !more.exs.iter().any(|(li, ex)| {
                    loops.iter().any(|inner| {
                        inner.head != loops[*li].head
                            && loops[*li].inside.contains(&inner.head)
                            && ex.c.iter().filter(|s| s.block == inner.head).nth(1).is_some()
                    })
                })
        });
        let r = r.map(|(cuts, more)| {
            let mut all = cuts.clone();
            let r = attempt(ctx, job, chains, pre, &mut all, 16);
            if r.is_err() {
                for mut all in prefix_more(ctx, job, chains, pre, &loops, range, &cuts, more) {
                    if ctx.check_deadline().is_err() {
                        break;
                    }
                    match attempt(ctx, job, chains, pre, &mut all, 16) {
                        Ok(proof) => return Ok(proof),
                        Err(e) if debug => eprintln!("loop proof with other cuts from path prefixes failed: {e:?}"),
                        Err(_) => {}
                    }
                }
            }
            // (A cut point paired wrongly spoils the others: then each alone, those of loops
            // of callees too, whose prefixes are the least reliable.)
            if r.is_err() && cuts.len() >= 2 && cuts.iter().any(|c| c.c_block >> CHAIN_SHIFT != 0) {
                for (i, cut) in cuts.iter().enumerate().take(3) {
                    if ctx.check_deadline().is_err() {
                        break;
                    }
                    let mut one = vec![cut.clone()];
                    match attempt(ctx, job, chains, pre, &mut one, 16) {
                        Ok(proof) => return Ok(proof),
                        Err(e) if debug => eprintln!("loop proof with cut {i} from a path prefix failed: {e:?}"),
                        Err(_) => {}
                    }
                }
            }
            r
        });
        ctx.prof_exit();
        crate::workprof::note(|| {
            let how = match &r {
                None => "none".to_string(),
                Some(Ok(_)) => "ok".to_string(),
                Some(Err(e)) => e.code.to_string(),
            };
            format!("P{how}@{}", ctx.work())
        });
        if debug && let Some(Err(e)) = &r {
            eprintln!("loop proof with cuts from path prefixes failed: {e:?}");
        }
        r
    };
    let result = (|| {
        // A short path through the loops first; a long one if that is not enough (unrolled
        // loops only show their period after several iterations).
        let mut short = false;
        // The first path explored and its pairings, by loop (see below).
        let mut kept: Option<(Explored, Vec<Vec<Pair>>)> = None;
        // The plans attempted (the long path offers the short one's pairings again).
        let mut tried: Vec<Vec<Pair>> = Vec::new();
        // The budget ran out in the attempts of those plans.
        let mut spent = false;
        // The cut points of the first attempt that ran out of budget (not one that failed),
        // the likeliest of those stopped at their allowance (see below): resumed first with
        // the allowance of the stage that cuts at path prefixes.
        // (with whether it was stopped at the allowance of one plan, see below)
        let mut starved: Option<(Vec<Cut>, bool)> = None;
        // The stage that cuts at path prefixes was run already (`prefix_stage`, see below).
        let mut early = false;
        if !chains.call_copies.is_empty()
            || dispatch_loop(job, chains, &loops)
            || (inline_loops(&loops) && lazy_ok(job, chains))
        {
            // A single plan has to cover every loop. Give it up to the
            // function's remaining budget (induction normally gets half).
            ctx.set_budget(dispatch_limit, whole.1, whole.2);
            let r = prefix_stage(ctx, true);
            ctx.set_budget(whole.0, whole.1, whole.2);
            ctx.prover.forget_unknown();
            match r {
                Some(Ok(p)) => return Some(p),
                Some(Err(f)) => {
                    early = true;
                    note(f, &mut worst);
                }
                None => {}
            }
            if let Err(e) = ctx.check_deadline() {
                // The prefix search can use up the budget before it finds
                // any cuts, leaving no attempt to report the limit.
                worst.get_or_insert_with(|| before_attempt(e));
                return None;
            }
        }
        // A body with too many paths can benefit from joins before the other loop plans.
        let mut tried_inner = false;
        // The plans from a whole path not attempted when the budget ran out, with the paths
        // their cut points are built from.
        let mut leftover = None;
        for (stage, depths) in [&[3usize, 5, 8][..], &[12, 20][..]].into_iter().enumerate() {
            if spent {
                break;
            }
            ctx.prof_enter(|| format!("explore{stage}"));
            let ex = explore(ctx, job, chains, pre, &loops, range, depths, &[], stage == 1);
            ctx.prof_exit();
            let mut ex = match ex {
                Ok(ex) => ex,
                Err(f) => {
                    note(f, &mut worst);
                    continue;
                }
            };
            let plain = !short;
            short = true;
            // Candidate pairings per loop: a cut block of the source with a machine address that
            // was reached about as often on the explored path.  (On the long path the ordinary
            // pairings come after the unrolled ones: a loop entered by a forward jump at its
            // test that the short path passed only once is gone round on the long one.)
            // (with the rank of each, see `loop_pairs_scored`)
            let headers = std::cell::OnceCell::new();
            let mut scored: Vec<Vec<(usize, Pair)>> = loops
                .iter()
                .map(|l| {
                    let mut v = loop_pairs_scored(ctx, job, &ex, l, true, stage);
                    split_order(job, chains, l, &mut v);
                    // An outer loop can have a duplicated increment. The sampled
                    // back edge can go to just one copy. For a close score, try
                    // the body at a target that dominates a back edge instead.
                    if plain
                        && !l.innermost(&loops)
                        && let Some(&(best, p)) = v.first()
                        && p.block != l.cands[0]
                    {
                        let headers = headers.get_or_init(|| flow::loop_headers(job.image, range));
                        if !headers.contains(&p.pc)
                            && let Some(i) = v.iter().position(|(score, q)| {
                                *score <= best + 1 && q.block == l.cands[0] && headers.contains(&q.pc) && q.lead == 1
                            })
                        {
                            v[..=i].rotate_right(1);
                        }
                    }
                    v
                })
                .collect();
            let mut by_loop: Vec<Vec<Pair>> = scored.iter().map(|v| v.iter().map(|p| p.1).collect()).collect();
            let by_loop0 = by_loop.clone();
            // A loop the path explored does not reach (a hash table's probe loop, where the
            // path went round the linear search of the ordered table instead): its pairings
            // from a path found on the way that does go round it, and its cut points built
            // from that path (`side`).  Without them the loop has no cut point
            // in any plan and is only cut once an attempt has unrolled it (see `Lazy`), at the
            // cost of every query of the unrolled iterations.  (Only where to cut: the plans
            // are checked as every other.)  Only among the function's own loops: with loops of
            // callees, which are mostly inside the function's own or the other way round,
            // the plans with every loop cut come first already, and those with one more loop
            // paired take the budget of the attempts that cut the others lazily.
            let mut side: Vec<(usize, Explored)> = Vec::new();
            let watch: Vec<usize> = loops.iter().flat_map(|l| l.cands.iter().copied()).collect();
            let own_only = loops.iter().all(|l| l.head >> CHAIN_SHIFT == 0);
            // (One such loop only, which the path never arrived at, outside every other loop
            // and with none inside it: the other side of a branch the path took.  A loop the
            // path arrived at without going round it twice, one after the loop it went round
            // say, is cut by the attempts of the other plans when they get there, with the
            // state the path leaves it in; paired from another path, its plans come first and
            // take their budget.  Where several are missing, as the loops of a
            // branch of their own one after the other, the plans with all of them paired come
            // before those of the loops the path went round and take their budget; the
            // attempts of those cut the others as they get there.  A loop inside one the path
            // went round, or around it, is reached by the attempts of that loop's plans, which
            // cut it there with the outer loop's state as the path leaves it.)
            let missing: Vec<usize> = (0..loops.len()).filter(|&i| by_loop[i].is_empty()).collect();
            let nested = |i: usize| {
                (0..loops.len()).any(|k| {
                    k != i && (loops[k].inside.contains(&loops[i].head) || loops[i].inside.contains(&loops[k].head))
                })
            };
            // (Several such loops where a loop the path went round is paired first with
            // several of its rounds for one of the binary's, or by value: an attempt with such
            // a cut point cuts no other loop when it gets there (see `Lazy`), so that the
            // loops on the other sides of a `switch` are cut from their own paths or not at
            // all.)
            let several = by_loop.iter().any(|v| v.first().is_some_and(|p| p.ratio > 1 || p.sync));
            for (i, d, back, leaders, seed) in ex.others.clone() {
                let l = &loops[i];
                let mut entries = ex.c.iter().filter(|s| s.block == l.head);
                let (reached, repeated) = (entries.next().is_some(), entries.next().is_some());
                let visits = |e: &Explored| {
                    e.c.iter()
                        .any(|s| s.block == l.head && s.from.is_some_and(|b| l.inside.contains(&b)))
                };
                // Repeated tests with no iteration can be visits from an enclosing loop.
                // The path that actually goes round the inner loop shows its own back edge.
                let skipped = repeated && !visits(&ex);
                let alone = missing == [i] || (several && missing.contains(&i));
                if !own_only || (!skipped && (!alone || reached || nested(i))) || ctx.check_deadline().is_err() {
                    continue;
                }
                let mut targets = leaders;
                ctx.no_compare = true;
                let r = replay(ctx, job, chains, pre, &watch, d, back, &mut targets, seed);
                ctx.no_compare = false;
                if let Ok(e) = r
                    && (!skipped || visits(&e))
                {
                    let mut pairs = loop_pairs_scored(ctx, job, &e, &loops[i], true, stage);
                    if !skipped && let Some(p) = guarded_iteration(job, chains, l, &e) {
                        pairs.retain(|q| q.1 != p);
                        pairs.insert(0, (0, p));
                    }
                    if !pairs.is_empty() {
                        by_loop[i] = pairs.iter().map(|p| p.1).collect();
                        scored[i] = pairs;
                        side.push((i, e));
                    }
                }
            }
            let plans = plans_of(job, chains, &ex, &loops, &by_loop, &side, plain);
            if plans.is_empty() && ex.alt.is_none() {
                let f = Failure::new(
                    "no-cut-pair",
                    "no address of the binary is reached as often as a loop head of the source, with the same calls made",
                    2,
                );
                note(f, &mut worst);
            }
            // (each plan with whether it is from the other part's path, see below)
            let mut plans: Vec<(Vec<Pair>, bool)> = (plans.into_iter())
                .filter(|p| !tried.contains(p))
                .take(64)
                .map(|p| (p, false))
                .collect();
            // The best path of the other part of the search (`Explored::alt`): its plans in
            // turn with those of the path explored, from the second attempt on.  Which of the
            // two scores better depends on which path each part happens to find within its
            // allowance, and the pairings of one path may all be wrong where the other's are
            // right (a path round both of `str_rsplit`'s loops, found blindly, on which the
            // binary passes its inner loop's head once; the steered one round the inner loop
            // three times): the proof must not depend on which it was.  (Only which cut points
            // are tried: each plan is checked as every other.)
            let mut alt = ex.alt.take();
            let mut alt_ex: Option<Explored> = None;
            let mut k = 0;
            loop {
                if (k > 0 || plans.is_empty())
                    && let Some((d, back, mut targets, seed)) = alt.take()
                    && ctx.check_deadline().is_ok()
                {
                    ctx.no_compare = true;
                    let r = replay(ctx, job, chains, pre, &watch, d, back, &mut targets, seed);
                    ctx.no_compare = false;
                    if let Ok(e) = r {
                        let alt_scored: Vec<Vec<(usize, Pair)>> = loops
                            .iter()
                            .map(|l| {
                                let mut v = loop_pairs_scored(ctx, job, &e, l, true, stage);
                                split_order(job, chains, l, &mut v);
                                v
                            })
                            .collect();
                        let by_alt: Vec<Vec<Pair>> =
                            alt_scored.iter().map(|v| v.iter().map(|p| p.1).collect()).collect();
                        let more = plans_of(job, chains, &e, &loops, &by_alt, &[], plain);
                        let more: Vec<Vec<Pair>> = (more.into_iter())
                            .filter(|p| !tried.contains(p) && !plans.iter().any(|q| q.0 == *p))
                            .take(64)
                            .collect();
                        crate::workprof::note(|| format!("alt{}@{}", more.len(), ctx.work()));
                        if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                            eprintln!("plans from the other path: {more:x?}");
                        }
                        // (merged by the rank of their pairings: a plan of one loop of the
                        // other path before those of this one that rank lower, a plan of
                        // several loops ranking as its least likely pairing; those of several
                        // loops of the other path after all)
                        let rank = |scored: &[Vec<(usize, Pair)>], plan: &[Pair]| {
                            let of = |p: &Pair| scored.iter().flatten().filter(|x| x.1 == *p).map(|x| x.0).min();
                            plan.iter().map(of).try_fold(0, |m, r| Some(m.max(r?)))
                        };
                        let (mut singles, multis): (Vec<Vec<Pair>>, Vec<Vec<Pair>>) =
                            more.into_iter().partition(|p| p.len() == 1);
                        singles.sort_by_key(|p| rank(&alt_scored, p).unwrap_or(usize::MAX));
                        let mut singles = singles.into_iter().peekable();
                        for (p, a) in plans.split_off(k) {
                            let r = rank(&scored, &p).unwrap_or(usize::MAX);
                            while let Some(q) = singles.next_if(|q| rank(&alt_scored, q).unwrap_or(usize::MAX) < r) {
                                plans.push((q, true));
                            }
                            plans.push((p, a));
                        }
                        plans.extend(singles.chain(multis).map(|q| (q, true)));
                        alt_ex = Some(e);
                    }
                }
                let Some((plan, from_alt)) = plans.get(k).cloned() else {
                    break;
                };
                k += 1;
                tried.push(plan.clone());
                if let Err(e) = ctx.check_deadline() {
                    // The attempts made so far say more than the limit that ended them.
                    note(before_attempt(e), &mut worst);
                    // (on to the cut points from path prefixes, which have an allowance of
                    // their own: a plan from a whole path that fails slowly must not take it)
                    spent = true;
                    break;
                }
                let from = Sources {
                    ex: &ex,
                    alt: alt_ex.as_ref().filter(|_| from_alt),
                    side: &side,
                    by_loop: &by_loop,
                };
                // A plan's attempts, after the first plan's and where other plans come after
                // them, get at most half the budget the induction started with (`extra`): an
                // attempt that neither succeeds nor fails soon (a step whose paths each go
                // round the loop once more, with relations refuted one round at a time) would
                // otherwise take the whole budget, and whether the plans after it are tried
                // at all would depend on whether it happens to end before the budget does, so
                // that a higher work limit could prove less.  A plan stopped there is resumed
                // at the end like any other that ran out of budget (`starved`).  (Only the
                // order in which cut points are tried: every attempt is checked as any other.)
                let lim = (ctx.work_limit, ctx.max_terms, ctx.deadline);
                let capped = lim.0 != u64::MAX && k < plans.len() && tried.len() > 1;
                // Like the prefix plan, a peeled dispatch has to
                // cover all of its arms and their inner loops.
                let peeled = plan.len() == 1 && plan[0].lead == 2 && chains.guarded_dispatch.contains(&plan[0].block);
                if peeled {
                    ctx.set_budget(dispatch_limit, lim.1, lim.2);
                } else if capped {
                    ctx.set_budget(lim.0.min(ctx.work().saturating_add(extra)), lim.1, lim.2);
                }
                let r = try_plan(ctx, job, chains, pre, (&loops, &sizes), deferred, &plan, &from);
                if capped || peeled {
                    ctx.set_budget(lim.0, lim.1, lim.2);
                    // (what was given up on under the smaller budget is asked again)
                    ctx.prover.forget_unknown();
                }
                match r {
                    Ok(proof) => return Some(proof),
                    Err((e, fresh)) => {
                        if debug {
                            eprintln!("loop proof with cuts {plan:x?} failed: {e:?}");
                        }
                        if e.code == "budget" && starved.is_none() {
                            starved = Some((fresh, capped));
                        }
                        let crowded = e.code == "body-too-large";
                        // (Only where the step had too many paths: another body too large,
                        // one gone round again without a cut point, is not what cut points at
                        // inner joins help, and the retry takes the budget that a difference
                        // the attempts after it would find needs.)
                        let wide = crowded && e.detail.contains("too many paths");
                        note(e, &mut worst);
                        if job.joins && wide && !tried_inner && !chains.crowded.borrow().is_empty() {
                            tried_inner = true;
                            let left = ctx.work_limit.saturating_sub(ctx.work());
                            allow(ctx, false);
                            if chains.dispatch {
                                // A dispatch plan must cover all the cases.
                                // Its joins share the same full allowance as
                                // its initial attempt with path prefixes.
                                ctx.set_budget(ctx.work_limit.max(dispatch_limit), whole.1, whole.2);
                            }
                            let r = retry_inner(ctx, job, pre, chains);
                            if whole.0 != u64::MAX {
                                ctx.set_budget(ctx.work().saturating_add(left), whole.1, whole.2);
                                ctx.prover.forget_unknown();
                            }
                            match r {
                                Ok(proof) => return Some(proof),
                                Err(f) => note(f, &mut worst),
                            }
                        }
                        // An attempt with too many paths through a loop body: the stage that
                        // cuts at path prefixes now, before the other plans, as where an
                        // attempt runs out of budget (which ends the plans, see above).
                        // Whether an attempt with too many paths gets to the end of them or
                        // runs out of budget on the way depends on the budget and on what
                        // each query costs: the stage that may prove the function is then
                        // run from the same point either way, not after attempts that the
                        // one case makes and the other does not, which leave the state
                        // that stage starts from changed (the solver, the paths explored,
                        // the cut points kept for later attempts).  The other plans have
                        // the budget they had left after it.  (Only the order in which the
                        // cut points are tried: every attempt is checked as any other.)
                        if crowded && !early {
                            early = true;
                            let left = ctx.work_limit.saturating_sub(ctx.work());
                            allow(ctx, true);
                            let r = prefix_stage(ctx, false);
                            if whole.0 != u64::MAX {
                                ctx.set_budget(ctx.work().saturating_add(left), whole.1, whole.2);
                                ctx.prover.forget_unknown();
                            }
                            match r {
                                Some(Ok(proof)) => return Some(proof),
                                Some(Err(f)) => note(f, &mut worst),
                                None => {}
                            }
                        }
                    }
                }
            }
            if spent {
                // (the plans not attempted, for after the attempt that ran out, see below)
                let rest = plans.split_off(k.saturating_sub(1));
                crate::workprof::note(|| format!("S{}", rest.len()));
                leftover = Some((rest, ex, side, alt_ex, by_loop));
            } else if plain {
                kept = Some((ex, by_loop0));
            }
        }
        // A loop head of the source that the binary has in several places, of which the path
        // explored passed only one (the compiler made a copy of the loop for each way into
        // it): a path through another, and both together.
        if let Some((ex0, pairs0)) = kept.take().filter(|_| !spent)
            && let Ok(ex1) = {
                ctx.prof_enter(|| "explore-copy".into());
                let r = explore(ctx, job, chains, pre, &loops, range, &[3, 5, 8], &ex0.back, false);
                ctx.prof_exit();
                r
            }
        {
            let mut tries = 0;
            for (li, l) in loops.iter().enumerate() {
                let pairs1 = loop_pairs(ctx, job, &ex1, l, true, 0);
                for p0 in pairs0[li].iter().take(3) {
                    for p1 in pairs1.iter().take(3) {
                        if p0.block != p1.block
                            || p0.pc == p1.pc
                            || p0.lead != p1.lead
                            || p0.ratio != 1
                            || p1.ratio != 1
                        {
                            continue;
                        }
                        if tries >= 6 || ctx.check_deadline().is_err() {
                            break;
                        }
                        tries += 1;
                        let group = [p0.pc, p1.pc];
                        let (Some(a), Some(b)) = (
                            build_cut(ctx, job, chains, &ex0, 0, *p0, &group),
                            build_cut(ctx, job, chains, &ex1, 1, *p1, &group),
                        ) else {
                            continue;
                        };
                        let mut cuts = vec![a, b];
                        match attempt(ctx, job, chains, pre, &mut cuts, 16) {
                            Ok(proof) => return Some(proof),
                            Err(e) => {
                                if debug {
                                    eprintln!("loop proof with cuts {p0:x?} {p1:x?} failed: {e:?}");
                                }
                                note(e, &mut worst);
                            }
                        }
                    }
                }
            }
        }
        // No whole path through the loops was found, or none gave a proof: cut every loop
        // where a path *prefix* shows it going round once (unless that was done already,
        // after an attempt that had too many paths, see above).
        let renew = !tried.is_empty();
        allow(ctx, renew);
        // An attempt from a whole path that was getting on when the budget ran out: the same
        // attempt again, before cutting at path prefixes (which mostly finds the same cut
        // points or near ones, and begins again with them).  This one goes on where it
        // stopped: the prover kept its answers, and the terms are those built before.  (The
        // same attempt with the same cut points: a proof it gives is one like any other, with
        // every obligation checked again.)  Its allowance is twice this stage's, as large as
        // the loops had to begin with: its first rounds go again at a fraction of their cost,
        // and the work is spent on the rounds it had not reached (gcc's `dict_update` at
        // `-O2` needs a third more than this stage's).  If it fails, this stage has its whole
        // allowance still: an attempt nowhere near its end does not take what cutting at path
        // prefixes needs.  An attempt that was stopped at the allowance of one plan (see
        // above) gets that allowance again on top: the work the plans after it took is what
        // it would have had (MicroPython's `mp_repl_continue_with_input` at `-O2`).
        if let Some((mut cuts, capped)) = starved.take() {
            if whole.0 != u64::MAX {
                let more = if capped { 3 * extra } else { 2 * extra };
                ctx.set_budget(whole.0.max(ctx.work() + more), whole.1, whole.2);
            }
            let r = attempt(ctx, job, chains, pre, &mut cuts, 16);
            crate::workprof::note(|| {
                format!(
                    "R{}@{}",
                    r.as_ref().map_or_else(|e| e.code.to_string(), |_| "ok".into()),
                    ctx.work()
                )
            });
            let resumed_out = r.as_ref().is_err_and(|e| e.code == "budget");
            match r {
                Ok(proof) => return Some(proof),
                Err(e) => {
                    if debug {
                        eprintln!("loop proof resumed failed: {e:?}");
                    }
                    note(e, &mut worst)
                }
            }
            // The resumed attempt failed before its allowance ran out: the plans of the
            // whole path that the first one left no budget for, in their order, with what is
            // left of that allowance.  (Only which cut points are tried: each attempt is
            // checked as every other.)
            if !resumed_out && let Some((rest, ex, side, alt_ex, by_loop)) = leftover.take() {
                for (plan, from_alt) in rest {
                    if ctx.check_deadline().is_err() {
                        break;
                    }
                    let from = Sources {
                        ex: &ex,
                        alt: alt_ex.as_ref().filter(|_| from_alt),
                        side: &side,
                        by_loop: &by_loop,
                    };
                    match try_plan(ctx, job, chains, pre, (&loops, &sizes), deferred, &plan, &from) {
                        Ok(proof) => return Some(proof),
                        Err((e, _)) => {
                            if debug {
                                eprintln!("loop proof with cuts {plan:x?} after the one resumed failed: {e:?}");
                            }
                            note(e, &mut worst);
                        }
                    }
                }
            }
            allow(ctx, renew);
        }
        if early {
            ctx.set_budget(whole.0, whole.1, whole.2);
            return None;
        }
        let r = prefix_stage(ctx, false);
        ctx.set_budget(whole.0, whole.1, whole.2);
        match r? {
            Ok(proof) => return Some(proof),
            Err(e) => note(e, &mut worst),
        }
        None
    })();
    ctx.limits = saved.0;
    ctx.seg = saved.1;
    ctx.decisions.clear();
    result.ok_or_else(|| worst.unwrap_or_else(|| Failure::new("unsupported-shape", "no attempt was made", 0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_facts_classify_shared_terms_once() {
        let mut ctx = Ctx::new(Limits::default());
        let x = ctx.tm.sym("r0", 32);
        let y = ctx.tm.sym("r1", 32);
        let entry = HashSet::from([x, y]);
        // Both operands use the previous value at every level. Following
        // every path to the input would take over 2^48 visits.
        let mut value = x;
        for _ in 0..48 {
            let left = ctx.tm.add(value, y);
            let right = ctx.tm.xor(value, y);
            value = ctx.tm.mul(left, right);
        }
        let plain = ctx.tm.ult(value, x);
        assert_eq!(input_fact_returns(&ctx, &entry, plain), Some(false));
        let ret = ctx.tm.sym("ret0:f", 32);
        let returned = ctx.tm.ult(value, ret);
        assert_eq!(input_fact_returns(&ctx, &entry, returned), Some(true));
        // Even after finding a return value, all other leaves must qualify.
        let local = ctx.tm.sym("local", 32);
        for bad in [ctx.tm.ult(local, ret), ctx.tm.ult(ret, local)] {
            assert_eq!(input_fact_returns(&ctx, &entry, bad), None);
        }
    }

    #[test]
    fn each_cut_point_by_value_has_its_own_key() {
        // (told apart by the source location they read)
        let key = |j: usize| (Place::Reg(0), j, Cand::Rel(j, View::Same), Place::Reg(0));
        let keys: Vec<KeyAt> = vec![
            (8, 0x80d2, vec![], key(0)),
            (13, 0x813c, vec![], key(5)),
            (13, 0x8200, vec![0x81fe], key(6)),
            (13, 0x8200, vec![], key(7)),
            (18, 0x8300, vec![0x82fe], key(9)),
        ];
        let read = |block, pc, via| key_at(&keys, block, pc, via).map(|k| k.1);
        assert_eq!(read(8, 0x80d2, None), Some(0));
        assert_eq!(read(13, 0x813c, Some(0x8100)), Some(5));
        // Not a cut point: the source at the block of another one, or at none.
        assert_eq!(read(13, 0x80d2, None), None);
        assert_eq!(read(8, 0x813c, None), None);
        assert_eq!(read(9, 0x80d2, None), None);
        assert_eq!(read(8, 0x80d4, None), None);
        // The cut point entered by the way the binary came first, then the one every arrival
        // enters, as `cut_at` finds them; one entered by other ways alone is not arrived at.
        assert_eq!(read(13, 0x8200, Some(0x81fe)), Some(6));
        assert_eq!(read(13, 0x8200, Some(0x8000)), Some(7));
        assert_eq!(read(13, 0x8200, None), Some(7));
        assert_eq!(read(18, 0x8300, Some(0x82fe)), Some(9));
        assert_eq!(read(18, 0x8300, Some(0x8000)), None);
        assert_eq!(read(18, 0x8300, None), None);
    }

    #[test]
    fn a_loop_and_an_indirect_jump_keep_induction_available() {
        let flow = |code: &[u8]| {
            let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
            flow::acyclic(&image, Code::span(0x1000, 0x1000 + code.len() as u32))
        };
        // A self-loop and a computed jump both have no known acyclic
        // instructions. Neither case can rule out a loop.
        assert_eq!(flow(&[0xfe, 0xe7]), (vec![], false)); // b .
        assert_eq!(flow(&[0x18, 0x47]), (vec![], false)); // bx r3
        assert_eq!(flow(&[0x70, 0x47]), (vec![0x1000], true)); // bx lr
    }

    /// What a failure is reported as where a limit on the loops looked at was reached: the
    /// limit and its value, then the failure.
    #[test]
    fn a_limit_reached_is_reported_with_its_value() {
        let fail = || Failure::new("step-failed", "the step", 2);
        let none = || Failure::new("no-looping-path", NO_PATH, 0);
        let mut chains = Chains::new(0);
        let f = chains.limit_reached(fail());
        assert_eq!((f.code, &*f.detail, f.rank), ("step-failed", "the step", 2));

        // (a whole path round one loop that needed more branch decisions than it may make:
        // only where no path was found)
        chains.steer_deep.set(160);
        assert_eq!(chains.limit_reached(fail()).code, "step-failed");
        let f = chains.limit_reached(none());
        assert_eq!(f.code, "loop-limit");
        assert!(
            f.detail.starts_with(
                "a path round a loop of the source needed more than 160 branch decisions; no-looping-path: "
            )
        );

        // (an attempt that wanted one cut point more than it may have)
        chains.cut_max = 3;
        assert!(chains.room(2));
        assert_eq!(chains.limit_reached(fail()).code, "step-failed");
        assert!(!chains.room(3));
        let f = chains.limit_reached(fail());
        assert_eq!((f.code, f.rank), ("loop-limit", 2));
        assert_eq!(
            f.detail,
            "an attempt needed more than 3 cut points; step-failed: the step"
        );
        assert!(
            chains
                .limit_reached(none())
                .detail
                .starts_with("an attempt needed more than 3 cut points; ")
        );

        // (an attempt that was still adding cut points in its last round: only where the
        // relation did not stabilise)
        let chains = Chains::new(0);
        chains.rounds_full.set(60);
        assert_eq!(chains.limit_reached(fail()).code, "step-failed");
        let f = chains.limit_reached(Failure::new("no-relation", "the relation", 2));
        assert_eq!(f.code, "loop-limit");
        assert_eq!(
            f.detail,
            "an attempt was still adding cut points after 60 rounds; no-relation: the relation"
        );
        assert_eq!(round_max(&chains), ROUNDS);
        let mut chains = Chains::new(0);
        chains.cut_max = cut_max(600);
        assert_eq!(round_max(&chains), 200);

        // (calls with loops that got no call stack)
        chains.stacks_full = true;
        let f = chains.limit_reached(fail());
        assert_eq!(f.code, "loop-limit");
        assert!(f.detail.contains("(1 call stacks)") && f.detail.ends_with("; step-failed: the step"));
    }

    /// The cut points an attempt may have grow with the loops of the source.
    #[test]
    fn the_cut_points_grow_with_the_loops() {
        assert_eq!(cut_max(0), LAZY_MAX);
        assert_eq!(cut_max(LAZY_MAX / 2), LAZY_MAX);
        assert_eq!(cut_max(400), 800);
    }
}
