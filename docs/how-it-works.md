# How it works

Both the C function and the machine code are executed *symbolically* over the
same symbolic inputs: the argument registers and stack slots defined by the
AAPCS, the initial contents of memory, and the results of calls to functions
defined elsewhere. Every value either side computes is a term in one shared,
hash-consed bit-vector language whose constructors normalise aggressively, so
the two sides usually arrive at the *same* term. What normalisation cannot
settle goes to a built-in prover: terms are bit-blasted into an incremental
CDCL SAT solver.

Some normal forms are there because the solver alone cannot decide them on large
terms. A 64-bit value is kept in the 32-bit words a Cortex-M holds it in: a 64-bit
sum keeps each summand as its two words, and the carries of an `adds`/`adc` chain
are the high word of the sum of the low words whichever way the compiler associated
the additions, so double-word arithmetic meets the source's without the solver
deciding an adder. Rotations written with shifts meet the rotate instruction after
any number of rounds of a hash, chains of exclusive ors are put in one order, and a
field of a very deep term is kept as a field rather than copied at that width (each
rotation of SHA-256's state would otherwise copy all the earlier rounds).
`sha256_Transform` (64 rounds) is proved in about 10 000 work units this way; SHA-512's
transform is not yet (from the second round on the two sides still differ in form, and
the solver is left the whole state).

For each path through the C function, the machine code is executed under that
path's condition; where the machine code branches on something the condition
does not determine, both directions are explored. At the end of every path —
and at every call to an external function — cverif proves that:

- the return value is the same;
- every memory location either side wrote holds the same value;
- external calls happen in the same order with the same arguments;
- callee-saved registers and the stack pointer are restored;
- the machine code stores nothing outside what the source writes: not into
  its caller's frame and not into other objects. An access to the stack
  *below* the stack pointer is reported as a hazard (see
  [Hazards](#hazards-accesses-below-the-stack-pointer)).

The stack the function runs on is 8-byte aligned at entry, more than a
megabyte away from both ends of the address space, and not in read-only
memory of the image (code and constants). A function whose code rounds a stack
address down to place a local aligned on 16 to 64 bytes (`bic rN, rN, #15`,
`bfc`, or a shift right and left) and is not proved as it is, is verified once
for each value the stack pointer's bits above bit 2 can have up to that
alignment; it is proved if every case is.

When a call exposes a fixed-size local and the verifier has identified its
stack slot, the local and a statically allocated object have separate storage.
If a proposed difference depends on overlapping them, cverif checks it again
with those two byte ranges disjoint. The static object needs a definition
in the source and an object symbol covering it in writable memory. Gaps
between objects remain available to the stack.

Memory is modelled with the guarantees a compiler may use and no others. A
local whose address has not been given away aliases nothing; once it has been
passed to an external function or stored where one can find it, any pointer
obtained afterwards may point into it, except through an access that lies
further from that pointer than the local is long (`o->sub[i]` at offset 12, the
local 8 bytes) or, unless strict aliasing is off, through a member of a
structure that GCC and clang both take not to touch an object of the local's
type (see [what a member access says](#what-a-member-access-says)).
The verifier tracks call order separately from changes to world memory.
For example, `strlen` produces a return value but leaves world memory
unchanged. A pointer returned by a subsequent call can point into a local
given to that call. It cannot point into a local created and handed out
by a later call.

The source gives a local's address no
value of its own; it is fixed where the binary shows where it keeps the local
(passed to a callee, stored in memory compared at a call or the return). The
value compared need not hold the address on every input: where the address is
stored in a record and a later store of the same path may land on it
(`p->ptr = &local; *slot = p;`, where by ISO C's effective-type rules `slot`
may point at `p->ptr`; a byte stored through a `char *`), the callee finds the
address on the inputs where the later store missed it and the later value on
the others, on which every place would do. The local is placed where the
binary's value has it on the former, if that is the only place in the frame
for which the two values agree there, and the whole value is then compared on
every input (#257): a binary that makes the later store after the call, or not
at all, is a difference on an input of the second kind. The place is checked
as any other (inside the frame, above the stack pointer at the call, aligned,
apart from the other locals), and the local's contents are compared at the
call on every input, since the source lets a callee reach a local once its
address was stored where one can read it; a difference in them on the inputs
of the second kind alone is `UNSUPPORTED`, not a difference, since nothing
there tells the callee where the local is. Where
the two sides part ways (one calls or returns where the other does not) on a
path whose branches read such an address back, through a pointer that may point
at the global the source stored it in, the local is placed where the binary's
memory at that global says, if that is the only place in the frame that makes
the two values agree, and the path is dropped if no input takes it with the
local there (#55). Where the branch was decided by the address itself (a
routine that measures the stack compares `top - (char *)&local` with a limit,
as MicroPython's `mp_stack_check` does once `mp_stack_usage` is inlined into
it, #197), the local is placed where the binary's own test on that path has it:
a place read from the machine code (`sp0 + d`), inside the frame the function's
code allocates, aligned for the local's type, apart from the locals placed
already, and with which no input takes the two paths together; the path is
then dropped. That place is the local's for the whole function: paths are
only ever ruled out under one place per local, and a path that puts the same
local elsewhere (passes another address to a callee, returns another) is not
proved (`UNSUPPORTED`), so that one choice of the address explains every path.
A test that goes the other way, or reads another limit, leaves a path some
input takes with the local at that place, and is a difference. Two locals
that one path needs placed together this way must lie apart, also when their
lifetimes do not overlap; where they do not, nothing is placed and the
difference is reported. On top of that the source side assumes
what the C standard makes undefined otherwise: lvalues of incompatible types
do not overlap (the character types excepted), an object modified while a
`restrict` pointer to it is live is accessed only through that pointer, a
dereferenced pointer is not null, an access through a pointer lies entirely
inside one object and has a type that the object's declared type allows (an
access `p->m` implies an object of `p`'s structure type there, even for a
character member), a pointer of unknown origin (a parameter, a value read from
memory or returned by an external function) does not point into an object with
internal linkage whose address does not escape (it is taken at most into local
pointers used to access the object), and an object with internal linkage that
the program never writes and whose address it never takes keeps its initial
value. A `memcpy`, `memmove` or `memset` writes only its destination range, which
is inside one object: one into memory of the world leaves a `static` whose
address does not escape as it was, and a local that its destination cannot point
into (the destination was computed before the local's address was given away).
After a `memset` the bytes of its destination range hold the fill byte, however
long the range (one longer than 64 KiB is a call on both sides, matched as one,
not expanded into stores). No object wraps around the end of the address space or ends with its last byte
(a pointer one past it compares greater than its elements): an access through a
pointer, and the bytes from the pointer it was computed from to the access, stay
below address 0xffffffff.

A function with internal linkage that the program only ever calls directly may
be specialised by the compiler to its callers: argument ranges propagated into
it, its result left undefined when no caller uses it. Its code is verified
through its callers, which follow calls into it; on its own, a difference is
reported as `INCONCLUSIVE`, not as a mismatch. (A function with external linkage
is verified for every argument, whatever its callers pass: see
[External functions compiled for their callers](#external-functions-compiled-for-their-callers).)
An object with internal linkage
that a relocatable object does not contain at all (the compiler deleted it, for
example a static that is only ever written) is kept by the source side alone:
its stores are not compared, and a result that depends on its contents is
`UNSUPPORTED`. In a linked image the same holds for a static that nothing can
observe, when the image has no symbol for it and keeps the local symbols of
its units: the program only ever stores to it by name (never reads it, never
takes its address otherwise, names it in no `asm`), it is neither `volatile`
nor given an attribute such as `used`, `section` or `alias`, no function the
front end could not read names it (no identifier and no word of a string
literal of its body is the object's name), and its unit defines no `naked`
function or other body in assembly (one the unit only declares, defined in
another unit, cannot name it: Trezor's `bootutils.c` calls the `naked`
`call_with_new_stack` of `sysutils.c`). A store the binary makes anywhere else
is still a difference.

clang replaces a static structure or array whose address is never used as a
whole by one object per member or element the program uses (`st.0`, `args.0`),
and drops the rest. A structure's parts are bound to its members where their
sizes leave one way to do it; an array's to the elements the source accesses,
when every use of the array in the program is the load or store of an element
at a constant index, the parts are as many as the places accessed, in the same
order and of the same sizes, and hold the source's initial values. An access
to an element no part holds is `UNSUPPORTED`.

The C side records the conditions under which the program has defined
behaviour (no signed overflow, no division by zero, in-range shifts, in-bounds
accesses to known objects). The machine code only has to match on inputs that
satisfy them, which is precisely the freedom the C standard gives a compiler.

That freedom does not reach back past a point where the program may stop: a
call to a function defined elsewhere (it may exit, loop for ever or jump
away), an inline assembly statement, or a volatile access (a write to a
register may reset the device). What the source does up to such a point is
defined whatever it does after it, so a condition the source records after one
of its calls or volatile accesses holds for the binary only once the binary
has made that call or access (and every one before it), not before. A binary
that makes an access that may fault (misaligned, on a core where that faults)
before a call, where the source makes the access only after it, differs; so
does one that leaves the call or a volatile access out on the inputs for which
the source has undefined behaviour later (an index out of bounds, a signed
overflow, a null pointer, `__builtin_unreachable()`):

    MISMATCH  after_call  14 bytes  binary traps (the access at 0x10004 is at an address that is not a multiple of 4, which faults on ARMv6-M) where the source is calling stop

A source path that is certainly undefined after its last call or volatile
access is dropped only once the binary has made all of them.

A call of a pure function of a hosted program's C library (`strlen`, `memcmp`,
`strncmp`...), which writes nothing and returns, is no such point: what the
source must not do after it holds from the last call or volatile access before
it that is one. So a binary that leaves such a call out (GCC computes
`memcmp(p, "TRZC", 4) != 0` in line) is compared under the standard's facts of
its result and the conditions the source records after it.

Memory is a log of stores per side. A read whose relation to a store is not
known (a pointer of unknown target may or may not have pointed there) yields a
choice: the stored byte where the store covers it, the older contents
elsewhere. Where a program reads an object at a fixed address after storing
through a pointer it may hold (an allocator storing into a table reached through
a pointer kept in its own state, which C allows to point into that state), the
path is split instead, once per store and read: on one path the store missed
the bytes read, on the others it landed at each place it can land. Each path
then reads the bytes without a choice, and every input takes exactly one of
them.

Two reads of the same byte in one memory snapshot must agree. Comparing
every pair of unknown addresses up front can take quadratic space. After
the first 64 distinct byte reads in a snapshot, cverif defers further
comparisons until a candidate needs them. It evaluates the candidate with
one byte per address in each snapshot. If that fails and two reads at the
same address disagree, it adds the rule that those reads must agree
whenever their addresses coincide and tries again. A proof with fewer
rules still holds when the remaining rules are added. A candidate that
fails evaluation cannot establish a difference.

A proof never rests on sampled inputs or on running the code. A reported
counterexample is a concrete input on which the two sides evaluate differently;
for floating-point code the search for one also tries inputs near the solver's
candidate, and each is checked with exact arithmetic before it is reported.

## Certification

"UNSAT, therefore proved" normally rests on cverif's own
solver. With `--certify` the solver also writes a clausal proof: every clause
the encoding adds, and every clause it learns together with LRAT-style hints —
the earlier clauses which, once the learnt clause is assumed false, each become
unit in turn until one is falsified. Incremental use is covered: assumptions,
clauses added between calls and learnt clauses kept across calls. An UNSAT
answer names a derived clause made only of negated assumptions (or the empty
clause). The checker in `src/certify.rs` is a separate module of under 300
lines that shares nothing with the solver but the literal encoding: it accepts
input clauses as given, checks each derived clause by unit propagation along its
hints (identifiers are consecutive, so a hint always names an earlier clause),
and accepts the answer only if the named clause was checked and consists of
negated assumptions. `tests/certify_fuzz.rs` feeds it real and corrupted proofs
and checks everything it accepts against brute-force enumeration.

A proof can use only some of the assumptions supplied to the solver.
Before reusing it, cverif asks the checker to validate the final clause
against that smaller set and the negated goal. If the check succeeds,
the same goal follows on any path containing those assumptions. If it
fails, cverif keeps the original result only for the full set.

For a division by a byte read from a constant table, a path condition can
fix the index even when the original load has a symbolic address. In
certification mode cverif asks the solver to prove the load equal to the
proposed byte under the input equalities alone. Once the checker accepts
that answer, the normaliser can substitute the byte in the arithmetic
goal. All the original path conditions still apply. For example,
`mp_int_format_size` in MicroPython divides by a table entry that is 3
when the base is 10.

What certification does not cover: the bit-blasting of terms into clauses
(`src/bv.rs`: the circuits must mean what the terms mean), the normaliser's
rewrites (`src/term.rs`: most obligations are settled there without reaching the
solver), the C and Thumb semantics (`src/c`, `src/thumb`), and the reasoning that
turns individual obligations into a verdict (`src/verify.rs`). Nor does it cover
SAT answers: a counterexample is a claim of difference, not of equivalence, and is
reported with the concrete values of both sides.

## Arithmetic beyond the SAT solver

Some arithmetic that compilers produce is out of reach for a SAT solver. For
those the normaliser carries rewrite rules that are theorems checked on each
use — for example, division by a constant compiled into a multiplication by a
reciprocal is recognised and turned back into a division only when the exact
Granlund–Montgomery condition holds, and a constant divided by a value of either
sign (`INT_MIN / x`, which code without a signed divide computes as
`-(0x80000000 / x)` where it knows x positive) is the unsigned quotient of the
magnitudes, negated where the signs differ.

## How the source is read

Where C leaves the compiler a choice, or the compilers assume more than the
standard says, the source is read the way GCC and clang read it.

### Strict aliasing

clang moves a store past a load or another store when
the two go through incompatible types (a counter and a pointer; members of
unrelated structure types). By the letter of C that is not always allowed:
allocated storage takes the type of the last store, so storing a `float`
where an `int` was just read is defined, and the two may be the same
memory. GCC and clang do not track that; under `-fstrict-aliasing` (the
default from `-O2` and `-Os`) *accesses through incompatible types, one of
them a store, never overlap*. cverif reads the source the same way by
default, in two tiers:
1. The verifier uses the effective type rules in C11 6.5p6-7. Declared
   objects have their declared types. For allocated storage it considers
   the most recent store, with the exceptions for character accesses,
   unions and compatible types. An intervening compatible store through
   another pointer can replace an earlier store if the pointers coincide
   at run time. A load alone does not fix the type for later accesses.
2. The rest of the compilers' model (store after load, store after store,
   structures of unrelated types are distinct objects, and members of two
   structure types are told apart by the structure types even when the
   members themselves have the same type or a character type; a member
   `p->c` of a character type is changed by a store of another scalar type
   only where a member of that type (in a nested union, say) covers its
   bytes, so `uint32_t` stores through another pointer leave a `uint8_t`
   member as it was even when the structure has `uint32_t` members
   elsewhere; a load and a
   store of two members of *one* structure type that share no byte, one of
   them of a character type, are apart too, since two
   structures of a type coincide or do not overlap, which is why
   `g.b = p->v; g.c = p->v;` reads `p->v` once) is tried last, never
   on a path where the source provably accesses one object with both
   types. For a nested structure, a scalar load and store of the same
   non-character class can overlap only where their byte ranges intersect
   at a compatible member's offset. This allows an exact alias at any
   matching member while excluding pointers shifted one field into it.
   A whole structure assignment through a typed pointer can likewise
   replace a matching member without changing a sibling scalar field.
   A byte copy keeps its original, untyped semantics.
   An array, union or unknown offset along the path keeps the type-only
   check. These rules depend on GCC's interpretation of ISO C. In units GCC built
   with strict aliasing, as the unit's own producer (`DW_AT_producer`)
   records (`-O2`, `-O3`, `-Os`, `-Oz` or `-Ofast` as the last `-O`, or `-fstrict-aliasing`,
   with no later `-fno-strict-aliasing`), it is a fact of the build and is
   relied on (the result says `assuming strict-aliasing (GCC's rule: the
   units' options turn it on)`, and the "source read as" line names the
   units). Where the unit records no options, cverif reads its compilation
   database entry or, failing that, `--options`. Where these disagree with
   recorded options, cverif takes the records and lists the difference.
   Without a producer, `--compiler gcc-...` or a GCC driver in that unit's
   compilation database entry suffices. A sole GCC in the image can also
   establish the rule under a named assumption (see below). Elsewhere
   (clang, GCC at `-O1`, `-Og` or without `-O`, options not known, or a
   unit where an `optimize` attribute or `#pragma GCC optimize` gives a
   function options the records do not show; an identifier merely called
   `optimize` is not one, nor a pragma or an attribute whose operands only
   name the stack protector, `#pragma GCC optimize("no-stack-protector")` or
   `__attribute__((optimize("no-stack-protector")))`, which leaves
   the rest of the unit's options as they are, nor `#pragma GCC push_options`,
   `pop_options` or `reset_options`, which set no option and go back to
   the unit's own unless an `optimize` pragma set others: a unit that
   includes `<arm_acle.h>`, which has such a pair, keeps its rule), a
   function whose proof needed it is verified again with tier 1 only in
   that code, and is proved only if proved so; otherwise it is INCONCLUSIVE
   (`not_sure: proved where accesses through incompatible types never meet
   (the compilers' aliasing rule beyond ISO C's effective types), but where
   only ISO C's effective-type rules hold: ...`), never a difference: the
   binary is not shown wrong, only not shown right by ISO C.

A binary that exchanges accesses of the *same* type, of a character type,
or of members of one union differs in every mode. `--standard-aliasing`
keeps tier 1 only (a correct clang build may then be reported as different),
and `-fno-strict-aliasing`, for code built with that option, assumes nothing
about types.

Two pointer types are two types as well: an object of type `struct s *` is not
changed by a store through an lvalue of type `unsigned char *` (a
`uint8_t **` that is dereferenced), nor a pointer to `int` by a store to a
pointer to `float`, to `int *` or to another structure. The pointer types told
apart are those that are incompatible in C and that GCC gives two alias sets:
they differ in the number of pointers down to what is pointed to at last, or in
that last type (a scalar type, signedness left out, or a structure or union,
by its tag). The others may designate one object: a pointer to `void` at any
depth (GCC lets `void *` meet every pointer type), pointers whose pointed-to
types differ in qualifiers only, a pointer to an array and one to its elements,
pointers to two structures without a tag, to a structure that is incomplete,
to a function, to a GNU vector, and every pointer type in a program that
declares a type `may_alias` or has Rust code. cverif takes more to alias here
than GCC does in some cases (signed and unsigned variants, `char` and
`unsigned char`, two floating types of one size, pointers to functions), so a
binary in which GCC kept a `char *` across a store to an `unsigned char *`
is still reported as different.

An access through an lvalue of a type declared `may_alias` is taken to alias
an access of any type, as one through a character type is. The other accesses
keep the rules, in the same unit and in the others, and a function inlined
into another keeps the types of its accesses. A type is marked where the
compilers give the attribute to a type:

- A typedef marks the type it declares: for a pointer type the pointer, not
  what it points to, and for an array its elements.
- A structure or union defined with the attribute is marked. An access that
  goes through such a member of another structure counts too; a member beside
  it is an ordinary access.
- On an object, a member, a parameter or in a type name (a cast, `sizeof`, a
  compound literal), GCC gives the attribute to the declared type and clang
  ignores it. cverif follows GCC:
  `unsigned short __attribute__((may_alias)) *p` marks the pointer `p`, and
  `*p` stays an ordinary access. The mark shows in a pointer to the declared
  type (`typeof(x) *`, `&x`). After a `*` the attribute belongs to that
  pointer type, and at the start of a parenthesised declarator to what the
  declarator points to (`unsigned short (__attribute__((may_alias)) *p)`
  marks `*p`). On a function type it changes nothing.
- `typeof` of a value keeps the mark where its operand names a marked type
  (`typeof(+x)`, `typeof((T)y)`, `typeof(x = 1)`), as both compilers do.
- On a structure tag that is not being defined, GCC drops the attribute and
  clang marks a structure that is not defined yet: that structure is marked.

A member of a marked scalar or pointer type that is reached through its
structure (`s->m`) is read like a member of character type: both compilers
follow the structure's path there, so a store to it leaves an `unsigned`
object alone, but not an object of the member's own type. In a union such a
member still makes every access through the union alias any other.

GCC and clang differ on a typedef that gives the attribute to a structure or
union type: clang follows it, GCC ignores it with a warning (a typedef of an
array of structures is followed by both). cverif takes such an access to alias
any other, except between two accesses made in units GCC is known to have
built with strict aliasing, where GCC's reading holds.

In a few places cverif still takes more to alias than the compilers, and a
correct binary that relies on the difference is reported as different: an
object of a marked type accessed by its name, the elements of an array
declared with the attribute outside a typedef (GCC marks the array type, not
its elements), and a member whose type is a marked structure typedef.

Two forms still count for the whole program, so that no access is told apart
by its type: the attribute on an enumeration (both compilers follow it, and
cverif does not tell an enumeration from its integer type), and the attribute
written `[[gnu::may_alias]]` anywhere but in a typedef or the definition of a
structure or union.

An access to a GNU vector (`vector_size`) or to one of its lanes is special
too, and only that access: the rest of the program keeps the rules. clang
gives such an access no type, so it may alias any other. GCC gives a vector
the alias set of its lanes, so it may overlap an object of the lane type (of
either signedness, also as a member of a structure) and nothing else. cverif
takes clang's reading, except between two accesses made in units GCC is known
to have built with strict aliasing, where GCC's holds. A member beside a
vector in a structure is an ordinary access. A vector that is a member of a
union keeps clang's reading everywhere. A copy of a whole vector is a byte
copy, with no type.

An access through a member of a union (`u->i`, `s->u.i`, `u->s.a`, `u->a[i]`,
a member of an anonymous union) is special in the same way. GCC gives it the
alias set of the union, the outermost one on the path, so it may overlap an
object of the type of any member that union holds, at any depth, whatever
member the access names: in `u->i = 1; *f = 0; return u->i;` it reads `u->i`
again where the union has a `float` member. It keeps the value where the union
has no member of that type. A member of character type does not stand for
every type, nor does a bit-field for its type, but an array of `char`,
`signed char` or `unsigned char` written with those keywords does (GCC gives a
union that holds one the alias set of a character type; an array of a typedef
such as `uint8_t` does not count; GCC 14.3 and later only, see below). Between two structure types GCC still goes
by the structure types. clang gives an access through a union no type at all,
so it may alias any other, and follows no path to it: a member beside the
union in the same structure is not told apart from it. cverif takes clang's
reading, except between two accesses made in units GCC is known to have built
with strict aliasing, where GCC's holds. An access through a pointer to a
member (`long *q = &u->i; *q`) goes through no union, for both.

The same holds between such an access and a declared object. In
`g = 1; u->f = 0; return g;` GCC reads `g` again where the union has a member
of the type of `g`, and clang always. A declared union may be changed through
a pointer to the type of one of its members, and for clang through a pointer
of any type. Where the compilers let the access reach the object they do not
work out at which place, so cverif assumes none. What stays is what pointer
arithmetic gives: the bytes from the pointer to the end of the access lie in
one object, so `s->u.f` at offset 4 does not change a 4-byte object.

#### What a member access says

In C, a member access through a pointer (`p->m`) says nothing by itself of the
memory around it. GCC and clang tell two accesses apart by what each of the
two is, never by what else the program reads through the same pointer: GCC
compares the alias sets and the paths of the two references, clang the type
tags of the two instructions. So every type-based condition cverif assumes is
one between two accesses, one of them a store, and says that those two do not
overlap. A pointer to a member (`r = &q->b; *r = 0`) is an access of the
member's type with no structure: both compilers read `p->a` again after it
where `p` and `q` point to the same structure type, whatever else the program
read through `q`. Rust raw pointers and shared references can view
overlapping ranges at different addresses. A Rust assignment copies the
value of its right operand before it writes the destination. This includes
128-bit integers and fixed arrays, both represented internally as records.

An object the source accesses by name (a global, or a local whose address was
given away) has its declared type. Against an access through a structure that
a pointer points to:

- GCC takes the access not to touch an object smaller than the structure, nor
  an object whose type has nothing to do with the structure's: it reads `g`
  again in `g = 1; b->m = 0; return g;` for `long g` and a structure of one
  `long`, and keeps it where the structure has a second member, or no `long`.
  A whole structure assigned (`*b = *v`) may change an object of the type of
  any member it holds.
- clang goes by the types of the two accesses, whatever the sizes: it reads an
  `int` object again after a store to the first `int` member of a larger
  structure. It gives an element of an array of scalars (`p->a[i]`) the type of
  the element alone, with no path to it, and a bit-field, a whole structure and
  an access through a union no type at all, so those may change an object of
  that type, or of any type.
- Both keep the value where the member, with what lies before it in its
  structure, does not fit in the object: the bytes from the pointer to the end
  of the access lie in one object. That is pointer arithmetic, not a rule about
  types, and holds in every mode; it also covers a pointer the source formed
  from another by taking the address of a member.

Two members of one structure type, at places in it that do not overlap, are
apart: two structures of one type are one object or do not overlap. That holds
whatever leads to the two structures (`p->a` and `q->b`, `a[i].a` and
`a[j].b`, `g.v[i].a` and `r->b`): both compilers compare the places from the
structure type the two paths share. GCC also compares an element of an array
with a member beside the array (the element is anywhere in its array), unless
the structure holds an array of `char` (below). clang does not: it gives the
element no path, and reads `p->z` again after `q->a[1] = 0`, and after a store
to a bit-field of `*q`. Against a member of a declared structure itself (`g.a`
and `p->b`), that the two structures are one or apart is part of the
compilers' reading beyond ISO C (tier 2 above). None of this holds in code
built with `-fno-strict-aliasing`, where both compilers read `p->a` again
after `q->b = 0`.

Where both compilers keep two accesses apart cverif assumes it, whatever built
the code. Where GCC alone does, only between two accesses made in units GCC is
known to have built with strict aliasing. What clang alone assumes is never
taken: a clang build that relies on it (two members of a structure that holds
an array of `char`, through two pointers) is a `MISMATCH`.

For a local passed to another function, the call stack can establish
that GCC compiled both the declaration and a later scalar access with
strict aliasing. An unrelated file with no build record does not prevent
this check. In a struct containing bit-fields, an ordinary scalar
store can still change any matching field. For example, a store through
an `unsigned short *` can reach an `unsigned short` count, even when
GCC can keep an `unsigned` length in a register. This use of GCC's rule
excludes unions and types marked `may_alias`. If a bit-field could
match the store, the verifier keeps the possible overlap.

One thing no compiler assumes is kept, in C code that stores to no memory at
all (the function verified and everything it calls store to their own locals
only): two structures of one type that such code reads through two pointers
are taken to be one or apart. Nothing such code does tells a structure that
lies partly over another from two that are apart with the same contents, since
it reads the same values at the same addresses either way; only a binary that
compared the two pointers to find the overlap could differ there. Without it
the rounds of a loop that reads two such structures are not proved to keep
what was read from each.

Two things are not rules about types and stay as they were. A subscript stays
within its array where another member follows the array (C11 6.5.6p8; GCC
relies on it at every level, clang does not, and reads `p->n` again after
`p->a[i] = 0`): a binary that keeps `p->n` is proved in every mode. And an
access through a pointer to a structure is aligned for that structure, so a
member at offset 4 of a structure aligned to 4 bytes does not change byte 5
of an array of `char` at an aligned address.

GCC gives a structure that holds such an array of `char` the alias set of a
character type as well, from version 14.3 on (the rule C2Y adopts; GCC 15.1
and later, and the 14 branch since 22 March 2025). The structure types then
tell nothing apart: in units such a GCC is known to have built, a store to a
member of character type of such a structure may change an object of any
type, and a member of it and a member of an unrelated structure overlap
whenever their own types allow. The types of the two lvalues still count
(`long` against `int`). The places of two members of one such structure count
through one pointer only: through two pointers such a GCC reads `p->y` again
after `q->z = 0`, and so does cverif wherever the code is not known to be an
earlier GCC's.

GCC up to 14.2 reads such a structure or union as any other: it keeps an `int`
across a store to a `char` member of the structure, and `u->i` across
`*f = 0` where the union's other member is an array of `char`. A unit is read
the way its own GCC reads it, by the version in its debug records
(`DW_AT_producer`), the one `--compiler` names or the one assumed from the image.
Between two accesses made in units of both kinds the later reading is taken,
which assumes less. A snapshot
of the 14 branch after 14.2 (`14.2.1`) is told by the date its records give
after the version. Where there is none (`--compiler gcc-14.2.1`), neither
reading is known to be the build's: an access to such a structure or union is
read the earlier way, and a function whose proof needed that is verified again
under ISO C's rules alone, where a member of character type and an access
through a union may alias any other. It is proved only if proved both ways,
otherwise `INCONCLUSIVE` (`not_sure`), never a difference.

For a unit without `DW_AT_producer` or `--compiler`, a compiler driver such
as `arm-none-eabi-gcc` in its compilation database entry identifies the
family. The driver alone leaves version-specific rules undecided. Where the
image names a single GCC version (in `.comment` or other units' records)
and the driver agrees or is unknown, cverif assumes that version and names
the assumption. It still needs the unit's own build options to apply GCC's
strict aliasing. A clang driver blocks this inference. With no compiler
identified, or several in the image and no identified driver, cverif keeps
the accesses that either compiler allows to alias.

A unit that records (or is given with `--options` or its compilation
database entry) `-fno-strict-aliasing` gets no type-based assumption for its
own code, and takes none from the other units: GCC applies its type-based
reasoning to a pair of accesses only where it compiled both under the rule,
so two accesses made in units built with strict aliasing keep it whatever
the image's other units were built with. An access made while a function of a
unit built without the rule runs may meet an access of any type. That
includes the code of such a function inlined into a function of another unit
at link time (no compiler that inlines it knows its accesses to follow the
rule) and the code of a unit built with the rule that such a function has
inline (the function as a whole was compiled without it). Once such code has
run on a path, an object the source names later is not taken to be apart
from what a pointer read before by its type either, since the object, or the
pointer, may be that code's. Two accesses both made in code under the rule
keep it, whatever ran between them.

A function can be built without the rule in a unit that has it: GCC builds
one declared with `__attribute__((optimize("no-strict-aliasing")))`, or
declared where a `#pragma GCC optimize("no-strict-aliasing")` is in force (up
to the `pop_options` or `reset_options` that ends it, or an
`optimize("strict-aliasing")`), with that option, whatever the unit's.
Where GCC is known to have built the unit (its records, or `--compiler`),
the code of such a function is held to no type-based assumption in the same
way, and the other functions of the unit keep theirs; the `aliasing:` line
counts them (`none in the code of 1 function GCC built without it
(optimize("no-strict-aliasing"), by attribute or pragma)`). clang ignores
the attribute and the pragma, so in a unit whose compiler is not known to be
GCC whether the rule held is not known, as for a unit whose options are not
recorded (below). Likewise for the whole unit where an `optimize` pragma has
operands that do not tell whether it turns the rule off (no string, or an
option with `alias` in it that is neither `no-strict-aliasing` nor
`strict-aliasing`, with or without `-f`).

Rust has no effective-type rule. Where the Rust code of a program accesses
memory with no type of its own (a raw pointer dereferenced, bytes read as
another type, an `asm!` memory operand), every Rust unit of the program is
held to no type-based assumption, in the same way: the C units keep the rule
their own options give them, and a Rust body followed from a C function is
code that is not under the rule. The run's `aliasing:` line names the units
held to none (`in this run none in the code of 1 of 3 units built with
-fno-strict-aliasing ..., nor of 1 of 3 units in Rust ...`), and the "source
read as" line the units GCC's rule holds in; where every unit is held to
none, the line says `no type-based assumption`, as with cverif's own
`-fno-strict-aliasing`, which is for the whole run.
Where a unit's options are not recorded (clang without
`-grecord-command-line`; no `-g`) and the command line given to cverif
(`--options`, a compilation database) does not settle it (it names neither
`-fstrict-aliasing` nor `-fno-strict-aliasing`, and the unit is not one GCC
built at `-O2` or above, `-Os` or `-Oz`), whether it was built with strict aliasing is
not known: a function whose proof assumed something of the types of accesses
made in that unit's code is verified again with no type-based rule there, and
is proved only if proved both ways (otherwise INCONCLUSIVE, `not_sure`).
As for a unit built without the rule, that covers what is taken from types
on a path after that unit's code has run on it (a function of it followed
from a function of a unit whose options are known), not only while it runs.

### A pointer and what a constant offset reaches from it

```c
struct cmd { unsigned char type; const char *msg; const char *sub; };
struct cmd g;
const char *const *tab;

int f(const char *x) {
    const char *const *t = tab;
    const char *a = t[116];
    g.msg = x;
    return a == t[116];
}
```

GCC and clang compile `f` to `g.msg = x; return 1;`, with
`-fno-strict-aliasing` as well: this is no rule about types. `t[116]` is
`*(t + 116)` (C11 6.5.2.1p2), and `t + 116` is defined only where `t` and the
result point to elements of one array object or one past its last element; the
result is dereferenced only where it points to an element (6.5.6p8). So in
every execution the source defines, `t` points into the object `t[116]` is
read from, and since an object is a contiguous sequence of bytes (6.2.6.1p2),
the 468 bytes from `t` to the end of `t[116]` are all in it. `g` is an object
of 12 bytes that the program defines: it has storage of its own (6.2.4p1-2)
and is part of no other object, so those 468 bytes are not partly in `g`, and
they do not fit in it. `t[116]` is not `g.msg`.

What is assumed, as a condition for the source's defined behaviour like any
other: for an access through an lvalue whose address the source computes from
a pointer `p` by pointer arithmetic that moves it a constant number of bytes
`d` (`p[k]`, `*(p + k)`, `p->m`, `p[k].m[j]`, `((char *)p)[k]`, and what
several such steps add up to, as `(p + 100)[16]`), the bytes from `p` to the
end of the access where `d > 0`, and from the access up to `p` (with those of
the access) where `d < 0`, are all inside or all outside every object that
the path accesses by name and whose extent the source says. For `d < 0` the
pointer may be the one past the end of the object, so `p` itself is not
counted in. (`d` is read with a sign, as the compilers compile it and as the
condition that the object does not wrap around the address space reads it
already: a step of 2^31 bytes or more one way is a step the other way, and
nothing is taken of one of exactly 2^31.) For each condition, what makes its
negation undefined:

| assumed | undefined otherwise by |
|---|---|
| `p` and `p + k` point into one array object, or one past its end | 6.5.6p8 (the addition) |
| the access at `p + k` is inside that object | 6.5.6p8 (the pointer one past the end is not dereferenced), 6.5.3.2p4 |
| a member of `*p` is in the object `p` points to, at its offset | 6.5.2.3p4, 6.7.2.1p15 |
| the bytes between the two are in that object | 6.2.6.1p2 (an object is contiguous); the object does not wrap around the address space (see [Limits](limits.md), pointer arithmetic) |
| an object the program defines shares no byte with another object, and is part of none | 6.2.4p1-2, 6.5.9p6 (two pointers to different objects are equal only one past the end of one) |

Nothing is assumed of where `p` points. `p` may point anywhere into `g`, or
one past its end, or at an object that lies beside it: `t[1]` above may be
`g.msg` (for `t == (void *)&g`, the access being four bytes above `t` and
both in `g`), `t[-2]` may be (for `t` one past the end of `g`), and a binary
that folds either is a `MISMATCH`. A pointer that walks the bytes of an
object, or steps back from a member to its structure (`container_of`), stays
in the object and is not concerned. The rule needs `p` to be a pointer the
source's arithmetic starts from: a pointer made from an integer has no such
start and nothing is taken of it.

Only an object whose extent the source says is measured against: one the
program defines, not `const`, that is not weak (the link may replace it with
another), has none of the attributes `section`, `alias`, `weakref`, `used`,
`retain` and `externally_visible` and no assembly name, and is named by none
(objects put side by side in a section are walked as one, from the first),
was not split by the compiler, and whose type is complete and does not end in
an array of no stated length. A declaration alone (`extern struct cmd g;`, `extern T
a[];`) may name a place the linker script gives, or the first of several
objects, and tells nothing. A structure with a flexible array member that an
initializer fills is as long as the initializer makes it: its elements are
inside it when accessed by name (`g.d[1]`, proved against the initializer's
extent), and it is not measured against here.

For an ordinary bit-field access such as `p[116].high`, the access covers
the bytes containing the field, including any byte it shares with another
field. A structure assignment copies the whole value. Both the source
of `v = p[116]` and the destination of `p[116] = v` therefore use the size
of the structure. The pointer on each side belongs to that side even when
the compiler evaluates the destination first.

A step that is not a constant gives nothing (`t[i]`, also where the path has
`116 <= i`: neither compiler uses it), nor does one made in a Rust body. The
step is the one the lvalue itself makes: after `u = t + 115`, `u[1]` is
measured from `u`, four bytes, and may be `g.msg`. (The two steps could be
added only by the values of the pointers, and a pointer of the same value
made another way, from an integer, is under no such rule.) GCC can fold
across these two steps, leaving a `MISMATCH` where proof needs their sum.
At most 64 such starts are kept on a path, against at most 64
objects named. `tests/same_object.rs` has the access at each side of every
boundary, with the fold made by hand (`-DFOLD`) where no compiler makes it.

`&p[k]` alone is no access: it is `p + k`, neither the `&` nor the `*` being
evaluated (6.5.3.2p3), and may be the address one past the end of an array,
which is the address of whatever object follows it (6.5.9p6). Nothing above
is taken of it until it is dereferenced.

### Signed overflow and `-fwrapv`

Signed `+`, `-`, `*`, `/`, `%`, negation and `abs` that overflow are
undefined in C (C11 6.5p5): cverif assumes, as a condition for defined
behaviour, that they do not, and the binary is not compared on the paths
where they would. A unit built with `-fwrapv` (or `-fno-strict-overflow`,
refused below) defines them: they wrap around, two's complement (the most
negative value divided by -1 is itself, the remainder 0), and the binary must
give the wrapped value there too, so a binary that saturates or folds
`x + 1 > x` to 1 is a mismatch. Which applies is read from the unit's recorded
options (GCC's `-g`; clang's `-grecord-command-line`), a compilation database's
command line, or the command line given to cverif (`--options`, a fact about
the build as the records are: without `-fwrapv`, overflow is undefined). Where
none says, which the build did is not known: a function whose proof relied on overflow being undefined is verified again with overflow
wrapping (and with strict aliasing and contraction read the strict way too, see
[usage.md](usage.md#the-standard-and-the-predefined-macros-of-each-unit)), and
is proved only if proved both ways; otherwise it is INCONCLUSIVE (`not_sure:
proved where signed overflow is undefined, but where signed overflow wraps
around (-fwrapv): ...`), never a difference.

Options that change the meaning of the source in ways cverif does not model
refuse the unit: `-ftrapv` (overflow traps), `-fwrapv-pointer` and
`-fno-strict-overflow` (pointer arithmetic wraps around the address space:
cverif assumes that a pointer formed by adding to another lies above it and
is not null), and `-fno-delete-null-pointer-checks` (an object may lie at
address 0: cverif assumes that a pointer that is dereferenced is not null).
Where the options are not known, those defaults (GCC's and clang's) are taken.

### Plain `char`

Plain `char` is unsigned, as the ARM ABI says, unless the unit records (or is
given) `-fsigned-char`: then it is signed in conversions and comparisons, in
string literals and in character constants (`'\xff'` is -1; a multi-character
constant such as `'\xff\xff'` keeps its value, 65535, as GCC and clang give
it), in `#if` and in `CHAR_MIN`/`CHAR_MAX`. Where the options are not known,
the ABI's unsigned `char` is taken.

### Indeterminate values handed over

A byte of a local the source never wrote holds an indeterminate value (C11
6.7.9p10), and a byte has no trap representation, so any value is one the
source may produce, a different one at each read (WG14's answer to DR 451).
Where the source hands such a byte to the outside world unchanged (a member of
a structure copied whole that was never set, padding, a local passed before it
is written; in an argument, a result, or memory a callee or the caller can
read), the binary's byte there is not compared: compilers drop the store or
pass whatever a register holds. Every other byte of the same value is
compared (the zero upper bytes of a promoted `unsigned char`, the members
that were set). A value *computed* from such a byte (arithmetic on it, a
branch on it) is compared like any other; where it differs, the function is
reported as unsupported ("computed from the indeterminate contents of a
local") unless the local's place in the binary is known. This is decided on
the inputs of the difference found: where the value does not come from such a
byte for them (a variable index within an array that was written whole), the
difference is a mismatch.

Such a byte stays indeterminate until something stores to it, and a call that
does not write it is not something: a function of the library that writes
nothing (`strlen`, `memcmp`), or one that writes a range the byte is outside
of (`memcpy` into the first bytes of the local). So the bytes of a local array
after the string the function built in it are not compared at the call that
is given the array, whether the binary called `strlen` before it or computed
the length and made no call (GCC, of `b[0] = 'f'; b[1] = '0' + v % 10; b[2] =
0; n = strlen(b); use(b);`). After a call that may write the local, every byte
of it is what the callee left, on both sides.

### Locals whose block has ended

A local declared inside a block lives until control leaves the block (C11
6.2.4p6), and a pointer to it is indeterminate afterwards (6.2.4p2). When
control falls out of a statement that declares a local and takes its address,
the local stops being one a callee can reach: a callee it was handed to can no
longer use it, so a local declared later may share its storage in the binary
(GCC and clang reuse such slots). A new round of a loop body that declares it
starts with its contents indeterminate, but the local stays reachable by
callees from one round to the next, until control falls out of the loop
statement (the binary keeps the slot, which a callee handed it in an earlier
round may still hold, as `nlr_push` does). An explicit `goto` ends the
lifetimes of locals in the blocks it leaves. Locals of a block containing
both the jump and its label stay live. For `break` and `continue`, cverif
conservatively keeps the locals reachable until control falls out of the
statement again or the function returns.

Once such a local is dead, and likewise the locals of a function the source
calls once that call has returned, an access through a pointer of unknown
target does not touch the storage it had: nothing is there to point to. The
binary may still hold there what the callees it lent the local to wrote (one
place for the iterator of a function it expanded in a loop), and reads the
next element of a list from elsewhere, as the source does. The exception is a
local that lives now and that such a pointer may point into: the binary may
have given it the dead one's place, so an access inside it is followed as an
access to that local.

### Variables with a cleanup function (`__attribute__((cleanup(f)))`)

GNU C lets a variable of a block name a function that is called with the
variable's address when the variable goes out of scope. Firmware uses it to
zero a buffer of secrets or to give a lock back on every way out of a
function, without writing the call before each `return`. The attribute is
part of what the program does: a reading that dropped it would prove a binary
that never zeroes the buffer.

The front end reads the declaration and what follows it in its block as one
statement with a way out: the call `f(&var)` is placed wherever control leaves
that part of the block — where control falls off its end, and before each
`return`, `break`, `continue` and `goto` inside it whose target is outside.
The calls of several variables are nested, so the variable declared last is
cleaned first. A `return` computes its value first, then the calls run, then
the function returns the value computed: a cleanup function that changes the
variable returned does not change the result. The variable of the first
clause of a `for` statement is cleaned once, when the loop ends; a variable of
a loop's body at the end of each round; one of a statement expression when
the expression ends, after its value is taken. The placed call is an ordinary
call: it is compared with the binary's as any call the source writes, whether
the compiler kept it or expanded the function in place, and it has no
coverage point of its own.

This is what the GCC manual says and what GCC and clang were seen to do for
each of these forms. Where they were seen to differ, or where the model has no
answer, the function is `UNSUPPORTED` rather than read one way: a jump into
the scope past the declaration (GCC calls the function on a variable nothing
initialised, clang refuses the program), a `return` of a structure inside the
scope (GCC copies it out before the function runs, clang may make the variable
the function's result and return what the cleanup left), two `cleanup`
attributes on one variable (GCC calls one of the two). The other refused forms
are in [limits.md](limits.md).

### Callees that never return zero

A compiler that sees a callee may work out that it never returns zero and
drop the caller's test of the result: GCC and clang turn `while (n--)` after
`n = size_of(kind)` into a loop that runs once before testing `n` when
`size_of` raises an error instead of returning zero. When such a call is
compared as a call, the result is assumed nonzero where the callee's own
source shows it: every `return` gives a nonzero constant, or a local (scalar,
whose address is never taken) that a nonzero constant was assigned to or that
a branch found nonzero on every way to the `return`, a call to a function that
does not return ending a way: one the source declares `noreturn`, or one the
program does not define whose call is read as the C library's `abort`, `exit`
and the like (a name an object file leaves to the link is a call of a function
of which nothing is known, which returns). A function the program defines
under one of those names returns where its body does. Nothing
is assumed of a callee the linker may
replace, of one that calls `setjmp` or another function that returns twice,
or of a library function taken for its standard meaning. Like every call
compared as a call, the caller's proof then rests on the callee being its
source (`modulo` in the report).

The same goes for a callee that returns one of a few values: GCC turns
`if (r >= 0) return r;` after `r = readline_process_char(c)` into `r != -1`,
the callee returning -1, 0 or one of 1 to 5, and `if (ret & 0x100) return
ret;` into `return 0x100` where the callee gives `ret` no other value with
that bit. The result of such a call is assumed to be among the values the
callee's source can return: every `return` gives a constant, or a local
(integer, whose address is never taken) whose values on every way to the
`return` are known from the constants assigned to it, the locals copied into
it and the branches that compared it with a constant (`1 <= c && c <= 5`).
A call to a function that may return twice forgets what is known of every
local, so a value read after the second return is not assumed.

A compiler also sees which callees of the translation unit write no memory
(GCC's `pure` discovery) and keeps a value it loaded before such a call:
MicroPython's `scope_check_to_close_over` keeps `scope->parent` in a register
across its calls of `scope_find`, a search that only reads, where the source
reads it again. A call compared as a call, to a function defined in the
caller's unit whose own source writes no memory (it stores only to its own
locals, never through a pointer, reads nothing volatile, has no inline
assembly, and calls only functions of the same kind), leaves memory as it was
on both sides. A callee defined in another unit is not given this: its
compiler did not see it, and the binary may not rely on it. The exception is a
function of the program with the name of a C library function the compiler
knows writes nothing (`memcmp`, `strcmp`, `strlen`, ...): GCC treats it as its
built-in in every unit (MicroPython's `qstr_find_strn` keeps `pool->lengths`
across its calls of the program's own `memcmp`), and the same check of the
callee's source applies. A `memcmp` that counts its calls in a global keeps
nothing.

A compiler sees more of such a callee than that: through which of its pointer
parameters it stores (GCC's modref summaries). secp256k1's
`secp256k1_eckey_pubkey_parse` tests `pub[0]`, calls
`secp256k1_fe_set_b32_limit(&x, pub + 1)`, which stores only through its first
parameter, and reads `pub[0]` again: GCC reads the byte once (#266). A call
compared as a call, to a function defined in the caller's unit whose own
source stores only through some of its pointer parameters and to its own
locals, where each of those parameters is given a pointer into a local of the
caller, leaves memory of the world and every other local as it was on both
sides; the locals it is given so are unknown after it, whole. Where a store
goes is read from how the pointer stored through is formed in the callee's
source: a pointer parameter, or a local pointer (not volatile, its address
never taken) with every value it is given, in whatever order; pointer
arithmetic on one (C11 6.5.6p8: the result points into the same array object
or just past it, anything else is undefined); the address of a member or an
element reached through one; a conversion to another pointer type; the address
of a local of the callee. Anything else may point anywhere: a pointer loaded
from memory, an integer made a pointer, the result of a call, the address of
an object with static storage. A callee that stores through one of those, or
to an object with static storage by name, that writes a volatile object,
has inline assembly, a variable-length array, `alloca`, a compound
literal or variable arguments, that calls through a pointer, or calls a
function whose source is not read in full, that the linker may replace, or
that callers may take for the C library's of its name (the program's own
`memcpy`), may write anything, as before; so does one that calls such a
callee. A callee that calls another one hands it pointers formed the same
way, and stores where that one does: the sets of parameters are the least
ones that fit every function at once, which covers recursion (by induction on
the depth of the calls an execution makes, every store is where the sets
say).

Only the stores that can reach the caller when the helper returns matter
here (#306). A direct call to a function declared `noreturn` ends that path
(C11 6.7.4p8). A helper can therefore check a condition and call an error
handler on failure while preserving the caller's memory on success. A
volatile read also leaves ordinary memory unchanged. For example, a caller
can keep a device pointer in a register across a helper that polls the
device. Each call still has to match, and the helper's own verification
checks each volatile access. A volatile read supplies a fresh value each
time.

Nothing new is assumed of the program. That a store through a pointer into an
object stays in that object is what the C standard says (an access outside it
is undefined), and is what already places a local apart from memory of the
world for the stores the caller makes itself. What the caller's proof rests
on is, as for every call compared as a call, the callee being its source
(`modulo` in the report): code that is the callee's source stores where the
source does, which is part of what the callee's own result says. A caller
proved beside a callee that is not is reported with that callee's verdict,
and is not counted among the functions that rest only on proved ones. A
binary that keeps a value across a call that may change it is still found:
where the callee's source stores through another parameter too, to an object
of the file or through a pointer it loads, or calls a function defined
elsewhere; where the callee is given a pointer that is not into a local of
the caller (one the caller was handed, which may point at the value); where a
pointer got after the local's address was handed out may point into the
local; and where the value is in the local the callee stores in
(`tests/callee_writes.rs`).

The pieces GCC splits a function into (`f.part.0` after partial inlining, which
leaves `f` as a test and a jump to the piece; `f.cold`) are code of the
function, not functions: the jumps back in a piece that `f` (or a function
that calls the piece) runs are loops of `f`, where induction looks for cut
points.

A caller that made `f`'s test itself and calls (or jumps to) `f.part.0` makes
the call of `f`, compared as a call, where the test at `f`'s entry leads to the
piece: that test is run on the caller's state at the call, and only `CBZ`,
`CBNZ`, `NOP` and unconditional branches may be on the way, which change no
register, flag or memory, so `f` entered with that state reaches the piece with
the very same state. Where the test does not lead there, the piece's code is
run as the caller's own (the path splits on it). The source side matches what
the binary has inline: a callee compared as a call whose body begins with a test
of its parameters (comparisons only) that returns at once is followed where that
test returns, and compared as a call elsewhere; both are what the source does.
This applies only in a caller whose code calls a piece of the callee and never
its entry, and never in the proof of `f` itself.

### Internal functions fitted to their callers

A `static` function whose
address is never taken can only be entered from the calls in its translation
unit, and clang compiles it for those: `flags & 2` becomes `flags >= 2` when
every caller passes 0 to 3, an argument the function ignores is not passed,
a result no caller uses is not computed. Such a function is verified for
the values its callers pass (constants, the length of an array
`sizeof a / sizeof a[0]` among them, also handed on through other such
functions), reported as `PROVED (for flags in 0..3: all callers)`; where the
values are too many to list but every call passes a constant or a value of a
narrower unsigned type (a `uint8_t` member, a `bool`), for the bound that
gives, `PROVED (for n < 256: all callers)`: GCC tests such a parameter with
`n != 0` where the source says `n > 0`; where every call passes a value
other than zero (a nonzero constant, or a local the caller tested against zero on
every way to the call and has not assigned since), for nonzero values,
`PROVED (for level != 0: all callers)`: GCC then drops `level &&` from a loop's
first test; where every call passes a pointer that cannot be null in C (the
address of an object, a string literal or an array object, or of a member at a
nonzero offset into what a pointer points to, `&msg->field` or the array
`msg->buf`, since `msg->field` with `msg` null is undefined; not the address
of a weak symbol, which is null where the link leaves it undefined), for non-null
pointers, `PROVED (for value != 0 (an object's address): all callers)`: GCC then
drops the callee's `!value` test (a member at offset zero, `&p->first`, which is
`p` itself, does not count unless `p` is known to be nonzero); its
result is not compared when every call is an expression statement (the
binary's callers then get an unknown value where the result would be); and
when it still differs on its own it is verified again through its callers
with its code followed on both sides (`as called from ...`), also where it
is not proved within the budget after its calls, compared as calls, differed
in an argument only (clang drops the parameters every caller passes the same
constant to and passes the next argument in their place, so that compared
under the source's signature it passes the wrong register on). A parameter
the function never uses (but for discarding it, `(void)p;`) is not compared
where a call to it is compared as a call, and the function is verified for
any value of it; if it is passed on the stack after every parameter the
function uses, the function must leave that stack word alone, and the
caller's data there survives the call (clang does not pass such an argument). This is sound
because each caller is itself verified to pass what the source passes, and
nothing else can reach the function: the function's line therefore lists its
callers among what it rests on (`modulo c: MISMATCH` when a caller is not
proved). Nothing of the kind is done for a
function with external linkage, one whose address is taken, one that the
program's assembly names (a file-scope `asm` that branches to it enters it
with any arguments) or that an attribute gives another name (`alias`), or one that a
function the front end could not read names, by an identifier or by a word
of a string literal of its body, after preprocessing: such a body may call
it with anything, or hand its address out. A function no such body names
cannot be reached by one (it has internal linkage, and no pointer to it
exists), so a unit that includes a header with inline functions the front
end cannot read keeps the callers of its own internal functions; a caller
that calls an unread function is `UNSUPPORTED`, and the function fitted to
it then says `modulo` that caller.

When every call passes the address of a local, the verifier can also use the
weakest alignment guaranteed by all of those locals, up to eight bytes. The
caller must place its local at the required alignment. A pointer parameter's
type alone gives no such guarantee for an inlined `memcpy`.

### External functions compiled for their callers

A link-time optimised link (`-flto`) treats a function with external linkage
that only the objects of the link refer to as it does a `static`: GCC compiles
it for the arguments its callers pass (the null test of a pointer goes where
every caller passes the address of an object, the test of a length where every
caller passes `sizeof` of a buffer) and keeps its name and its global symbol.
cverif verifies a function with external linkage for every argument, which is
what its linkage calls for: whatever is in the image may call it, and that
nothing else does is not established (branches and address words can be looked
for in a final image, an address computed from another one or in code without
source cannot be ruled out). So such a function is a `MISMATCH`, on an input no
caller passes, and stays one: in the counts, the verdict and the exit status.

What the sources do establish is added to it. A function with external linkage
that differs is verified once more for the argument values that the calls of it
in the C sources pass, worked out as for a `static` (see above) over every unit:
constants, non-null addresses, bounds, the alignment of locals. Where that is a
proof, the line says where the difference lies:

```
MISMATCH     copy       38 bytes     2 paths     111 ms  return value: source gives 0xffffffff, binary gives 0x0 for r0=0x0 r1=0x1 r2=0x40000000 r3=0x0  (the difference lies outside the arguments of every call of it in the C sources read (proved for dst != 0 (an object's address), dst_len in {16, 32}); whether anything else calls it is not known)
```

(In the JSON, `"source_calls"`, see [output.md](output.md#what-the-output-means).)
The proof is one under a condition, held to what every proof is held to: what
it rests on is named with it (`, modulo g: MISMATCH` for a callee compared as a
call that is not proved, `, assuming ...`), and the result of the function is
compared, as is every argument. It says nothing of calls that are not in the
sources that were read: code without source, a source that was skipped, a call
the compiler makes on its own, an assembly file that builds the function's name
with a macro.

The values are known only where the sources reach the function by direct calls
that were read and in no other way. Nothing is added where the sources take its
address (an expression, the initial value of an object), an attribute says it is
entered from elsewhere (`used`, `interrupt`...) or gives it another name
(`alias`, an asm label), it is weak or a `#pragma weak` names it, assembly
names it (an `asm` statement or definition, or an assembly file given as a
source), a function the front end could not read names it (in any unit),
another function of the program has its name (an inline definition in another unit, which a call there may use or
not; the compiler's built-in of that name; a `static`), or a call is made through
another type than the function is defined with (a conversion, or a declaration
of another unit that does not agree with the definition); nor for a variadic
function, a function with the name of a routine the compiler calls on its own
(`memcpy`, `__aeabi_uidiv`: the sources do not show those calls), a clone, a
Rust function, or where no call says anything of an argument. A caller's own
parameter passed on counts only where the caller is a `static` fitted to its
callers; of a caller with external linkage it is any value. In a program whose
source has several readings (a feature query only the compiler can answer), and
for a proof that was read by whether the program is hosted where nothing says,
nothing is added either.

### Library functions a hosted compiler computes itself

Without
`-ffreestanding` the compiler knows what some C library functions return and
emits code for it, or calls another function: `isdigit`, `isascii` and
`toascii` become a comparison or a mask, `ffs` a bit count, `memcmp` of one
byte the difference of the two bytes, `strchr` in a string constant with a
known character its result, and `strchr(s, c)` for a string constant `s`
becomes `memchr(s, c, strlen(s) + 1)`, `strcmp(s, "")` the first byte of `s`
(negated for `strcmp("", s)`), and `strncmp(s, "name", n)` with `n` beyond the
literal's terminator a call of `strcmp`. The source is read with the same
meaning, for a hosted program only and only where the program does not define
the function itself; a binary that calls the function is compared with that
value, and the result then says what it rests on (`the library's isdigit`
among the assumptions; the magnitude of a comparison's result being the
library's to choose, `the library's strcmp with an empty string returns the
first byte of the other ...` and `the library's strncmp with a bound beyond the
end of a string literal returns what strcmp returns`). An expansion that
computes something else (`x - '0' < 9`, the wrong byte, a `memchr` over less
than the whole string, `strcmp` for a `strncmp` whose bound may stop the
comparison) is a `MISMATCH`.

`strlen`, `strcmp` and `memcmp` on string literals are computed by the source
itself (a comparison's result as a value of the right sign named after the two
strings). A binary that makes such a call where the source computed it, the
compiler having left out of line the callee a literal is passed down to,
gets the same value for the same strings, wherever the call comes: before the
source's next call, of another function (`strncmp`) or of the same one on other
strings. The call writes nothing and its result depends on the strings alone,
so it is taken for that computation; a binary that passes another literal gets
another value and is a `MISMATCH` where the value matters. This is the
library's function too: in a freestanding program an ordinary `strlen("abc")`
is a call of whatever function has that name, and code that returns 3 without
calling it is not proved (`INCONCLUSIVE`: `the binary may rely on what the C
library promises of strlen, which a freestanding program's call is not
given`). A call written `__builtin_strlen("abc")` is the library's function in
any program (see [Explicit
built-ins](#explicit-built-ins-__builtin_memcpy-and-the-like)).

`memcpy`, `memmove` and `memset` return their destination (C11 7.24.2.1,
7.24.2.2, 7.24.6.1), and a compiler reads through the value the call returned
where the source reads the destination. A freestanding program gets the same
meaning for these three where it does not define them: GCC and clang require
them of a freestanding environment too and rely on what they return there
(GCC at `-Os -ffreestanding` does). The result then names it: `the library's
memcpy returns its destination (freestanding)`.

`abs`, `labs`, `llabs` and `imaxabs` (that the program does not define) are the
absolute value, hosted or freestanding: a hosted program's compiler computes it,
a freestanding one (`-ffreestanding`, `-fno-builtin`) calls the library. The
binary's call is that value of its argument. With the routine's code in the
image, the result rests on it, verified against its contract like the other
[library routines](#library-routines-without-source); without it, a
freestanding program's result names the assumption (`the library's abs returns
the absolute value (freestanding)`). A call of another function, or of the
absolute value of something else, is a `MISMATCH`.

`memset`, `memchr`, `strchr` and `strrchr` (and `memset_s`, `__aeabi_memset`)
convert their `int` character argument to a byte before they use it (C11
7.24.6.1, 7.24.5.1, 7.24.5.2, 7.24.5.5), so in a hosted program that does not
define them only that byte of the argument is compared at the call: clang
passes `memset` `(unsigned char)c`, and both compilers pass `memset(p, 0x100,
n)` as a fill of zero. A binary that passes another byte is a `MISMATCH`. A
freestanding program's calls, and a function of one of these names the program
defines (other than its own `memset`, which a hosted program's compiler treats
as the library's), are compared on the whole argument.

### Pure library functions called again

A hosted program's compiler knows that `strlen`, `strcmp`, `strncmp`,
`memcmp`, `strchr`, `strrchr`, `memchr`, `strstr`, `strspn`, `strcspn`,
`strpbrk`, `strnlen` and the `<ctype.h>` functions only compute a value from
their arguments and the memory they read: where the source calls one twice
with the same arguments and nothing it reads can have changed in between
(`n = strlen(w); if (n <= 8) memcpy(b, w, strlen(w));`), the binary makes one
call. The source is read the same way: the second call is given the value of
the first when its arguments are the same values, nothing has been stored
since to world memory or to a local the call can reach (one an argument
points into, or one handed to outside code), and every call since is such a
call too. A binary that calls again anyway is given the first value on the
same terms (nothing stored since to world memory or to the part of its frame
an argument points into or that it handed out; a register spilled between the
calls does not count), as often as it calls again: GCC turns
`nem_mosaicCompare`'s recursion on swapped arguments into a loop that calls
`strlen` again on both. This holds also where the source's next call is to the
same function with other arguments: GCC calls `strlen(p->pin)` again at the
head of a loop where the source, having reused the value, calls
`strlen(matrix)` next (KeepKey's `pin_request`). A binary that computes such a
value once before a loop whose source calls it at every round (the loop does
not change the string: `for (i = 0; i < strlen(p->pin); i++)` in KeepKey's
`check_pin_input`) is followed as well, by a fact of the loop's relation (see
[Loops and recursion](#loops-and-recursion)): a register holds the value the
call would have in the source's state. The first call is compared as a call
as always; the result then says `the library's strlen: the same length for
the same unchanged string` among what it rests on. A function the program defines itself, compared as a
call, is read the same way where its source writes nothing (no store but to its
own locals, no volatile access, no call but of such functions: its result is a
function of its arguments and the memory it reads) and it is defined in the
caller's translation unit, whose compiler sees that: GCC calls
`arg_looks_integer` twice where `mp_obj_str_format_helper` calls it three times.
Which function the binary's call is of is read from the code it reaches (the
address the image binds the call to), not from its name: a call of an unknown
function is not taken for a `static` function of that name in another unit,
and a call made through an alias is a call of the function whose code it is.
That rests on nothing but the callee's code standing for its source, as every
call compared as a call does. Nothing of the kind is done where a store or
another call lies between: a value reused there, or calls made in another order,
are differences. A string is an object, and GCC and clang create no object larger
than `PTRDIFF_MAX` bytes and compile on it (`(int)strlen(s) <= 8` becomes an
unsigned comparison): the length `strlen` returns is taken to be below that.

What the C standard says of these results is known to the compiler as well,
and it computes with it: `strlen(s) == 0` is zero exactly when `s[0]` is, so
GCC tests `s[0]` and makes no call; `memcmp(p, "abcd", 4) == 0` becomes a
comparison of one word; the length of a string in an array (a variable, or a
member of a structure that another member follows) is less than the array's
size, and `strnlen(s, n)` at most `n` (POSIX), so a test that cannot fail
disappears. The source's call keeps these facts with its result: zero exactly
when the first byte is null (`strlen`; for `strnlen` also when `n` is zero),
zero exactly when the bytes compared are equal (`memcmp` of up to 32 bytes,
`strcmp` and `strncmp` with a string literal), and the bounds. A binary that
makes no call for such a function is accepted when everything it computes is
what the source computes for every result the facts allow: the call writes
nothing (as above), so its result is all it contributes. What the binary does
next may be another call, a return, or an instruction of an `asm` statement:
after `if (!strlen(name)) return false;` the `mrs primask` of a critical
section is compared with the source's, the call left out before it, and so are
the barriers of an atomic store. (A barrier is the one instruction the binary
may also have where the source asks for none. It is taken for the source's
next one, past such a call, only where the code of the function cannot go on
from it to make the call; elsewhere it is passed over, the call and the
source's barrier still to come.) A binary that uses the result in any other
way (`s[0] != 0` for `strlen(s) > 1`, three bytes compared for four, a test of
another byte) is a `MISMATCH`; a trailing array member is not bounded, as
compilers allow it to be used as a flexible one.

Of a string the function builds itself the compiler knows more, from the
stores before the call: GCC returns 2 for `p[0] = 'f'; p[1] = '0' + v % 10;
p[2] = 0; return strlen(p);` and makes no call, and answers `strlen(p) < 2`
after two stores of bytes that are not null (where it needs the length as
well, it keeps the call and drops the test). The definition says as much (the
length is the number of characters before the first null one), and the
source's call keeps it with its result: greater than `i` exactly when the
first `i + 1` bytes are not null, for each byte that follows bytes the path
shows not to be null, by its value (a constant, a copied string) or by what
the path leaves possible for it (`'0' + v % 10`). A byte the function did not
store ends these facts, so a string nothing is known of has the first byte's
alone. They say what the result is and no more: a length one off, a length
returned where a byte may be null or is stored on one path only, or where no
terminator is stored, is a `MISMATCH`. Like the others they are those of the
library's function: in a freestanding program `strlen` is a function like
another, and code that returns a length where the source calls one whose
source is not given is not proved. Code that keeps the call and leaves out a
test of its result rests on the routine it calls: it is proved where that
routine's code is in the input and is proved to be `strlen`
([Library routines without source](#library-routines-without-source)).
`strnlen(p, n)` is the least of that length and `n`, and its call keeps the
same with the bound: greater than `i` exactly when `i` is below `n` and the
first `i + 1` bytes are not null. GCC returns 2 for `strnlen(p, 2)` after
three stores of bytes that are not null, and the least of `n` and 2 for
`strnlen(p, n)` after `p[0] = 'f'; p[1] = 'g'; p[2] = 0;`.

The length taken again after the function appended to the string is the first
length plus what was appended: GCC returns `n + 1` for `n = strlen(p); p[n] =
'x'; p[n + 1] = 0; return strlen(p);` and makes one call. The `n` bytes the
first call counted were not null when it returned, so where nothing has stored
to them since, the second call's result is at least `n`, is `n` exactly when
the byte at `p + n` is null, and beyond `n` is the length of the string at
`p + n`, with the facts above for the bytes stored there. Nothing has stored
to them where every store since the first call is at `p + n` or above it by
the form of its address (`p[n]`, `e[1]` for `e = p + n`, a literal copied to
`p + n` by `memcpy` or `strcpy`), no function that may write memory was called
in between, nothing was stored through a volatile lvalue, and a local the
string may be in (one a callee was given) was stored to by those stores alone.
Anything else leaves the second call with what the bytes say by themselves: a
store through another pointer or below the end, a call in between, a store to
such a local by its name, a first length taken of another string. Code that
returns `n + 1` there without calling is a `MISMATCH`, as is a length one off
or one more on the path that appended nothing. A string in a local array is
followed the same way where every store to the array since the first call is
one of those at its end (the first call may be the reading of `strcat` of a
literal, described further down).

The searches `strchr`, `strrchr` and `memchr` return a null pointer or a
pointer to the character they found, in what they searched. The source's call
has the two outcomes on two paths: null, or the pointer passed plus an unknown
offset, the byte there the character searched for (below `n` for `memchr`,
within the array searched where that is known), and the binary's call returns
the pointer the binary passed plus the same offset. A store through the result
into a local is then a store into that local: GCC keeps a byte it loaded from
elsewhere in a register across such a store. A search for the terminator,
`strchr(s, 0)` or `strrchr(s, '\0')`, finds it: GCC and clang compute it as
`s + strlen(s)`, which is accepted where the source's character is zero. As for
every meaning of the library, the result rests on the image's code of the
routine being verified as the library's. Not in a constant-time check, where
the call keeps one unknown value, on which the binary's branch is made.

Two such calls made with nothing stored in between, over the same memory, may
be made in either order: GCC at `-O2` computes `strlen(b->namespace)` before
`strlen(a->namespace)` in `nem_mosaicCompare`. Where the binary calls such a
function with the arguments of a later one of these calls rather than the next,
it is matched with that later call (its arguments and the memory it sees
compared as for any call), and the calls it passed over wait for the binary's
next calls. Not across a store the source makes between them, a call that
reaches a local, or anything else the path records in between; a binary that
takes one result for the other is a `MISMATCH`.

The binary may leave out the first of two calls with the same arguments
between which the source stores into memory: clang tests `s[0] != 0` where the
first round of `for (i = 0; i < strlen(s); i++)` calls `strlen(s)`, and makes
its first call at the end of that round, after the round's stores. The binary's
call is then compared with the source's second call (when the binary's memory
holds what the source stored between the two, and not provably what the first
call saw), and the first is left out as above: what the binary computes must be
what the source computes for every result its facts allow. Likewise a call
the binary makes again at the end of a round that stored nothing is the value
of its call before, not the source's next call, whose memory provably differs.

None of these functions writes memory either, and the compiler relies on that
too: a value it loaded before `strlen(url)` (the pointer `url` itself, read
from a global) is used after the call, where the source reads it again. A call
of one of them leaves world memory, and the locals it can reach, as they were
on both sides; the call is still compared as a call, and the result says `the
library's strlen writes no memory` among what it rests on. As above, a
function the program defines under one of these names is its own code, which
may write anything.

`memcpy`, `memmove`, `memset` and `strncpy` write their destination and
nothing else (`strncpy` exactly its `n` bytes, the copy and then nulls):
where the destination is a local of the function, world memory keeps its
contents across a call to one of them (the local becomes the same unknown
bytes on both sides, like any local a call is given), so a value the binary
loaded from it before the call may be used after it. Only the bytes the call
can write become unknown: a call whose range does not lie inside the local has
undefined behaviour (C11 7.24.1), so the bytes before the destination, the
bytes from the greatest end the path allows (`if (len < 64) memcpy(ctx->buffer,
data, len)` leaves what follows `buffer` alone), and the other locals the
callee could reach keep their values on both sides, byte by byte (OneKey's
`se_verifyPin` keeps `pin_buf[0]` across `memcpy(pin_buf + 1, pin, len)`).
trezor-crypto's `sha256_Raw` keeps the bit count it knows across the `memcpy`
of the left-over bytes into the buffer that follows it.

`strcpy`, `strcat`, `strncat`, `sprintf` and `snprintf` into a local write in
that local only, from the destination on (a write past its end has undefined
behaviour), so world memory keeps its contents across them as well, and the
bytes of the local below the destination and the other locals the call can
reach keep theirs (KeepKey's `dsConfirm` keeps a global it loaded before
`strncat` into a local). For `sprintf` and `snprintf` only with a string
literal for a format whose conversions are `d i u o x X c s p %` (no `%n`,
which stores through its argument, no wide characters or floating point), and
the result says `the library's sprintf and snprintf with a format without %n,
wide or floating-point conversions write nothing but their destination, errno
included`: C lets a library function set `errno`, and a C library's
`snprintf` does when it fails.

The bytes inside the range of such a call into a local are not compared at the
call: `memset` reads nothing, and a `memcpy` or `strncpy` whose source overlaps
its destination has undefined behaviour, so the callee overwrites them unread.
GCC drops a store to them (`b[4] = 0` before `strncpy(b + 4, s, 8)`); for a
constant offset and length only, and not for `memmove`, which may read them. A
byte next to the range is compared as before.

Where the destination is in memory of the world, what the function stored
there before the call keeps its value after it byte by byte, but for the bytes
the range `[dst, dst + n)` covers, which become memory after the call; the
test is made for every value of `dst` and `n`, not assumed. Pointer arithmetic
stays within an object that does not wrap around the end of the address space,
so `p + 3` and `&p->data` lie above `p`: a header stored before its payload is
copied after it (`u->len = 3 + n; memcpy(u->url, s, n)`, KeepKey's
`webusb_control_vendor_request`) keeps its bytes, which the compiler holds in a
register. A copy that may reach the stored byte (from it, below it, through
another pointer) leaves it unknown, and a binary that keeps it is a
`MISMATCH`. What the function loaded from world memory since the last call
keeps its value the same way (clang loads `info.count` once and keeps it across
`strncpy(info.items[info.count].version, s, 32)`).

String copies, concatenations and formatting calls into memory of the world
keep what lies outside the range they write in as well: `strncpy` and
`snprintf(d, n, ...)` write in `[d, d + n)`; `strcpy`, `strcat`, `strncat` and
`sprintf` from the destination to the end of the global it is formed from by
members, subscripts and pointer arithmetic (a write past it is undefined, and
the destination lying in it is a condition for defined behaviour), so the
members before the destination and the other objects keep their values. For
these four, a destination of unknown origin (a pointer loaded from memory or passed in) may
point anywhere, and the call may change any memory, as before; so may a format
that is not a literal or has `%n`.

The ranges `memcpy` and `memmove` read and the ranges all four write lie in the
object their pointer points into where that is a local of known size, as a
condition for defined behaviour (C11 7.24.1p1, 6.5.6p8), like any other access
through pointer arithmetic: `memcpy(out, raw + k, 20)` with `raw` an array of 65
bytes is compared only where `k + 20 <= 65`, whether the copy is a call or made
inline (KeepKey's `address_to_script_pubkey`, where `k` is a callee's result).

A string literal copied, or formatted alone, is the memory effect it is in a
hosted program, as a `memcpy` of a known length is: `strcpy(d, "abc")`,
`sprintf(d, "%s", "abc")` and `snprintf(d, n, "abc")` with a constant `n` write
the characters and a null character (`snprintf` the first `n - 1` and the null
character, nothing for `n` zero) and return `d` or the length. Compilers copy
the bytes inline, call `memcpy` or `strcpy` (OneKey's `snprintf(dot_start + 6,
5, "%s", " CFX")`), or call the function itself: a binary call of `strcpy`,
`sprintf` or `snprintf` on string constants in read-only memory is given the
same effect. With a string that is not a literal, `sprintf(d, "%s", s)` is a
call, which GCC makes as `strcpy(d, s)` (and `snprintf(d, n, "%s", s)` where it
knows the string fits): that call is compared as the source's, under `the
library's sprintf and snprintf with a format of "%s" alone, or without
conversions, write what strcpy writes when the string fits`. A format that is
not `"%s"` alone, a bound the string may not fit, or another length copied is a
`MISMATCH`.

`strcat(d, s)` to a string the function stored itself is `strcpy` to the end
of that string, and GCC calls it so: `strcpy(p, "ab"); strcat(p, s);` is the
stores of `'a'` and `'b'` and `strcpy(p + 2, s)`. Where the path shows how long
the string at `d` is when the source makes the call (`k` bytes that are not
null, constants or a value that cannot be null such as `'0' + v % 10`, then a
null constant), `strcat` writes what `strcpy(d + k, s)` writes (C11 7.24.3.1,
7.24.2.3), and a binary call of `strcpy` is compared as the source's call: its
destination with `d + k`, its string with `s`, and the memory the callee is
given, the `k` characters included. One byte is left out, the terminator at
`d + k`: `strcpy` overwrites it without reading it (the string copied cannot
contain it, copying between overlapping objects being undefined for both
functions), so the binary need not have stored it, and GCC's does not. The
routine called must be the library's `strcpy` (its code proved against the
contract, see [Library routines without source](#library-routines-without-source)),
and the binary gets back its own destination, not the source's `d`: a binary
that returns what `strcpy` returned where the source returns what `strcat`
returned is a `MISMATCH`. Where the source does not know the string (nothing
stored, a byte that may be null, a store through another pointer or a call
since, a string stored on one path only), a call of `strcpy` for `strcat` is a
`MISMATCH`, as is a destination one byte off.

`strcat(d, "xy")` to a string whose length the path does not show is a reading
and three stores, and the compilers make it so: GCC at `-O1`, `-O2` and `-O3`
and clang at every level call `strlen(d)` and store `'x'`, `'y'` and a null
character at `d` plus what it returned (a `memcpy` to there for a long literal;
GCC at `-Os` calls `strcat`). The source's call is read the same way in a hosted
program: an event that stands for what `strcat` reads of its destination, the
string at `d` up to its terminator, which writes nothing and names the length
`n` of that string with a value of its own, and then the stores of the
literal's characters and a null character from `d + n` on (C11 7.24.3.1), which
are compared as any stores are. `n` is what `strlen(d)` would return there: it
has the facts of such a call (the section above), the byte at `d + n` is null,
it is the value of an earlier `strlen(d)` where nothing was stored since, and a
later `strlen(d)` is `n` plus the literal's length by the rule for a string the
function appended to (GCC makes one call for `strcat(p, "xy"); return
strlen(p);` and returns its value plus two, and one for two literals appended
in a row). A binary call of `strlen` is matched with that event, its argument
compared with `d` and its value taken for `n`; a binary call of `strcat` is the
event followed by the stores, the string it is passed read from read-only
memory of the image, where it must be the literal; a binary that makes neither
(it knows the length from an earlier call, or the literal is empty and nothing
is appended) must store the characters where the source does for every length
those facts allow. Either call rests on the routine's code in the image being
the library's, like any call given the library's meaning. Characters stored one
byte off, a terminator left out, another character, a length returned one off,
a length taken before a store or a call that may change the string, and a call
of `strlen` where the string appended is no literal are each a `MISMATCH`. A
string in a local array is followed the same way, the stores to the array
since the length was taken counted in the array's own record: GCC returns the
value of its one call plus two for `strcpy(b, s); strcat(b, "xy"); return
strlen(b);`.

### Output calls the compiler replaces

GCC and clang replace a call of `printf`, `fprintf`, `fputs` or `puts` whose
value is not used by a call of a simpler function that writes the same
characters (GCC at every level, clang from `-O1`):

| Source | Binary |
|---|---|
| `printf("text\n")`, `printf("%s\n", "text")`, `printf("%s", "text\n")` | `puts("text")` |
| `printf("%s\n", s)` | `puts(s)` |
| `printf("x")`, `printf("%s", "x")`, `printf("\n")` | `putchar('x')`, `putchar('\n')` |
| `printf("%c", c)` | `putchar(c)` |
| `fprintf(f, "text")`, `fprintf(f, "%s", "text")`, `fputs("text", f)` | `fwrite("text", 1, 4, f)` (GCC), `fwrite("text", 4, 1, f)` (clang), `fputs("text", f)` (GCC at `-Os`) |
| `fprintf(f, "x")`, `fputs("x", f)` | `fputc('x', f)` |
| `fprintf(f, "%s", s)`, `fprintf(f, "%c", c)` | `fputs(s, f)`, `fputc(c, f)` |
| `vprintf("text\n", ap)` (GCC) | `puts("text")` |
| `printf("%%")`, `puts("")` (clang) | `putchar('%')`, `putchar('\n')` |

The binary's call is the source's where it writes the same characters to the
same stream, by what the C standard says each function writes (C11 7.21.6.1,
7.21.7, 7.21.8.2): the format is a string literal (or a `const` array of
constants) of one of these forms, with the arguments it takes and no other.
Where the characters are known, the pointer the binary passes must be one
constant address at which the image holds exactly those characters in
read-only bytes of the program: for `puts`, the source's without the new-line
they end with, followed by a null character; for `fwrite`, as many as its two
lengths multiply to. The character given to `putchar` or `fputc` must be the
one written. A string or character that is not a constant, and the stream,
are compared as the arguments of any call. The functions return different
values, so the binary's call is given none: a source that uses the value of
its `printf` is matched only by a call of `printf` (which is what the
compilers make of it). Another string, a missing or an extra new-line, another
count or another stream is a `MISMATCH`, with the reason after the call
(`binary calls puts where the source is calling printf (of another string
than the source's without its new-line)`).

Neither function has a meaning taken from its code here: the result names what
it rests on, `printf, puts, putchar, fprintf, fputs, fputc and fwrite are the C
library's (a hosted build)`. That is a fact of the build. A hosted program's
functions of these names are the library's (C11 7.1.3), and only a compiler
for which the function is a built-in makes the call:

- where the options of the unit the call is made in are known (recorded with
  `-g`, or given with `--options` or a compilation database) and do not turn
  the built-in off, or cverif is told `-fhosted`, the call is taken;
- under `-ffreestanding`, `-fno-builtin` or `-fno-builtin-printf` (for the
  function the source calls) no compiler makes it, and a binary that calls
  `puts` there is a `MISMATCH` (`printf is not the compiler's built-in
  function here`);
- where the options are not known, the function is verified both ways and is
  INCONCLUSIVE (`not_sure`): proved for a hosted build, a difference for a
  freestanding one. `-fhosted`, `-ffreestanding` or `--options` says which.

A function of that name with internal linkage, or declared with another type
than the library's, is not the library's and its calls are compared as
written. Calls inlined from another unit take the options of every unit on
the way.

A call that writes nothing is deleted: `printf("")`, `printf("%s", "")`,
`fprintf(f, "")`, `fprintf(f, "%s", "")`, `fputs("", f)` and `vprintf("", ap)`,
where the value of the call is not used (GCC at every level, `-O0` included;
clang from `-O1`, but not `vprintf`, and at `-Os` and `-Oz` not `fputs`, which
it also calls for the `fprintf` with `"%s"`). The arguments are still
evaluated: `fprintf(next(), "")` calls `next`. Such a call of the source, with
string literals (or `const` arrays of constants), is one the binary may leave
out, and one that changes no memory whether the binary makes it or not: the
library's function writes the characters of its format, here none. It rests on
the same named assumption, under the same rule for the build: taken where the
options leave the built-in on, a call the binary must make under
`-ffreestanding`, `-fno-builtin` or `-fno-builtin-printf` (`binary returns
without calling printf`), and INCONCLUSIVE where the options are not known and
the binary has no such call. The value of a call the binary does not make is
known to nobody: a source that uses it is matched only by a binary that makes
the call (clang's 0 for `return printf("")` is reported as a difference).

`vprintf` with a format without conversions takes no argument from its list
(C11 7.21.6.1), so where the binary calls `puts` or `putchar` for it, the local
the list points into (the saved arguments of a variadic function, after
`va_start`) is not handed to the binary's callee and need not have a place in
its frame. That holds only while nothing else leads to that local: one that an
earlier call was given, or that a pointer stored in memory reaches, is compared
as for any call.

### String literals

A string literal of the source is located in the image: where an initialised
pointer of the binary's data points; or else where the code of the functions
that use it forms its address, if that singles out one copy of its bytes; or
else by its bytes, outside the named objects. Equal literals may be one object
or several (C11 6.4.5p7) and the linker merges them, so a pointer to a literal
that the source hands over (an argument, a result, a byte of memory a callee
reads, a register an `svc` hands to its handler) matches any read-only copy of
the literal's bytes, terminator included, that may be the program's. Bytes the
image records as coming from a file that gives it no function and no object
(with a link map, `--symbols`: another program's image linked in as one blob,
as Trezor's application takes in its kernel) are no object of the program: no
copy is taken there, and a binary that hands over a pointer there is a
`MISMATCH`. Without a record of the files, the image does not say where such a
blob is, and its bytes are read-only bytes like any other. A copy is not taken inside
another literal's unless the two end together (one is the other's tail, as
the linker merges strings): `"\x09\x5e\xa7\xb3"` found at the start of a longer
literal with an embedded null (KeepKey's `zx_isZxApproveLiquid`) would be
compared as that longer one. Equal literals located by their bytes are one
object, at the one copy taken. Where the functions that use two of them each
form the address of a copy of their own, and not of the same, the image has
them apart, and each is where its functions have it (two units built with
`-fno-merge-constants`, whose `p == q` is false when the code runs). A literal
that the image holds on its own and as the tail of a longer one is the copy of
its own.

A literal the image holds no copy of is an object of the source's own, at an
address the source gives no value. That address is still not a null pointer:
a null pointer compares unequal to a pointer to any object or function (C11
6.3.2.3p3). So a function that returns a literal or `NULL`, inline in a
caller that tests its result, takes the literal's side of the test only, as the
compiler has it (which deletes the test, and the literal with it when nothing
else uses it, #238). The same holds for every object and function whose address
the source forms and the image does not give: a constant folded into the code, a
`static` nothing reads, an object or a function defined elsewhere that the
image does not hold. It holds for the address of each byte of the object
(`"abc" + 1`, `&s.member`), and for the address one past its end (`"abc" + 4`),
which is a valid pointer that compares greater than its elements: no object
ends with the last byte of the address space, the rule every object reached
through a pointer follows. Of a pointer further out or before the object,
which no pointer arithmetic gives, it says nothing (what pointer arithmetic
is taken to give is in [limits.md](limits.md)). And it does not hold for a
symbol that some declaration makes weak (`__attribute__((weak))`, `weakref`,
a `#pragma weak`
or `_Pragma("weak ...")` of the name): the link may leave it undefined, at
address zero, so `if (&x)` and `if (f)` stay tests, in the source as in the
compilers' code. A symbol declared with an asm label counts as one (the pragma
names the identifier, of which the program keeps the symbol), and where the
pragma names a macro, which clang expands and GCC does not, every symbol of the
program does. This says what the source means and nothing about the image: an
object the image has a place for has that address in the source too, and what
the machine code compares is computed from its own bytes.

Two such addresses compared with each other (`==`, `!=`) have the value C gives
the comparison, where it gives one. Two pointers compare equal only if they
point to the same object, or one points one past the end of an object and the
other to the start of an object that happens to follow it (C11 6.5.9p6); and
two objects that both exist share no byte. So the address of a byte of a
string literal is not that of a byte of an object the program declares
(`"abc" == (char *)&g`, `"abc" == arr + 2`), nor are the addresses of bytes
of two declared objects equal (`&a == &b`), nor that of a variable of a running
function and any of these. Two string literals may share their storage: equal
ones may be one array, and one may be the tail of another (6.4.5p7). But a
byte has one value: `"abc" == "xyz"` is false, and so is every comparison of
two addresses in two literals that would have a byte of the one differ from
the byte of the other at the same address if the two were equal
(`"xtal" == "tal"`, `"inner" + 1 == "other"`, `"abcd" + 2 == "xbcd" + 2`). The
same is said of a literal the image holds no copy of and the read-only bytes of
the image at a constant address. These are the comparisons compilers compute
when they build the code (GCC those of literals, clang those of declared
objects), deleting the objects with them.

Everything else is left to where the implementation puts the objects, and is
taken from the image: objects the image holds are compared by their addresses,
so a function is verified for the answer the image shows (literals the linker
merged are equal, `&first + 1 == &second` holds where `second` follows `first`).
Where the image does not show it (`"ab" == "ab"` or `"a tail" + 2 == "tail"`
with neither literal in the image, the address one past an object and that of
another, of which one has no place), the source takes both answers, and a
result that differs between them is `UNSUPPORTED`, `depends on whether the
string literals "ab" and "ab" share their storage, which is unspecified (C11
6.4.5p7) and the image holds neither`: a binary built for one of the answers
is not proved, since the layout that makes it right is not in the image. A
function that does the same for both is proved.

A relocatable object leaves part of this to the link, and what it leaves is
not taken from where cverif placed the object. The link puts each section
where it likes, so the address one past the end of one may be the start of
another, or not; and it places the entries of a section marked for merging
(`SHF_MERGE`: the strings of `.rodata.str1.1`, the constants of `.rodata.cst4`)
one by one, making equal entries one and a string the tail of a longer one. A
function whose source compares two addresses of the object that such a link
may make equal (by the bytes of the two entries, as for literals above) is
not proved, `UNSUPPORTED`: `depends on whether the link merges the constants
"a tail" and "tail" of the object, which it may`. Its machine code is run with
the object as cverif placed it, so what it does in the other link is compared
with nothing: verify the linked image. Two addresses of one section that is
placed as a whole keep their distance, and are compared as the object has
them.

Nothing here is said of a comparison with `<` or `>` of two objects (undefined,
6.5.8p5), of two functions (which identical code folding may make one), of a
compound literal of a const-qualified type (which may share its storage,
6.5.2.5p7), of an object whose declaration hands it to the linker (a section
it names, which a linker script may lay over another; `used`; an asm label), of
an object of unknown size or of no bytes, of a weak symbol, or in a Rust body.

### Stack protector

Code built with `-fstack-protector`, `-strong`, `-explicit` or `-all` (GCC or clang)
copies `__stack_chk_guard` into its frame on entry and, before it returns (or before a
tail call it ends in), reads the guard again and calls `__stack_chk_fail` if it differs
from the copy. cverif assumes nothing about the guard: its bytes are memory like any other,
on both sides, and every store and fill of the function (a `memset` through a pointer
argument included) reaches them where its address allows. When the image identifies
the guard as a separate four-byte object, the compiler's strict aliasing rule for
structure accesses also applies to this implicitly read object. A larger structure
cannot lie over it. A scalar pointer can still designate the guard, and a linker
label alone gives no evidence of the object's extent.

The guard is where the image puts the name: an object of a section, or an address the
linker script gives (`__stack_chk_guard = _ram_end - 8;`, the top of the stack in the
legacy Trezor One firmware). GNU ld (2.47) writes such a symbol as an absolute one, with
no type or, where an object file defines the name as well and the script gives a number or
an address taken from a section, with the type and size of that definition; for an
address taken from a memory region it leaves an object's symbol in a section the address is
not in. All of these are found, and each is the label of the paragraph above: an address,
with nothing said of what lies there. A symbol of that name that is a function is no guard,
and an image with no other has no protector: a call of `__stack_chk_fail` is then a
difference wherever the binary can make one.

The protector the unit's recorded options ask for is part of what its source
means, as `-fwrapv` is:

- on a run the source defines, nothing overwrites the canary in the frame, so the check
  can only fail where the guard itself changed while the function ran, and whether it
  does then is the compiler's choice (which functions it protects; GCC reads the guard
  again at the check, clang may compare with the value it read on entry). With a
  protector asked for (any level), a function therefore means its C text, except that
  where the guard did not keep its contents while it ran, it may call `__stack_chk_fail`
  instead of returning. A binary without the check returns as the C text does, which is
  that meaning too.
- a function declared `no_stack_protector`, a unit built without a protector, and a
  library routine checked against its reference text mean their C text alone.
- a function declared with an `optimize` attribute that names the stack protector
  (`__attribute__((optimize("no-stack-protector")))`, or `"stack-protector-all"` and the
  like), or declared where a `#pragma GCC optimize` that names it is in force: GCC builds
  it with the protector named, whatever the unit's options, and clang ignores both. The
  pragma reaches every function one of whose declarations in the unit, at file scope or
  in a block, lies after it and before the `#pragma GCC pop_options` (of the
  `push_options` before it) or `reset_options` that ends it, wherever the function is
  defined; a level or another option named after it leaves it in force, and the option
  named last decides (measured with GCC 13, 14, 15 and 16.2.1, clang 22). In a unit GCC
  13 to 16 is known to have built (its own debug records, or `--compiler`), that is the
  function's meaning: `"no-stack-protector"` makes a call of `__stack_chk_fail` a
  difference in a unit built with `-fstack-protector-all`, and `"stack-protector-all"`
  makes it the source's in a unit built without. Elsewhere cverif does not ask which
  compiler built the function. Where the attribute or pragma and the unit's options ask
  the same, that is the meaning. Where they differ, or where what is in force is not
  known (a function declared under two pragmas that ask otherwise, a pragma in a form
  GCC may drop, a `pop_options` with nothing pushed after one), whether a protector was
  asked for is not known: a binary without the check is proved (it returns as the C text
  does either way), and a call of `__stack_chk_fail` where the guard may have changed is
  neither proved nor a difference (`INCONCLUSIVE`). A pragma under an `#if` that only the
  compiler decides is read both ways, like any other text.

The binary's call of `__stack_chk_fail` is accepted only at the end of the source's path
(all its calls made, or all but a last one with nothing written after it and no object of
the frame reachable by its callee, for a check made before a tail call), with the memory the handler sees the same on both sides, and where the
path implies that the guard's bytes in the source's memory, as one of its calls saw them
or as they are at the end, differ from those at entry. `__stack_chk_fail` must not come
back: its code in the image is checked never to return (no return or computed jump
reachable, calls followed into code that never returns either); code of it that may return
leaves the path `INCONCLUSIVE`, and an object file without its code rests on it like on
any callee (`modulo __stack_chk_fail`). A call of it where the guard may be intact, a
canary kept or read back where a callee may write, another object checked in place of the
guard, and a store of the binary to the guard are differences.

The check is made where the function's frame is released. Where the function's last
observable action is a call it makes itself, GCC may release the frame before that call
and make it a sibling call (`b memset`, `bx r3`), checking the guard first: the function
then reaches its exit point at the branch, and the callee runs after it. So the binary's
call of `__stack_chk_fail` is also accepted just before the source's last call, where the
function verified made that call itself (not a function it follows), the call returned,
the callee can reach no object of the frame, and nothing observable was done after it
(no call, volatile access, store to memory the caller can reach or to an object whose
address was given away), with every call and
volatile access of the source before it made and none after, the memory the handler sees
the same as the source's just before the call, and the guard's bytes changed before the
call (a change the callee makes is seen only by a check after it, which the first rule
covers). The callee's effects are then made by neither side. A check before a call followed
by anything observable, the handler called where the guard may be intact, and part of the
callee's work done before the check are still differences.

An earlier call may have saved a pointer to a local. The outermost function can still
end in a sibling call whose body the source follows if no argument or memory access
could reach that local, including through a pointer loaded from memory, and the body
makes no calls out or volatile accesses. A following empty inline call with the same
properties leaves the last observable call in place.

The same holds of a function the source follows rather than compares as a call, such as
`sha256_Init` where the image has only GCC's piece of it, `sha256_Init.part.0`, which
`sha256_Raw` calls: the binary's call of `__stack_chk_fail` is also accepted where the
source has just returned from such a function whose unit asks for the protector, with every
call and volatile access of the source up to that point made and none after, the memory
the handler sees the same as the source's there, and the guard's bytes changed while that
function ran (from its entry to one of its calls or its return; a change before it was
entered does not count), whether or not the source makes calls after it, and also where the
source's path then goes on into a call that does not return (Trezor's `storage_wipe`, whose
`ensure` of a followed function's result calls `__fatal_error` where it failed). The
program ends there, so what the source does afterwards is done by neither side.

A followed function that ends in a sibling call releases its own frame before it, and no
other: the frames of the functions it is followed from are live until they return. So the
objects its last call must not reach are those of its own frame. A local of a caller
whose address an earlier call was given (a text buffer handed to a drawing routine before
the display is refreshed, as in Trezor's `fsm_msgRebootToBootloader` and
`protectPinUiCallback`, which follow `oledRefresh`), or that the caller passed down as an
argument, does not keep the check from coming before that call. A local of the followed
function itself that the callee can reach still does: one it is given, one an earlier call
was given, and for a callee the source follows too, one whose address was stored in memory
any function can read or in an object of a caller.

The options are read from the unit's records (`DW_AT_producer`: GCC writes them with `-g`,
clang with `-g -grecord-command-line`) or given to cverif (`--options`). Where neither
says, whether a protector was asked for is not known: a function whose binary calls
`__stack_chk_fail` where the guard may have changed is `INCONCLUSIVE`. A function in which
nothing can change the guard (no call, no store or fill that may reach it) needs none of
this.

### Locals the compiler fills (`-ftrivial-auto-var-init`)

Built with `-ftrivial-auto-var-init=zero` or `=pattern`, GCC and clang fill each
automatic variable the source declares without an initialiser where it is declared
(zero bytes; the pattern is 0xFE in every byte with GCC, 0xFF with clang), and a
variable-length array with a call to `memset` (`__aeabi_memset` or `__aeabi_memclr`
with clang). The option is read from each unit's records (GCC's debug information),
from a compilation database, or from cverif's own `-ftrivial-auto-var-init=`
([usage.md](usage.md#the-standard-and-the-predefined-macros-of-each-unit)). A
variable-length array's fill is then part of its declaration in the source: the
binary's `memset` call is compared with it (destination, byte, length), and another
byte or another function is a difference. With clang the fill is the variable's value,
as an initialiser's would be: a variable read before the program stores to it has the
fill's value, and a binary that gives it another is a `MISMATCH`. GCC does not
promise that much: its manual says it still optimises "as if the variable were
uninitialized", and it does (a variable stored to on one branch only is given the
stored value on the other, one declared in a loop keeps the last iteration's value).
With GCC such a variable's value stays indeterminate in the source, as without the
option, and the binary's fill is one of the values it may have. The padding between
members is never given a value (GCC zeroes it under `pattern`, clang fills it). A
variable with `__attribute__((uninitialized))`, and one whose declaration a jump
passes (at the top of a `switch` body), is not filled, as with the compilers.

### Atomic built-ins

GCC's `__atomic_*` and `__sync_*` built-ins, clang's `__c11_atomic_*` and the
`<stdatomic.h>` operations built on them (`atomic_flag_test_and_set`,
`atomic_load_explicit`, `atomic_fetch_add`, ...) are read for what they do as
a single thread sees it: a load, a store, or a read-modify-write is a read and
a write of the object, compared like accesses to a volatile object (compilers
neither merge, drop nor move atomic accesses), and the memory order asks for
barriers: a release (or stronger) order one before the access, an acquire (or
stronger) one after it, a sequentially consistent store one after it too, and
a compare-and-exchange the release one where it exchanges (clang puts it
there, GCC before the read). The barriers are events ordered with memory, like
`__sync_synchronize`: a plain store before a release must be done at the
barrier, a plain load after an acquire must come after it. The binary may have
more barriers than the order asks for (GCC puts one before a sequentially
consistent load), never fewer: a missing one, a weaker order, a wrong value
written or a plain store moved past the barrier are differences.

On ARMv7-M the compilers expand the read-modify-write into a
`ldrex`/`strex` loop. A `strex` succeeds where it follows a `ldrex` of the
same place with no `clrex` or call in between, as it does when no exception is
taken between the two; an exception would make it fail and the code go round
its loop again, which is not followed. A result that relies on it says
`(assuming no exception between a load-exclusive and its store-exclusive)`.
On ARMv8-M (Cortex-M23, M33) GCC's code has no barriers for the memory order but
load-acquire and store-release instructions (`lda`, `stl`, `ldaex`, `stlex` and
their byte and halfword forms): the source then asks for the acquire side right
after the read and the release side right before the write, and these
instructions are matched with them only (not with a `dmb` the source asks for,
which they do not replace); the `dmb` GCC keeps after a `__sync`
read-modify-write is asked for too.
On ARMv6-M (no exclusive accesses) the compilers call the atomic library
(`__atomic_exchange_1`, `__atomic_fetch_add_4`, `__atomic_test_and_set`,
`__sync_fetch_and_add_4`, ...; clang for loads and stores too): such a call is
compared as the operation, with the barriers of the order it is given, but
nothing proves a routine's code to do that, so the result rests on what the
routine does and is not PROVED (`INCONCLUSIVE`, naming it; without its code the
function is not verified at all). 8-byte atomics are not modelled.

An object of `_Atomic` type accessed as a plain lvalue (`x = v`, `return x`, `x++`,
`x += v`, a member of an atomic structure) is an atomic, sequentially consistent access,
a compound assignment one atomic read-modify-write: not modelled, the function is
`UNSUPPORTED` (`access to an _Atomic object other than by an atomic built-in`). The
same object accessed through `<stdatomic.h>` or the built-ins is. An atomic structure
or union whose size is not its alignment (or not 1, 2, 4 or 8 bytes) is refused: GCC
and clang give its atomic type another layout.

### Orders of evaluation the language leaves open

The operands of a binary
operator, the two sides of an assignment, the old value and the right-hand
side of `a op= b`, the arguments of a call, and the pointer a call goes
through relative to its arguments are evaluated in no order C fixes; GCC and
clang choose differently (`MMIO |= f()` reads the register before the call
with one and after it with the other; clang loads `p->op` in `p->op(p, f())`
before it calls `f`). The source is run in
one order first; if the binary differs from that and the order could have been
observed, the other orders are tried, and the function is a `MISMATCH` only if
it differs in every one of them (and not proved, but not a difference either,
if one of them could not be decided). The order could have been observed where
one side makes a call or a volatile access and the other side reads or does
anything, and where one side stores, as a side effect, to bytes the other side
may read or store (see below). What is sequenced stays sequenced:
statements, `&&`, `||`, `?:`, the comma operator, a call's arguments
before the call, and a read the value stored is computed from before the store
(`n = n + *q`, `n += *q`).

Where one of the two has a side effect, the same holds of the pointer and the
count of a subscript or of pointer arithmetic (`t[(*i)++][*j]`, `p + n`), of two
pointers subtracted, and of where the object of `a op= b` is relative to `b`
(`t[p->n++] += *q`: GCC finds the object first, clang evaluates `*q` first).
A bit-field that is the object of `a op= b` is read before or after `b` is
evaluated like any other object (`d->f += (*n)++`: GCC and clang store the
count, then read the field), but is found before `b` only.
Initialiser lists are run left to right only.

#### A side effect and a read that are not sequenced

In `code[prog->bytelen++] = *re` the store to `prog->bytelen` and the read of
`*re` are unsequenced: the two sides of an assignment are (C11 6.5.16p3), and
the store of `++` is sequenced after the value the increment yields only
(6.5.2.4p2), not before anything else in the expression. Where `re` points into
`prog->bytelen`, the byte read is the old one or the new one: GCC stores first,
clang reads first. Both are the source's, so the binary is compared with each
before a difference is reported, as for a call: it is proved where it does
what *one* order does (the same order on every input that takes the same
branches up to that expression), and a binary that does neither is a `MISMATCH`.

C11 6.5p2 makes it undefined behaviour when a side effect on a scalar object is
unsequenced relative to a value computation using the value of the same scalar
object. cverif does **not** assume that away for a read: whether a `char` read
of one byte of the `int` being stored is an access to "the same scalar object"
can be argued both ways, and accepting either order and nothing else is right
under both readings (if it is undefined, anything is allowed, and two outcomes
are less than anything). Nothing is said in the report for it, because nothing
is assumed.

Two *stores* that are not sequenced are read the same way. The store of an
assignment is sequenced after the values of its operands, not after the stores
they make as side effects (C11 6.5.16p3, 6.5.2.4p2): in `code[n++] = v` the
store to `n` and the store to `code[n]` are unsequenced. Two side effects on the
same scalar object are undefined (6.5p2), and that much is assumed: of two
lvalues of one scalar type, both through pointers, that they are not at
the same address (`*p = (*q)++` is read with `p != q`, a condition for defined
behaviour that `--explain` lists with the others, as that inequality). Where the
two stores only share bytes (`code[n]` a byte of `n`, an `int` that is half of
the `long long` incremented, two members of a union) nothing is assumed, and the
binary must do what one of the two orders does: the side effects first, which
is what GCC and clang emit, or the assignment's store first. Code that stores
anything else there is a `MISMATCH`. (Under the compilers' aliasing rule an `int`
and a `short` or a `long long` never meet, which is then the assumption the
result names, as for any two accesses.)

One scalar type is the same type but for qualifiers, or the signed and the
unsigned version of one integer type (two character types among them). Those
are lvalue types through which C11 6.5p7 has the stored value of *one* object
accessed, so two such lvalues at one address designate one object whatever the
unit was built with, `-fno-strict-aliasing` included. Two other scalar types of
one size (an `int` and a `long`, an integer and a pointer, two different
pointer types) are not taken so. ISO C has no defined access of an object of one through an
lvalue of the other; a unit built with `-fno-strict-aliasing` defines one, as an
access to the same bytes, and whether the two lvalues are then one scalar object
or two objects that share their storage can be argued both ways. Nothing is
assumed of them: the two stores are made in one order or in the other, as for
two that only share bytes, and code that stores something else where the two
pointers are equal is a `MISMATCH` (under the compilers' rule the two never
meet, the assumption the result then names). Nor is anything assumed of two
lvalues that only read as one type: `long double` is read as `double`, and where
the compiler of a unit is not known `long` is read as `int`, so two lvalues of a
4-byte integer type may be an `int` and a `long` (name the compiler with
`--compiler` for a raw image).

The same is assumed of two side effects that two operands make, one each: in
`*(*d)++ = *(*s)++` the stores to `*d` and to `*s`, in `a[(*i)++] = a[(*j)++]`
the two counts, in `f((*i)++, (*j)++)` those of the two arguments. Where the
two are one scalar object the behaviour is undefined (6.5p2), and GCC relies on
it: its code for the first reads `*s`, stores it, reads `*d`, stores it, and
only then reads the byte, which with `d == s` is no order of the two operands.
So of two such stores, each through an lvalue of one scalar type as above, made
by two operands that the language does not sequence, it is assumed that they
are not at the same address: a condition for defined behaviour that `--explain`
lists like `p != q`. That and no more. Two that only share bytes, or whose
types are not one type, are held to the orders of the operands. So are two with
a sequence point between either of them and the end of the later operand: a
comma operator, `&&`, `||`, `?:`, or a call, whose body is evaluated before or
after the other operand and never within it (6.5.2.2p10). With equal pointers
those are defined, and the binary is compared there. The last expression of a
GNU statement expression is an operand like any other, in this and in the
assignment's own store: GCC's manual has it the subexpression whose value
"serves as the value of the entire construct", and GCC's code for
`*(*d)++ = ({ *(*s)++; })` is its code without the braces.

The assignment's store is made first only where that is an order of the
source's. A side effect that a comma operator, `&&`, `||`, `?:` or a call ends
before the value of the right side is known stays before the store. So does one
that a value of the assignment was read from: in `*c = (*i)++ + *j` with `*j`
read after `*i` was stored, the store to `*i` comes before the store to `*c`
on the inputs where `*j` read what was stored there; where it did not, and
with `*j` read before it, the store to `*c` may come first. Which of the two an
input is, where the places of the read and of the side effect are not known
relative to each other, is decided on the path like a branch of the source's,
in the run with the stores made first: nothing is assumed, both sides are
explored, and each is run in an order of the source's. (Where the read is
known to share bytes with the side effect, or one of them is in a local
object, the store is not made first.) The side effects all come before the
store or all after it: no order with the store between two of them is tried,
though C allows it. The store of a structure, of a bit-field, or to a local
object is made after the side effects only, and nothing is assumed of it.

Made after the assignment's store, a side effect is the latest store to its
bytes, and under ISO C's effective types the latest store gives allocated
storage its type. It is no later than the assignment's store all the same: the
two are unsequenced, and with the side effect first the bytes have the type of
the assignment's lvalue. So a later read of bytes the assignment stored,
through an lvalue of a type that may not alias its own, is undefined in one of
the two orders whatever the side effect's type, and what is undefined in one
order the language allows is undefined: the compiler may have made that one.
The run with the stores first leaves those inputs out as the usual one does
(the same condition, `p != q` in `--explain`), instead of taking the side
effect to have given the bytes a new type. (In `pop_into` above, an input with
`&pn->nodes[1] == &ps->top` has the next round read `ps->top`, a `size_t`,
where a pointer was stored.)

A read whose own place is found with a side effect is made before or after
it: of `s->items[--s->top]` the element is read after the count is stored, or
before. Nothing sequences the two (the store of a decrement is sequenced after
the value it yields only, and the read after that value, not after the store),
so both are orders of the source's, and nothing is assumed of them. The read
made first is one more point of the run with the stores made first, since both
are the side effects of the operands made late, and a compiler that keeps a
count in a register through a loop and stores it after does both: clang, of
`pn->nodes[i - 1] = ps->stack[--ps->top]`, reads the element, stores it, and
stores `ps->top` after the loop. Its aliasing rule keeps the three apart. Read
without the rule, the assignment's store or the element may be the count's
bytes, and the code is the source with the count stored last. The read is made
first only where every store made while finding its place is such a side
effect, a scalar's with no sequence point after it, nothing was called
meanwhile, and no read made while finding the place may have read one of them;
elsewhere it is made after them, as before.

None of this is a Rust function's. Rust defines the order in which an
expression evaluates its operands, with their side effects, and two places that
raw pointers reach may be one object. A Rust function is run in that one order:
no other order is tried for it, also in a run that turns the orders of a C
function of the same program round, and nothing is assumed of two of its
stores. A binary that makes them in another order differs wherever the two
places are one.

The order with the assignments' stores first is tried last, after the other
orders, and only for a function that differs in the usual one. Before that,
such a function is compared on the inputs alone where no two of these stores
share a byte. On those the order of the two is nothing a binary can show, so a
function that differs there in the usual order and in each other order tried
differs, whatever the stores' order: that is the `MISMATCH` reported, its
counterexample is such an input, and `--explain` lists what makes it one (the
two places apart) among the conditions of the path, not among what is assumed.
Only a function that does not differ there is compared in the other orders on
every input. This is for speed alone: most differences are found on those
inputs, at a fraction of the cost of comparing where two stores may meet.

Where the image does not record whether a unit was built with strict aliasing,
a function proved with the rule is read once more without it, and two stores
that the rule kept apart may then share bytes: that second reading is also
tried with the assignments' stores first before its difference is reported.
Where that run shows no difference, its verdict is the reading's, a proof or
what it left open: a difference is one in every order.

Two accesses are taken to have a byte in common unless they are known not to:
at a known distance from each other (two members of one structure), in two
different local objects, or one in a local object that no pointer of unknown
origin can point into.

Operands are ordered whole, but for what a compiler has been seen to do
otherwise. With a comma operator in an operand of a binary operator, GCC
evaluates `x + (a, b)` as `a`, then `x`, then `b` (as if it were `(a, x + b)`,
at every optimisation level), where clang evaluates one operand after the
other. The evaluations of two unsequenced operands may interleave as long as
each keeps its own order, so this is one more order of the source's: what a
comma operator sequences before the value of an operand is evaluated first,
then the two operands in either order. The comma's own order is kept: a binary
that evaluates `b` before `a` is a `MISMATCH`.

No other order in which the evaluations of two operands interleave is tried,
though C allows them: the element of `a[i++] += v`, of a bit-field or of a
structure `t[i++]` read before `i` is stored, or `f(n++) + *q` with `*q` read
after `n` is stored and before the call. GCC and clang have been seen to store
where the increment is evaluated, but for a count they keep in a register
(above). The counterexample of a `MISMATCH` is the one of the last order tried.

### Loops the compiler makes library calls of

GCC turns some loops into calls of the C library (`-ftree-loop-distribute-patterns`, on at
`-O2` and `-Os` unless the unit is built `-ffreestanding` or `-fno-builtin`): a loop that
counts bytes up to the terminator (`while (*p != '\0') { len++; p++; }`, ST's
`USBD_GetLen`) becomes `strlen`, a loop that fills an array (`for (i = 0; i < n; i++)
d[i] = c;`) becomes `memset`. Where the binary of a function calls `strlen` or `memset`, the
function is verified first against its source with such loops (in it and in the functions
it calls) rewritten into the call, then against the source as written:

- the `strlen` loop: a head that tests one byte, `*p`, `s[i]` or a comparison of it with
  zero, and a body that only adds one to locals (each once per round) whose address is
  never taken, among them the pointer tested (stepped by one byte) or the index (of 32 bits
  or more). It is `t = strlen(p)` followed by `v += t` for each local `v` it steps (in
  `v`'s type), or the same after a first round made as the loop makes it (GCC tests the
  first byte, then calls `strlen` on the second);
- the `memset` loop: a head that tests `i < n` (32-bit integers), a body that stores `v`
  through `b[i]` (an integer of one byte, or of any size where `v` is zero) and then steps
  locals as above, with `n`, `b` and `v` read from no memory and from no local whose
  address is taken or that the loop steps. It is `if (i < n) { t = n - i; memset(&b[i], v,
  t * size); v += t ... }`.

Why the rewriting keeps the source's meaning is written where it is done (`src/c/idioms.rs`):
in short, nothing the loop writes is read by its test, and the test reads consecutive bytes
(or the stores fill consecutive elements) until the library function's own stopping point.
A loop that stops at another byte, after a bound, or stores anything else is not
rewritten, and the binary's call remains a difference. The calls are then the library's: in
a hosted program, the C standard's; in a freestanding one the result rests on the image's
routine (verified against its contract, see below); in an object file that has no code of
it, the binary's call is one of an unknown function, which no loop of the source is. A program that defines `strlen` or `memset` itself
has none of its loops rewritten into calls of it.

### A program's own `memcpy`, `memmove`, `memset` and `strlen`

A program that defines `memcpy`, `memmove`, `memset` or `strlen` itself and is
not built `-ffreestanding` still has its calls to them compiled as C library
calls (`__aeabi_memcpy`, `__aeabi_memclr`, loads and stores; a `strlen` that
writes no memory, so that a value loaded before the call is used after it, and
`strlen(s) == 0` computed as `s[0] == 0`): calls to these are compared as
library calls first and as calls to the program's code second.
Whether the program's definition is the library function is settled once per
program: each of them is verified, like any function against its code,
against a plain implementation of the library function that cverif carries
(a byte loop; for `memcpy` a forward copy or a `memmove`).

- Proved: the calls rest on nothing more.
- Neither proved nor refuted (a word-at-a-time implementation whose loops do
  not pair with the byte loop): a result that took the library's meaning
  says `(assuming the library's meaning for a function the program
  defines)`.
- Refuted (`memset`, `memmove` or `strlen` return or store something else
  for some arguments the library's function is defined for, of which a null
  pointer is none): the summary says `library: the program's memset
  differs from the library's (...)`, and every result that relied on it
  carries the same sentence. No difference is ever claimed for `memcpy`,
  which may do what it likes with overlapping blocks.

The same holds of a call the binary makes where the source makes none: the
compiler's own `memcpy` for the assignment of a structure reaches the
program's definition, and the result rests on that definition being the
library's function like a call the source wrote (`INCONCLUSIVE` with `rests
on the library's meaning for a function the program defines` where it is not
proved to be).

A definition of `memcpy`, `memmove`, `memset` or `strcpy` whose body stores
nowhere (a `memset` that only returns its argument) makes what a function that
calls it stores depend on how its call was compiled: nothing where the call is
the program's function, what the library's function stores where it is the
compiler's built-in. Which of the two the compiler took is not in the source
(GCC inlines the body of a `memset` it sees and expands its built-in for one
that is only declared), so in a hosted program a caller of such a function
that is compared as a call is verified with nothing taken of what that callee
leaves as it was, which holds either way. A caller that keeps a value across
the call is then `INCONCLUSIVE` (`not_sure: where a call of the program's own
memset in a function it calls is the C library's function (the compiler's
built-in), which stores: MISMATCH: ...; but where it is the program's
function, which stores nothing: PROVED`): a difference only if it is one both
ways. In a freestanding program (`-ffreestanding`) the call is the program's
function and the caller is proved.

The same holds of which pointers such a callee keeps. A compiler that sees a
callee sees that it only uses a pointer it is given while it runs, and keeps a
local it lent it in a register afterwards; cverif reads that from the callee's
source, through the functions it calls. A pointer handed on to the program's
own `memcpy`, `memmove`, `memset` or `strcpy` is one the library's function
returns, whatever the program's body returns (its `strchr` returns a pointer
into what it is given), and the function that hands it on is verified in a
hosted program as one that calls the library's:
the pointer is taken as only lent where both the body and the library's
function leave it so, which holds either way. A caller that can only be right
where the body's answer holds is `INCONCLUSIVE` (`not_sure: where a call of
the program's own memcpy in a function it calls is the C library's function
(the compiler's built-in), which returns a pointer it is given: MISMATCH: ...;
but where it is the program's function, which does not: PROVED`).

A function the program only declares under one of these names (`strlen(s)` in
a function that hands its parameter on to it) is the library's function in a
hosted program, which keeps no pointer, and whatever function has that name in
a freestanding one, which may keep it: the pointer is only lent in the first
and may be kept in the second. Where nothing says which the program is, a
caller that relies on it is verified both ways (`not_sure: proved where the C
library's functions are the compiler's built-ins (a hosted build), but where
they are not ...`).

### Explicit built-ins (`__builtin_memcpy` and the like)

A call the source writes `__builtin_NAME` (`__builtin_memcpy`,
`__builtin_memset`, `__builtin_memmove`, `__builtin_memcmp`,
`__builtin_strlen`, `__builtin_strcpy`, `__builtin_memchr`, ..., and the
fortified `__builtin___memcpy_chk` and the like) is a call of the compiler's
built-in: the C library's function of that name, with its contract
(`__builtin_memcpy` is C11 7.24.2.1's `memcpy`, undefined where the objects
overlap), in a hosted program and in a freestanding one. It is never a call of
the function the program defines under the plain name. A `memcpy` of the
program's own that is a forward byte loop does not make `__builtin_memcpy` a
forward byte loop (which stores something else than the compiler's expansion
where the destination lies one byte after the source), and one that copies a
byte less does not make it a short copy.

The binary stays verified from its bytes, and nothing is taken from a name:

- where the compiler expands the built-in (a short copy of a known length),
  the expansion is compared with the contract, with or without a function of
  that name in the program;
- where the compiler computes the built-in itself (`__builtin_strcpy(d,
  "text")` made stores, `__builtin_strlen("abc")` the constant 3,
  `__builtin_strlen(s) == 0` and `__builtin_strcmp(a, "")` a test of one
  byte, `__builtin_memcmp(a, b, 1)` the difference of two bytes,
  `__builtin_strchr("a:b", ':')` a constant pointer), the source is read with
  the same value, in a freestanding program as in a hosted one: GCC computes
  these under `-ffreestanding` too, and clang the constant ones. Code that
  stores another string, returns another length or compares a byte more is a
  `MISMATCH`. Where the binary makes the call instead (clang under
  `-ffreestanding` calls `strcmp` for `__builtin_strcmp(a, "")`), what the
  call does is the code it reaches, as in the next two cases; in an object
  file that only refers to the routine the call is compared as a call, and a
  call the binary makes for two built-ins (one `strlen` for `__builtin_strlen(s)
  + __builtin_strlen(s)`) is not verified there (`INCONCLUSIVE`: `the binary
  may rely on what the C library promises of strlen, whose code is not in the
  input`);
- where it calls the symbol of the plain name and the code there has no
  source, that code is verified against the contract of its name like any
  [library routine](#library-routines-without-source), and the result rests on
  it;
- where the code there is the program's own definition, the result rests on
  that definition being the library's function, settled as for [the program's
  own `memcpy`](#a-programs-own-memcpy-memmove-memset-and-strlen) (its source
  against the reference routine, or its code against the [contract](#memory-routines-proved-against-their-contracts)),
  in a hosted program and in a freestanding one. A definition that is proved
  to be (a forward loop, a backward one) is; one that is not (a byte short, a
  `memmove` that is a forward loop) leaves the caller `INCONCLUSIVE` (`rests on
  the library's meaning for a function the program defines`, with how it
  differs where that is known). There is a reference routine for `memcpy`,
  `memmove`, `memset`, `strlen`, `memcmp`, `strcmp`, `strcpy` and `strchr`
  (see [below](#the-reference-routines-of-memcmp-strcmp-strcpy-and-strchr)),
  and a contract the code is proved against for `memcpy`, `memmove`, `memset`,
  `strlen`, `memchr`, `strchr`, `strrchr` and `strncpy`; a definition of any
  other function (`strncmp`, `strcat`, ...) is never proved to be the
  library's, right or wrong;
- a copy, move or fill of a known length that a freestanding program's binary
  leaves to the program's definition is compared with what that definition's
  code does, run on the path: `PROVED` where it does the copy, a `MISMATCH`
  where it does not;
- a function that has the built-in's name only as another name (`memcpy` an
  alias of `my_copy`, by the `alias` attribute or a symbol of the linker
  script) is found by the address the call reaches, and is tried against the
  library's function of the name it is reached by, exactly as a function
  named so is: its source against that reference routine, or its code against
  that contract. Neither name says what it does. A `my_copy` that is `memcpy`
  makes the caller `PROVED`; one that copies a byte less leaves it
  `INCONCLUSIVE` (`rests on the library's meaning for a function the program
  defines`). What a function is under its own name is no answer for another:
  a forward loop named `memcpy` is the library's `memcpy`, and with `memmove`
  an alias of it a call of `__builtin_memmove` rests on a function that is
  not the library's `memmove` (`the program's memcpy differs from the
  library's memmove`). Under a weak symbol of an object file, behind which the
  linker may still put other code, the same definition is what the call
  reaches only where the link keeps it: see
  [Relocatable objects: weak definitions](#relocatable-objects-weak-definitions).

An ordinary call `memcpy(d, s, n)` keeps its meaning: in a freestanding
program that defines `memcpy`, a call of that function, which is what its body
does, on overlapping blocks too. So does an ordinary call of a function the
program only declares: in a freestanding program `strcpy(d, "hello")`,
`strlen("abc")` and `strcmp(a, "")` are calls of whatever functions have these
names, and code that stores the six bytes, returns 3 or tests one byte without
calling them is not proved (nor is a difference claimed: `INCONCLUSIVE`, the
binary may rely on what the library promises).

#### An ordinary call of the program's `memcmp`, `strcmp`, `strcpy` or `strchr`

A hosted compiler takes a call of `strcmp` for a call of its built-in where
the program defines `strcmp` too: GCC and clang make `strcmp("a", "c")` the
constant -1 whatever the program's function returns for it, `memcmp(a, b, 1)`
the difference of two bytes, `strcpy(d, "text")` stores. So an ordinary call
of one of these four that the program defines is read as a call of the
library's function, like a call of [the program's own
`memcpy`](#a-programs-own-memcpy-memmove-memset-and-strlen), where that is
known of the code the call is in:

- the options of the unit the call is written in (and of those it is inlined
  into) are known, from the unit's own records (GCC with `-g`), from
  `--options`, or because cverif was told `-fhosted`, and they leave the
  built-in on. The call is then two things at once, and which of them the
  compiler made of it is not known from the source, so the function is
  verified under each reading:

  - *a call of the function the program defines*, which is the code the
    binary reaches wherever the compiler left the call, and the code it may
    have inline. The source's call is compared with the binary's call of
    that function (the same call, with the same arguments), or followed
    into the definition's body where the binary makes no such call, as with
    a function of any other name, and nothing is taken of what the library's
    function of the name does, on either side. This reading comes first, and
    what it proves is `PROVED`, resting on the definition's own verdict (its
    code against its own source) like on any other callee, whatever the
    definition is. MicroPython's `strchr` is such a definition: it compares
    the byte it stopped at with the `int` it was given, so it is not the
    library's `strchr` for an argument outside the range of `char`, and its
    callers, whose code calls it, are proved all the same. So is a function
    that picks a message with a chain of `strcmp(msg, "text") == 0` the
    compiler folded: followed, each comparison is the constant the body
    computes on those bytes;
  - *a call of the library's function*, where the first reading proves
    nothing: the compiler computed `strcmp("a", "c")` to -1 where the
    program's function returns -2, expanded the call, or made a call the
    source does not make. A result got so rests on the program's definition
    being the library's function, settled against the [reference
    routine](#the-reference-routines-of-memcmp-strcmp-strcpy-and-strchr):
    proved to be, the caller is `PROVED`; not proved to be (a `strcmp` on
    `signed char`, a `memcmp` over `n - 1` bytes, a definition whose code is
    not in the file), the caller is `INCONCLUSIVE` (`rests on the library's
    meaning for a function the program defines`).

  A call written `__builtin_NAME` is never a call of the program's function,
  and a call of the program's `memcpy`, `memmove`, `memset` or `strlen`
  compared as a call is the library's function in both readings: a result
  that rests on one of those definitions rests on it as before;
- in a unit built `-ffreestanding`, `-fno-builtin` or `-fno-builtin-strcmp`
  (any of the four turns off all four), the call is a call of the program's
  function, which is what its body returns: code that returns the -1 of the
  built-in where the function returns -2 is a `MISMATCH`, in a program whose
  other units are hosted too;
- where nothing says how the unit was built (clang records no options, GCC
  none without `-g`), the function is verified both ways (see [A build that
  does not say whether it is
  hosted](#a-build-that-does-not-say-whether-it-is-hosted)): with the call
  read as the library's, and as a call of the program's function. The two
  readings do differ here even with a right definition: the library's `strcmp`
  returns any value of the right sign, the program's one of them. A hosted
  binary whose compiler computed `strcmp("a", "c")`, with a `strcmp` that
  returns the difference of the bytes, is proved by the first reading and
  differs under the second (`source gives 0xfffffffe, binary gives
  0xffffffff`): INCONCLUSIVE (`not_sure`), until `-fhosted`, `-ffreestanding`
  or `--options` says which build it is.

#### The reference routines of `memcmp`, `strcmp`, `strcpy` and `strchr`

A definition of the program's is compared, like any function against its
code, with a byte loop cverif carries for the function of its name. Proved,
the definition is the library's function for every argument, whatever code
the compiler made of it (the code is verified against the definition's own
source, as always, and a caller says what became of that: `modulo strcmp:
BOUNDED`). What each routine does is C's wording of the function:

- `memcmp(a, b, n)` (C11 7.24.4.1) compares the first `n` bytes and
  `strcmp(a, b)` (7.24.4.2) the two strings, up to the first pair of bytes
  that differ or, for `strcmp`, the terminator both have at the same place.
  The bytes are compared as `unsigned char` (7.24.4p1). The standard gives the
  value its sign and nothing else ("greater than, equal to, or less than
  zero"), so a definition is compared with the routine by the **sign** of the
  value alone: one that returns `-1` and `1`, or `-5` and `7`, is the
  library's function as much as one that returns the difference of the two
  bytes. One that compares `n - 1` bytes, compares the bytes as `signed char`,
  goes on past a terminator, or takes a string that is the start of the other
  for its equal, is not;
- `strcpy(d, s)` (7.24.2.3) copies the string with its terminator and returns
  `d`. The routine copies forwards, which is one of the things the library's
  function may do where the two overlap (undefined, 7.24.2.3p2): a definition
  that leaves the terminator out or returns the end is not proved, and neither
  is one that copies from the terminator down, which is the library's function
  as well;
- `strchr(s, c)` (7.24.5.2) returns the first byte of the string that is `c`
  converted to `char`, the terminator being part of the string (`strchr(s, 0)`
  finds it), or a null pointer. A definition that stops before the terminator
  or compares the bytes with the `int` is not.

No difference from the library's function is ever claimed for these four, as
none is for `memcpy`: a definition that is not proved only leaves its callers
`INCONCLUSIVE`, with what they rest on.

### A build that does not say whether it is hosted

Whether the program is hosted is a fact of the build: the image records it
(the options GCC writes with `-g`), or cverif's command line says it
(`-fhosted`, `-ffreestanding`, `--options`). Where neither does, nothing is
assumed. Everything above that is read by it is read as a hosted program's
first, and the function being verified is marked wherever the reading decides
something: a call given the library's meaning on the source side (a fold, a
copy made stores, what the function promises of the memory it does not
write, a value the library chooses, the program's own `memcpy` taken for the
library's), a call of the binary given it, a static that only library
functions were given the address of. A function that is not marked has one
result, whatever the build is, and is verified once.

A marked function is verified again as a freestanding program's (every unit
whose options are not known read as built `-ffreestanding`), and the two
results are combined as the readings of a preprocessor condition are:

- proved both ways: `PROVED`;
- a difference both ways: `MISMATCH`;
- proved one way only: INCONCLUSIVE, `not_sure: proved where the C library's
  functions are the compiler's built-ins (a hosted build), but where they are
  not (-ffreestanding or -fno-builtin; say which build it is with -fhosted,
  -ffreestanding or --options): ...` with what the other reading found, or
  the same the other way round. A difference one reading finds and the other
  does not is never a `MISMATCH`.

A routine the image has and the sources do not (`strlen`, `memcpy`, verified
against the library's text because a result rests on it) is read the same way.
It is read as the program is: in a program the image or the command line says
is hosted, as the library's function, for the arguments that one is defined
for; in one they say is freestanding, as a function like another, for every
argument. Where nothing says, it is marked and verified both ways like a
function of the program, and it is proved only if proved under both. The mark
itself is never part of a result: no row of the report, a routine's or a
function's, lists the hosted reading among what it assumes.

The cost is one more verification of the marked functions (on the reduced
programs of `tests/corpus/hww`, built without recorded options, 12% to 47%
more work, by compiler and level; nothing where the options are recorded or
given).

### A null pointer passed to the program's definition

A null pointer is no argument of any of the eight functions (C11 7.1.4p1, and
7.24.1p2 where the length is zero), and in a hosted program a call of one of
these names is a call of the library's function, whoever defines it (7.1.3).
A hosted GCC compiles the program's definition so: its built-in's arguments
are declared non-null, and a test `if (!s) return 0;` is dropped from a
`strlen` of the program's, and from the callers the body is inlined in.

- In a program the image or the command line says is hosted, the definition
  is compared with the routine for the arguments the library's function is
  defined for (no pointer is null): a `strlen` that tests for null is the
  library's `strlen`. Its own code is verified against its source for the same
  arguments (in a unit whose options leave the built-in on), so the dropped
  test is no difference; neither is it in a caller that has the body inline.
- In a freestanding program the function is the program's own, and a null
  pointer is an argument like another. The code is verified for every
  argument: code without the test the source has is a `MISMATCH`. The
  definition is the library's function only if it does what the routine does
  for every argument, so one that tests for null is not, and its callers are
  not given the library's meaning (which has none for such a call).
- Where nothing says which the program is, the function is verified both
  ways (see [A build that does not say whether it is
  hosted](#a-build-that-does-not-say-whether-it-is-hosted)): code without the
  test is `INCONCLUSIVE` (`not_sure`) until `-fhosted` on cverif's command
  line (or `--options` with the build's own) says that the program is hosted.

Whatever the program is, `the program's strlen differs from the library's` is
said only of a difference for arguments the library's function is defined
for: what a definition returns for a null pointer is not one.

### A null pointer passed to `memcpy`, `memmove` or `memset`

The same holds at a call. A copy or a fill of a known, nonzero number of bytes
is read as the stores it makes, and a null pointer is no argument of the
library's function (C11 7.1.4p1, 7.24.1p2): where the call is the compiler's
built-in, the path on which the destination or the source is null is
undefined, like a store through a null pointer, and nothing is asked of the
binary there. A hosted GCC relies on it. It drops a test of the pointer that
follows the call (`memset(d, 0, 4); if (!d) return 1;` returns 0), and where
it makes `calloc` of a `malloc` and the `memset` of the new block, it stores
nothing where the block is null, also when the source reaches the `memset`
there (`if (!d) fail("malloc");` with a `fail` that returns): such a function
is `INCONCLUSIVE` on the allocation contracts, as without the test, where it
used to be a `MISMATCH` for the 8 bytes the source "stored" at address 0.

The call is the built-in's in a hosted program, in code whose options leave
the built-in on: not under `-ffreestanding`, `-fno-builtin` or
`-fno-builtin-memset` (`-fno-builtin-NAME` for one of the three turns it off
for all three), where the call is an ordinary one of whatever function the
program links and a null pointer is an argument like another; code that
relies on it there is a `MISMATCH`. Where nothing says which the build is, the
function is verified both ways and is `INCONCLUSIVE` (`not_sure`) if they
differ. A call written `__builtin_memset` is the built-in's in every build.
A count of zero excludes nothing (later editions of the standard define
it), nor does a count that is not a constant.

## Volatile bit-fields

Volatile bit-fields are accessed as the AAPCS requires ("Volatile bit-fields –
preserving number and width of container accesses"): the container is the
naturally aligned unit of the field's declared type that holds it; reading the
field is one read of the container, writing it is one read and one write of the
whole container (even when the field fills it), so `r->f++` is two reads and a
write, and accesses to several fields of one container are never merged. Where
the ABI leaves the access width to the compiler — the container overlaps a
non-bit-field member or a zero-length bit-field — and where no aligned container
exists (packed structures, fields straddling two units), the function is
`UNSUPPORTED`. The rule is not relaxed for compilers that deviate from it:
GCC (always) and Clang (unless built with `-faapcs-bitfield-load`) write a
field that fills its container without reading it first, and
`-fno-strict-volatile-bitfields` makes GCC use other widths; the binary does not
record such options, so these accesses are reported as `MISMATCH`.

One narrowing is accepted, under a named assumption: GCC keeps to the container only
where it stays inside the bit-fields' *bit region*: the run of adjacent bit-fields
(C11 3.14's memory location, unnamed ones included) held, from the byte it starts in, in
the smallest integer of 8, 16, 32 or 64 bits that does not reach the next member or the
end of the structure. A store whose container reaches past it (a `uint32_t` field of one
bit as the last member of a structure: its region is one byte) is made inside the region
instead: `ldrb` / `bfi` / `strb`. Only there is a narrower access accepted. C leaves both the allocation unit of a bit-field (6.7.2.1p11) and what
an access to a volatile object is (6.7.3p7) to the implementation, so the binary may
make the source's next access through a byte or an aligned halfword of the container
that holds the whole field: one access for one, of the same kind, in the same order,
reading the bytes of the source's read it covers or writing the bytes of the source's
write it covers (the source writing the others back as it read them). Such a proof
says `(assuming volatile bit-field: an access to the byte or halfword of its container
that holds it is the access to it ...)`. An access beside the field, a wider one, a
missing or an extra one remain a `MISMATCH`, whose message names the rule.

## Volatile 64-bit integers

C leaves what constitutes an access to a volatile object to the implementation
(6.7.3p7). On a 32-bit ARM core GCC and Clang access a volatile `uint64_t` or
`int64_t` as two words: one `ldrd` / `strd` where the core has them (ARMv7-M,
ARMv8-M Mainline; the architecture makes it two single-copy-atomic word
accesses), or two `ldr` / `str`. GCC makes the low word first; Clang makes
either one first (the high word first for a read or a plain store). So the
source's access to one is two word events, at the object's address and four
bytes above it, holding the low and the high half of the value, and the binary
must make them one right after the other, in either order: no other volatile
access and no call between them, each half read or written as the source
does. Each half read is a value of its own (an interrupt may come between the
words, as on the hardware). A missing half, a half written with the wrong
value (the halves swapped), a read where the source writes, or another volatile
access between the halves is a `MISMATCH`. A volatile `double` and an atomic
access to a 64-bit object (which must be indivisible, and which these cores
make by a call to `__atomic_load_8` and the like) remain `UNSUPPORTED`.

## GNU vectors

A `vector_size(8)` or `vector_size(16)` type with integer lanes of 8, 16, 32
or 64 bits is read as a record holding one array of lanes, aligned to 8 bytes
whatever the lane type. A subscript on a vector is an access to an element of
that array, so it can be read, assigned and indexed by a variable. An index out
of range is undefined: the access is assumed to stay within the lanes, whatever
follows the vector in memory.

The record is marked as a vector, which changes how it travels in calls. Under
the base procedure call standard a vector is a fundamental type (AAPCS32
§6.4): the result is in r0-r1 (8 bytes) or r0-r3 (16 bytes), as if loaded from
the address of the first lane, where a structure of that size comes back
through memory. For a function that returns a vector, each of these registers
is compared with the source's lanes at the return. For a call that is compared
as a call, the registers after it are unknowns shared by both sides: one
64-bit value for r0-r1, and a second one for r2-r3 of a 16-byte vector.
Arguments are words of the argument sequence, placed like a structure of 8-byte
alignment.

The standard's hard-float variant makes a vector a candidate for the
floating-point registers: 8 bytes in a D register, 16 bytes in a Q register
(two D registers, starting at an even one), as if loaded from memory, and
d0 or d0-d1 for a result. A `float` fills a register that such an alignment
skipped, and a vector that finds no register goes to the stack, 8-byte
aligned. GCC does this for every vector of these sizes, also for a core
without Advanced SIMD. clang does not on such a core: it keeps to the core
registers and the stack, as under the base standard. Neither compiler warns.
So the convention depends on the compiler, and a call crosses units: cverif
takes it from the compiler of every C unit of the program, each known as
[usage.md](usage.md#the-standard-and-the-predefined-macros-of-each-unit)
describes (its own debug record, `--compiler`, or the one compiler the image
names, an assumption the results then name). They must all be GCC, or all
clang. Where they are both, or one is not known, nothing is assumed (see
[limits.md](limits.md)). In the
argument assignment a vector in a D or Q register is a floating-point
candidate of 64 or 128 bits, but its bits are compared exactly, where two NaNs
of a `double` argument compare alike. A variadic callee follows the base
standard with both compilers.

clang differs in one more way, under both variants: without Advanced SIMD it
passes each 8- or 16-bit lane as a word of its own and returns more than four
of them through memory, where GCC packs the lanes into the words of the
vector. Only GCC's form is followed.

## Variadic functions

Variadic functions follow the base procedure call standard: the variable
arguments continue the argument word sequence after the named parameters (the
rest of r0-r3, then the stack), and a `va_list` points into it. `va_arg` rounds
up to an even word for types of 8-byte alignment (`long long`, `double`,
structures containing them) and steps over whole words, structures included.
A `va_list` passed to another function, defined or external (`vsnprintf`), is a
pointer to the saved arguments. The first eight stack words of variable
arguments are modelled; reading further is `BOUNDED`.

## Loops and recursion

For two register-only Thumb countdowns, cverif can compute the last
iteration directly. Rust up to 1.100 can emit these loops for
`zip().nth_back(n)` when optimizing for size. The loop compares a
counter `r` to `a`,
exits on equality, decrements `r`, then loops if `r != b`. After
observing a complete iteration, cverif compares the unsigned 32-bit
distances `r - a` and `r - (b + 1)`, allowing wraparound. The smaller
distance gives the number of full iterations left before an exit.
The Thumb-1 variant decrements two addresses and a byte offset by
four while counting items down to zero. Its second exit tests whether
the base plus the new offset is zero. This exit is unreachable when
the sum is unaligned. In both forms cverif executes the last iteration
normally, preserving the order of the tests and the condition flags.
Constant-time checks still observe each branch.
Rust 1.101 emits neither form for that lookup. Its loop is in
`spec_advance_back_by`, a routine of core that calls `next_back` once
per skipped pair and keeps the remaining length of the zip in memory.
cverif follows both routines as it follows any code, up to the loop
bound: a lookup that skips an unbounded number of pairs is `BOUNDED`
with such a build, and never a difference.

A loop whose trip count depends on the input is proved by
induction when the binary loops the way the source does: cverif pairs a
point in the source loop with one in the machine loop, finds a relation
between the two states and proves that it holds on entry and is preserved by
every iteration. Peeled, rotated and plainly unrolled loops are handled,
as are loops around calls, loops made with `goto`, and loops the compiler
tests at another point than the source does (entered by a jump over the test
into the body, left at the bottom into code the source reaches only after its
head's test, also inside a callee the binary has inline). The relation is a conjunction
of guesses, each of which the base case and the step must prove: a machine
location equals a source variable or expression, or is a linear function of
one or two of them (an array walked by a pointer, an index kept as the
distance between two pointers, an end pointer, a count running down, a
pointer that walks an array backwards down to its base, `base + 4 * (n - i)`
with `n` a parameter), the value of an expression of the source (a byte of a
table of bit fields at `block / 4`, which the binary read for the loop's test
and keeps for the next iteration), a scaled value of an expression the source
reads from memory at every iteration plus or minus a variable (`items +
rest->len`, `parser->top - i - 1`, or `4 * (rest->len - n + i)` as a byte
offset, which the binary read once before a loop whose stores cannot change
it), a condition on the memory a parameter points to as it was at entry that
the code before the loop tested (a flag the binary then knows clear in a word
it keeps), a `bool` as the low bit of a location whose other bits are free (a
flag the source copies out of a word and clears on some paths, where the binary
keeps the word itself where the bit is clear and 0 or 1 elsewhere), or a
fact the binary relies on: a counter that stays at most its bound where the
binary tests it by `!=` at the loop's head (`i <= n - skipped`, the bound
computed from two unsigned variables), the tag a rotated loop tested before its head
where the source tests it after (`x & 3 == 0` of a pointer it follows), a
signed bound that is not negative where the binary halves it by a shift,
a state variable that stays within the constants it is given or compared
with (also one toggled or reflected about a constant, `q = 3 - q`, as a
scanner's quote state is, or given truth values, `q = !q`), and does not take
the values of that range it is neither given nor reflected to (a quote state
given 0 and 3 and toggled by `q = 1 - q` is never 2, and gcc may toggle it by
`q ^ 1`), a flag word given constants and otherwise only having constant bits set or
cleared that has no other bit (gcc stores `1` for `star_flags |= 1` where the loop tested
the word's other bit clear), a pointer the source dereferenced before the loop
and keeps through it that is not null (the compiler drops a later test of it
for null, in an inline helper inside the loop), a total the binary keeps in
two parts it adds after the loop where the source added them before it (the
old total and the pad as it was, where the source counts the pad in before
printing it), two variables the source swaps on some paths into the loop
that the binary keeps unswapped (equal to the two values of the first
arrival, in one order or the other), a variable the source sets to one of two
constants before the loop and leaves alone in it (a sign, `'\0'` or `'-'`, that
the binary keeps as whether it is set and stores as the constant `'-'`: one of
the two values the arrivals of the paths into the loop gave it, and which of
the two by the test of the inputs that chose it, where the binary tests the
input again instead of the variable: clang keeps the number as it was entered
and tests `num < 0`; such a guess is shared with the loop's other cut points
that carry the variable), or what the code before the
loop tested or assumed of the function's inputs alone (that the pointer it stored
through before the loop is apart from the fields of a global the loop reads,
or from the constants the loop looks up: without that, every read of the
loop could be that store's bytes). Also guessed: a register or frame cell
that holds, at every arrival of the path explored, the constant a variable has
there (a count that path leaves at zero, which other paths shift), a byte the
binary computes a round ahead in a scratch register, and the value in memory
of a member the function stores to, which the binary reads again after each
store through a pointer that may point at it (an emitter's pass and offset,
after each byte it writes into its buffer).

An inlined scan may keep a field such as `p->parent->len` across several
loops. For each field along the path, cverif checks whether the source has
already accessed it and whether its address lies outside the local objects
whose addresses escaped. It checks the two facts independently at every
arrival. If either fails, it drops that fact and repeats the proof without it.

Also guessed: a register that holds the value a call of a pure library
function (`strlen(p->pin)`, see [Pure library functions called
again](#pure-library-functions-called-again)) would have in the source's state,
where the binary computes it once before a loop whose source calls it at every
round. At every arrival the source must have the call's value at hand, as it
reuses one anywhere (the same arguments, nothing the function reads stored to
since, no other event since), and it must be the register's; the step starts
with the source knowing that value, and reusing it on the same terms, so a
store into the string or another call in the loop ends it and the source calls
again. A binary that keeps the length across a loop that writes a null
character into the string, calls a function that may change it, or stores
through a pointer that may point into it, is refuted at the arrival after the
change. Also: an 8- or 16-bit variable held in the low bits of a register whose
other bits are related to nothing (gcc keeps a `uint8_t` index in a register it
increments without wrapping, and takes its low byte where it indexes), and,
where the path explored has no model, a value of at most a byte that the path
pins to 0 or 1 (a flag a first loop computed, kept through a second one to be
returned).
World memory is the same on both sides at the loop head, except in cells the
binary stores late: where the source stores a member at every iteration and
the binary keeps it in a register and stores it after the loop (gcc -O2's
store sinking, `p->total += x[i]`), or drops a store before the loop that the
loop overwrites before reading, the relation leaves the binary's cell free and
relates the register to the source's cell. Each such cell is a guess made where
an arrival finds the memories different, at an address that means the same at
every arrival (built from the function's inputs and from what calls before
the loop returned); every call, return and trap still compares all of memory,
so the binary must have stored the right value before anything outside the
function can read it, and a read of its own before that reads an unknown. A
store of either side through a pointer that may land partly in such a cell is
compared wherever it lands, its bytes in the cell included.
A local the loop's callees can see (a buffer handed to an iterator, an
out-parameter filled on every iteration) is carried across the loop head
as the same memory on both sides, at the place of the frame where the
binary keeps it; so is a local whose address a pointer of the source holds on one way into
the loop and that the binary walks with a pointer of its own (`items = &classinfo; len = 1`
on one way, the items of a tuple on the other, walked as `items + 4 * i - 4`), its place
read off that pointer. A store `p[i]` through a pointer the function was given is
in the object `p` points into whatever `i` is (C11 6.5.6p8), so it does not
reach such a local even where the step starts with `i` unknown; and an
unsigned count computed for pointer arithmetic (`n - 1 - i`) moves the
pointer by less than `PTRDIFF_MAX` bytes, read with a sign as the compilers
do. A loop whose memory accesses the prover cannot tell apart
within the budget is not proved, nor is one whose exit test the compiler
replaced by a comparison of pointers that is only equivalent because no
object is larger than half the address space, except a loop `i < n` over
unsigned counters in which every way round the body (which may branch, but
not call, leave the loop or loop itself) increments `i` once and computes
some `p + i`: the iteration with `i == n - 1` then forms a pointer that far
into an object, which lies with the address one past its end in the 32-bit
address space, so `(n - 1)` elements fit in `2^32 - 1` bytes, and `n` of them
where every way round also reads or writes the element `p[i]` itself (the
access is inside the object: `n * 4 <= 2^32 - 1` for words, so `p + 4 * n`
does not wrap) (nothing is
assumed: an object larger than `PTRDIFF_MAX` is not undefined in C, and a loop
that needs that limit is not proved). An attempt that runs out of
budget is resumed once, with the prover's answers so far and as much again as
the search for other cut points has, before that search (which keeps its whole
allowance if the resumed attempt fails).

A function with loops of its own of which the first path explored never reaches one, and
only that one (a table searched linearly when it is ordered and by hashing otherwise, the
path going round the search) pairs that loop from a path found on the way that goes round
it, so that the first plans cut every loop instead of unrolling that one until an attempt
adds its cut point.  The path is looked for twice over, blindly (every path up to some
depth) and steered round the loops; where both find one, the plans of the other path are
tried in turn with those of the path kept, ranked by how well each pairing's arrivals agree,
so that which plans are tried does not depend on which of the two happened to find its path
within its allowance.  A steered path that went round the loops and ran out of its
allowance on its way to a return is run on with more where no other path was found.  A round of an attempt
that has added a cut point (see above) proves nothing: its paths stop at their second arrival
at that loop, and the next round explores them with the cut point.  In the first rounds of an
attempt a step stops at its first refutation as well: the round changes the relation, the next
one runs the step again with it weakened, and only a round that refutes nothing, every path of
every segment explored, proves anything.

A dispatch loop (an interpreter's `switch` over opcodes, a scanner driven by
a state variable) is the same proof with one path of the step per arm; every
arm must be proved for the function to be `PROVED`, and a function with
some arms unproved stays `BOUNDED` with no part of it counted as proved.

A loop that calls a function that may return twice (an interpreter inside its
exception region, re-armed by an outer loop) is proved the same way: a second
return may come back to a call made in an earlier iteration, so no iteration
may overwrite a frame cell read after the call, and a volatile local kept
across the jump (or a local the binary updates in its frame cell) is given its
value at the jump on both sides, with the cell checked to hold the local at
every call that may jump back.

A loop of a function the source is followed into (the binary has the callee
inline) is cut inside the callee: the cut point names the calls that lead
there, the relation covers the callers' locals too, and a step that leaves
the callee goes on in the caller with the operation of the call (a call
whose value is stored in a local, tested or returned, or the right operand
of `&&` or `||`, whose left operand is then taken as it was). A loop head the
compiler copied (one copy per way into the loop, a test duplicated by jump
threading) has a cut point per copy, the relation at the source's loop head
being the one of whichever copy the binary is at. Where gcc threads the jumps
at the end of a loop's arms into a copy of the loop's test and goes on from
there into code that other iterations reach half-way through, the copy is
the way in rather than the address: the cut point counts only the arrivals
by the binary's own test of the condition the source tests at its loop head
(found as the binary's branch on the same condition, followed on to where
it has made the iteration's other tests and is about to test the next
character), and every other arrival there is not a segment's end. Each way
in has a cut point and a relation of its own. A copy found late makes the
round's refutations void (its arrivals may have come an iteration late), and
a copy whose relation loses every tie to the source is retired. Once a loop
has such a copy, every segment of the attempt ends where the binary has made
each decision the source made in its iteration (a branch on the same
condition, or tests of the same value that settle it: `c == 93` says
`c < 94`, wherever gcc halves the cases of a `switch`), at the first block it
enters after that: the copy is that block, by that way in, and gets its cut
point and relation when a path first ends there. So the binary's iterations
are cut where the source's end, whether gcc runs two of them in one stretch
of code (`''` in a quote scanner) or splits one over several. Where the source
returns, no arrival of the binary at a cut point counts: it has to return too.
Where that attempt fails, it is made again with the copies alone.

gcc -O2 may also make one loop of the source into two of the binary: the
iterations that only move on (an empty slot of a hash table, skipped) go round
a small loop inside the one that handles the slots found, avoiding its head.
A step from that head would go round the small loop without ever arriving, so
where the binary's control flow (read from its instructions) has such a loop
inside the one paired, the source's loop is paired first with an address that
every cycle of the binary passes (the small loop's head), its relation guessed
from a path that skips a slot between the two arrivals. This only chooses
where to cut: every path still has to arrive with the relation holding.

gcc -O2 may also split one loop into several that share code, so that no
address is passed by every cycle of the binary (a digit loop with a
separator test: one loop for the digits without separators, one for those
with, the code of a digit above 9 shared and branching back into either).
Where an attempt with such an address fails in its base case, the source
stopped at that block and the binary gone round a loop of its own, it is
made again, before any other, with the segments from the source's block
ending where the binary has made the source's decisions, on code the
binary's loops come back to: the source's
block gets a cut point per place the binary's iteration ends, each with its
own relation, and the address first paired is dropped. Again only a choice of
where segments end.

A path prefix that a cut point is guessed from ends at the binary's first jump
backwards, except a jump from code on no cycle of its control flow to code on
no cycle: gcc -Os places a
loop's preheader, or the tail several arms share, before the code that jumps
there, and such a jump goes round nothing (the preheader of
`while (rhs_val > 0)`, which the binary tests once before entering a loop
tested only at its bottom). This too only chooses where to cut.

When a loop enters at its test below the body, the search looks for a
conditional branch back to the body in the first four instructions of
the test. The test may reload a bound from the stack. Once a cut is
placed at the test, a path returning there waits for the next round even
if it exits the loop. Otherwise the search can mistake that backward
jump for the start of a later loop.

In a bytecode interpreter, one trip around the dispatch loop visits just
one of many operand decoders. A parser can have several loops in each arm
of a much smaller switch. For a switch with at least two explicit cases
in a loop containing at least four inner loops, cverif tries the outer
loop's prefix first and adds cuts for the inner loops as it reaches them.
If the prefix already went around an inner loop, its backward jump may
belong to that loop, so the whole-path search goes first as usual.

When a wrapper has at least six loops, all in inlined functions, the
search also tries prefixes first. If the prefix shows both a loop test
and its body twice, the jump back to the test can identify the right
place to cut even for a path that skips the body. An early prefix attempt
can use the remaining per-function work budget. When two pairings for an
innermost loop tie on a whole path, the search prefers an address that
every machine cycle in that loop passes.

Two facts help with variable-length operands. A register that sign-extends
a single bit can hold the initial accumulator where the source branches
to choose zero or minus one. A register can also hold an unsigned sum
such as `1 + positional + keywords` even when the compiler extracts its
terms differently. The search considers the bound tested at the cut
before other expressions when a large function exceeds the expression
limit. Each proposed equality still has to hold at every arrival.

GCC can reuse a register it just tested for zero as a loop counter or
a null pointer. When the register and a zero-based source index advance
by the same constant, or both sides assign the same pointer, the search
tries equating them directly. For a signed index counting down through
zero it tries the lower bound `-1`. For an index counting up to a field
in a record it tries the field as an inclusive upper bound. A cursor
into a read-only table can be the base pointer plus a scaled index.
The search also compares fields saved on the stack with narrow loads
from the source. Each of these guesses can be discarded during induction.

The search skips candidate loads through pointers that are still
uninitialised at the cut. When a callee can reach a local and the
function has more candidate expressions than the search can try,
it gives priority to the current and enclosing loop tests. It skips
speculative reads down pointer chains elsewhere, which can require
considering every exposed object at each link. The proof still checks
the reads on every path that evaluates them.

Every arrival at a cut checks the stack offsets of locals visible to
callees. A step uses these offsets from the start, so a source branch
can depend on a local's address before the next call. A record copy
through an unknown pointer must fit inside any such local it overlaps.
Under strict aliasing, the local's declared type can also constrain
which members the access can reach.

A function with loops of its own is tried with those alone first, then with
the loops of its callees too (a comparison loop inlined into a search loop).
A cut point inside a callee needs a call whose operation the step can finish
once the callee returns: its value converted, compared or combined with
constants, passed to a call with constant arguments besides, added to a
local, or stored in a local or in an object whose address reads only
constants and locals no other code can reach (`t->len = strlen(buf)`, with
the program's own `strlen` inline).

A helper with a loop that the binary has inline at many places (a polling
loop after every write to a peripheral) is one loop per call, and each call
gets cut points of its own. How many calls are followed depends on the
binary: three per loop of the machine code (a loop may be three calls deep),
and at least 24. Where the binary's control flow cannot be read (a `switch`
compiled to a jump through a register, or more than 4096 instructions), its
loops are counted from the branches that go backwards. An attempt has at
most two cut points per loop of the source, and at least 96. A path steered
round a loop to choose cut points makes at most one branch decision per
branch of the source, one more per branch inside the loop for each round it
is to go, and 32 more; at least 160. An attempt adds the cut points of about
ten loops per round and has at most one round per three loops of the source,
and at least 60. So a function that runs through 200, 400 or 600 such loops
in a row is proved. These limits bound the work, not what is
trusted: every cut point is proved as it is. A function that needs more stays
`BOUNDED` with `induction loop-limit`, and the detail names the limit reached
and its value before the failure of the attempt. The branches of a function
called inside a loop are not counted: a loop whose round runs through more
than about a hundred tests of an inlined callee reports the limit on branch
decisions. A path steered round every loop in turn is tried only where it
fits in that limit, so with many loops the cut points come from the paths
round one loop each. Time grows faster than the number of loops: on one
machine 140 calls took 1.3 s, 200 calls 2 s, 400 calls 7 s and 1000 calls
51 s.

A sample path can take one arm of a branch on every iteration of a loop.
A cut point in that arm can then look as good as the loop head, even though
another path can skip it indefinitely. When a sample pairs several disjoint
loops, cverif also tries pairing the same machine addresses with source
blocks that every cycle of the respective loop passes through. It tries
this before cutting one loop at a time, which can spend the work budget
unrolling the others. The base case and induction steps still check every
pairing used in the proof.

Loops unrolled with a remainder are proved too
(clang's unroll-by-N with the remainder after the loop, gcc
`-funroll-loops` entering a chain of copies Duff-style before it): N source
iterations are paired with one round of the machine loop, the source runs on
to the return when the binary leaves for its remainder, the source iteration
a machine loop head corresponds to is found by value when the remainder runs
first, and facts about the counters (a multiple of N, at least N from the
bound) make the unrolled exit test provable. The period of an unrolled loop
only shows on a path that goes round it several times, so the cut points are
looked for on a short path through the loops first and on a long one when no
plan from the short path gives a proof. Either path gives plans that cut one
loop and plans that cut several loops together: a function with two unrolled
loops is proved with both cut, since a plan for one of them unrolls the other
until its allowance is gone. The long path's plans do not depend on whether
the short search found a path. How far that search gets depends on its share
of the work budget, and a larger `--work-limit` is not to lose a proof that a
smaller one finds.

The period shows where the binary arrives a second time at the address its
loop jumps back to: after N rounds of the source, and up to N more where the
remainder runs first (gcc enters its loop of eight after one to eight single
rounds). A path steered round one loop three times does not get there, so it
is steered again to 5, 9, 17 and at most 33 arrivals until the binary has gone
round, or no path arrives that often. A loop on the other side of a branch
from the path explored gets its cut point from the path steered round it, and
of the paths found round such a loop the one kept is one on which the binary
went round too: gcc places the code of one of two fills after the function's
return, from where it jumps backwards on its way out, and a path that only
makes that jump pairs the loop with an address that is no loop head.

Of the long paths found, one on which the binary goes round as many loops of
its own as the source does of its loops is kept first: with two fills one
after the other, a path that leaves the second after two rounds shows no
period for it. Where the values show one round of a loop of the binary's to be
several rounds of the source at a block, the pairing of one round with one
there is not tried, and the loop's other pairings of one round with one come
after those found by value. (A loop of the binary's own: an address it comes
back to without going round another loop in between. An address of a loop
around the one the path goes round is passed once for several rounds of the
inner loop, which is no unrolling.) On a path that goes round a loop a few
times the counts of the pairings of one round with one differ little from the
binary's, so they ranked first, and the plan that cuts both loops was made of
them: its step fails one relation at a time, for many times what the proof
costs.

The pairing by value is read off the short path as well where the binary
arrives twice on it at the address a loop of its own jumps back to, as it does
in clang's loops of four copies with a test after each. The only other pairing
such a path gives is one round with one, and with a small work limit the
budget was gone in its attempt before the long path was explored: a single
unrolled fill was `BOUNDED` with `--work-limit 45000` and proved with 95000.

A function that fills one of three ways, chosen by a `switch`, has two loops
that the path explored does not reach. Usually only one such loop gets its
pairings from a path of its own, and an attempt cuts the others when it gets
to them; an attempt with an unrolled cut point does not, so where the loop the
path went round is paired by value, every loop on another branch is paired
from the path steered round it. The plan tried right after the likeliest
pairing of each loop takes the same kind of pairing for every loop; where the
first arrival is found by value, whichever arrival it was on each path, which
depends on the count that path happens to have. The base case finds that
arrival by a variable of the source and the place the binary keeps it in:
those of the cut point the two sides are at, where that one is paired by
value, and otherwise those of the first cut point. So three fills are proved
whether they walk the same variable or one of them walks a pointer of its own,
which the first cut point's variable says nothing of (the binary's pointer
was compared with a variable that loop never moves, and no arrival of the
source agreed). Which variable is asked only chooses the arrival the two
sides are compared at: the condition is a case split, both ways of which are
paths of the base case, and the pair where it holds is checked in full like
any other arrival.

That is as far as the pairing by value goes: it is asked in the base case
only. Two unrolled loops one after the other, each with its remainder run
first (gcc's code for two fills in a row), need it in the step from the first
loop's cut point as well, where the binary arrives at the second loop after a
remainder, and a path on which the binary goes round both loops twice, which
takes seventeen rounds of the source for each: they stay `BOUNDED`.

A function that calls functions with loops relies on their own proofs: the
calls are compared as calls (see [micropython.md](micropython.md#what-the-numbers-say)) when the binary makes them rather
than inlining the callee. A callee the source calls (or calls from what it
follows) and the binary's code never calls is followed from the start: where
the function's code, followed from its entry, calls only named functions
directly, that callee is inline or folded away (the program's own `strcmp` on
constant strings), and comparing its calls could only fail. Where calls compared as
calls differ, the callee the source was calling is followed and the function verified
again. If the difference is in a local field retained across an earlier
call, the verifier can instead follow the helper that could have changed
that field. It starts the proof over, including all induction steps.
After up to six retries it follows every callee. That last attempt gets a
quarter of the budget when each of the six left the binary at the same call (the stack
protector's handler, called where the source calls the function the binary calls after
its check): following the source's callees did not bring the two closer there. The program's own
`strcmp` on two string literals is given its value also where an attempt
compares its calls as calls (reached through a callee the binary has a copy of
as well as inline, MP_ERROR_TEXT's chain of comparisons inside a loop): a
hosted compiler makes no call there. Recursion is proved by
assuming that the recursive calls compute what the source function computes
(induction over the depth of recursion); a tail-recursive function, also one
accumulating with `+`, `*` or a bitwise operation on an unsigned value, is
first rewritten as a loop when the binary made it one, and a recursion the
binary replaced by a closed form is proved by showing that the binary's
value satisfies the recurrence (each recursive call is given the value the
binary's code computes on its arguments) — as far as the prover can show it:
linear forms are proved, products such as clang's `n * (n - 1) / 2` are
beyond it. A caller may rely on the registers a callee of its translation
unit happens not to clobber (gcc's `-fipa-ra` keeps a pointer in `r0` across
such a call): after a call, a caller-saved register keeps its value when every
path of the code the call reaches (in the image, a routine that is not weak,
with no more than a few dozen paths) returns with it unchanged. Loops of the
callee are taken by induction (a state at each loop head that keeps what every
arrival leaves the same: the entry values of registers, the saved return
address and registers in the frame), so a callee that polls in a loop keeps
`r3` or `ip` for its caller as ARM Compiler 5 expects. The stack pointer is one
of those registers: a loop may push and pop as long as every way around it
leaves the stack pointer where it was, and the words it pops are unknown at
the loop head while a register saved above them before the loop keeps its
slot (micro-ecc's Thumb-1 multiplication saves `r0`, pushes and pops four
registers in two nested loops and restores `r0`, and GCC passes `r0` on after
the call). A loop that leaves the stack pointer at two depths, stores to the
saved slot, or pops a frame address it pushed keeps nothing. A word read
from stack memory whose contents are unknown (bytes below the entry stack
pointer that the routine never stored to, bytes the stack pointer rose past,
bytes under it at a call) is an arbitrary word: it may be the address of the
slot a register is saved in, so a routine that stores through an address
computed from such a word keeps nothing, with or without a loop, and nor does
one that hands such a word to a callee in a register, or leaves it in world
memory at a loop head or a call (where it would be loaded back as a word of
world memory), or branches on it before a loop head or a call. An address of
the frame is as unknown as such a word: a routine that branches on one before
a loop head or a call (a loop that tests the stack pointer bit by bit builds a
frame address out of constants) keeps nothing either.

The same is followed across a call. What a callee hands back may be such a
word: a routine that returns with an address of its frame or a word of unknown
stack contents in a register it does not keep, in the flags or in world
memory, or that returns constants chosen by a branch on one, is noted to, and
the routine that called it takes what it finds there for an arbitrary word (a
store through `r0` after a call to a routine that returns `sp`, or reads its
result from stack it never stored to, keeps nothing; so does a store through a
pointer loaded from a global after a call to a routine that left such a word in
memory). A callee that stores at or above its entry stack pointer, or lets
the stack pointer rise past words there, may change its caller's frame: a
register the caller restores from such a word is not kept. A callee whose code
could not be analysed, or that keeps no register, may store anywhere (through
a word of unknown stack contents of its own, say), and its caller keeps
nothing.

This rests on one assumption, stated here because the code of a routine cannot
show it: **what a routine is handed is no address of the stack below its entry
stack pointer**, where its frame will be. That covers the registers at its
entry, the words of its caller's frame it reads (arguments passed on the stack),
the words of world memory and constant addresses, and everything computed or
loaded from them: a
store through a pointer argument or through a pointer loaded from a global is a
store elsewhere, and so is a store through the pointer a callee returns
(`p = get(); p->x = v`) when the callee's code shows it made of such words
only. In C the assumption holds of every pointer the program may use: the stack
below the stack pointer holds no object, a pointer to an object whose lifetime
ended is indeterminate, and an exception may overwrite that memory at any time.
cverif checks it where the machine code that hands the word over is at hand.
A caller followed by this analysis must not hand its callee, in a register, in
the flags or in a word of its frame the callee reads, a frame address or a word
of unknown stack contents, and must have stored to every word of its frame the
callee reads. If the function under verification hands a callee a word
of unknown stack contents, it can still rely on registers that a separate
instruction check shows the callee never writes. This check requires a
straight-line leaf ending in `bx lr` without any use of the stack pointer.
For example, `ldr r3,[r0]`, `add r3,r1`, `str r3,[r0]` leaves `r0` and
`r2` alone even when `r1` came from a local array at a variable index.
Address writeback counts as a write. A register saved and restored
through the stack still requires the original checks on incoming words.
No bound of an object is assumed in this analysis: a
routine that hands a callee the address of a local array, or leaves a frame
address in world memory, keeps nothing (a caller compiled to rely on it is then
proved, where it can be, by following the callee on both sides). What is not
checked is world memory as a routine finds it at its entry: a word that code
which ran earlier, outside the calls followed, left in a global (a dangling
pointer to a frame that is gone, or a word of stack it never wrote) is taken
for an ordinary word (see [limits.md](limits.md)). The analysis follows
calls to other routines up to two levels deep. For direct recursion, it
checks which registers survive a call by induction on the depth of the
recursion. If any return changes a register assumed to survive recursive
calls, cverif drops that assumption and checks the remaining registers
again. A branch back to the entry without a link remains a loop.
When a caller relies on a register the analysis cannot show is preserved,
cverif can follow the callee on both sides. Vectorised loops (gcc `-O3`
sums bytes a word at a time), loops replaced by a closed form or a library
call, and mutual recursion are explored to a bound and
reported `BOUNDED`; the text after the limit says what stopped the proof by
induction (`induction exposed-local`, `step-failed`, `budget`,
`no-source-loop`, ..., with the detail of the attempt that got furthest). A
proof by induction shows that the binary computes what the source computes
whenever the source terminates (the loop exits, the recursion ends); it does
not show termination.

## Conditionals that join again

Exploring one path per way through a function makes the number of paths the
product of its conditionals: eight independent `if (flags & X) n += …;` are
256 paths of a few instructions each. Where a conditional is small, has no
calls and its sides meet again, both executors run the two sides once from the
same state and continue with one state in which every value the sides left
different is an if-then-else term on the condition:

- in the source, `&&`, `||` and `?:` whose operands have no side effects other
  than plain reads and writes, and `if`/`else` regions of up to 12 basic blocks
  without calls, loops, `switch`, variable-length arrays or inline assembly
  (nested conditionals inside are merged the same way), and the cases of a
  `switch` (up to 64 targets, in as many blocks more) that meet again after
  it, merged one at a time as "this case, or else the switch of the rest";
- in the machine code, the instructions under an `IT` block and forward
  conditional branches (`B<cond>`, `CBZ`/`CBNZ`) over at most 40 instructions
  that come back together, without calls or changes of the stack pointer; and
  the ways of a computed jump or table branch (`TBB`/`TBH`; a jump table, a
  switch helper such as `__ARM_common_switch8`) to at most 64 places that meet
  again (the ways may branch back to a common exit, but not round a cycle, or
  each return to where the function they are in was called), merged one target
  at a time, the last without a condition of its own: the prover listed every
  value the target can have on the path;
- in the machine code, first, the whole region without cycles that the two
  sides of a conditional branch run through (up to 400 instructions, left at
  no more than 8 places: an instruction a region cannot contain such as a call,
  a loop's cut point, the head of a cycle, or the function's return), whatever
  its shape: trees of comparisons with the cases placed out of line before or
  after them, cases copied into the next switch's tree or threaded into its
  cases, table branches and `IT` blocks inside. Each place where ways divide
  or meet is taken once, in an order every way visits them in, with one state
  per place: where ways meet, the state is a choice on the conditions of the
  ways that arrive (conjunctions of the tests they made), arranged as a choice
  on the value the most of them test against constants, so that a `switch`
  comes out as the source's choice on its cases does whatever tree the
  compiler made of it. Where the region is left at several places, the path
  divides over them.

Registers, flags and the memory either side wrote (at most 24 stores) are
joined; a store made on one side only keeps the old value on the other. A
byte of a local that one side of the source writes and the other leaves
never written is read by the source after the region as the value written
(an indeterminate byte may hold it); where the local is handed to a callee,
that byte is compared only on the side that wrote it, as when the sides are
explored apart (see "Indeterminate values handed over"). What
the source must not do on one side (a division by zero, an out-of-range
shift, an access outside an object) is assumed only where that side is taken:
the condition recorded is "not taken, or defined". A side that is undefined
outright leaves the other side and the assumption that it is the one taken. A
merged value that ends up in an address is decided by an ordinary branch at
that point, and a later branch on the same condition removes the choice from
what is still to be proved.

Nothing is assumed about a merged region that would not hold on each path
through it; the two executors need not merge the same regions. A value the
two compute as choices on the same tests is compared case by case on those
tests first (with each test assumed, both sides' choices on it made), down to
values that are the same term or that the prover settles; failing that, as a
whole. Coverage stays
per side taken: the statements and instructions of a side count only if the
merged path was proved *and* some defined execution of that path takes the
side (a side nothing can take is reported as not covered, as before).

Merging trades paths for larger terms, and one large question can be harder
for the prover than many small ones. Some facts only become apparent on a
path that pins a value down. Usually the verifier starts path by path with
the full work budget. If this leaves the function open and at least two
thirds of the forks were at regions that merging can join, the verifier
tries merging with a quarter of the work budget. A predicated instruction
can count as a fork even where the source has none.

The same quarter-budget attempt goes first for a loop-free function that
starts with at least twelve successive conditionals, each updating a local
on one arm and immediately rejoining the other. Twelve independent tests
can open 4,096 paths. Merging also goes first for certain unrolled Rust
loops with repeated short conditionals. These exceptions apply outside
constant-time verification. If the early attempt falls short, the ordinary
search still has its full work budget within the same time limit.

The merged result counts if it proves the function or if both searches are
bounded and it covers more. Only the path-by-path search can report a
difference, with a counterexample for one way through the function.
`--no-merge` and `--dump` disable merging. `--merge-only` tries merging
alone, with a path-by-path check for a possible difference.
A length or a fill value that a merged
region chose is settled by a branch where `memcpy`, `memset` or `memmove` is
modelled, which copies one length at a time.

What it does not reach, counted on the 78 functions of the gcc -Os build that
stay `BOUNDED` (paths opened at a source conditional, by the reason it is not
joined): 62% at conditionals whose sides do not meet again within a dozen
blocks (a side returns or leaves a loop, the test is a loop's own, a `switch`
or a loop lies inside), 22% at ones merging does join, 15% at ones that would
join but for a call on a side (the test-then-call shape), under 1% at another
construct. A call on a side is not
merged: calls are compared one by one in the order each side makes them, and
a call that happens on one side only would have to be a call under a condition
on both, with what it may have changed in memory under that condition too. A
side that ends in a call that does not return (`if (bad) raise();`) costs one
short path per check, not a doubling: the path that takes it ends there.

## Cutting a function where its paths join

Conditionals that merging cannot join (a call on a side, a callee the source
follows, a region too large) still meet again at the next statement. Where the
exploration path by path runs out of budget without finding a difference, the
function is tried once more cut into segments at such points, each a statement
of the source paired with an address of the binary, and every segment between
consecutive cut points is proved separately: the cost is the sum of the
segments instead of their product. It is the proof of loops (see [Loops and
recursion](#loops-and-recursion)) with cut points that need not be loop heads:

- the source stops at its first arrival at any cut statement and the binary at
  its first arrival at any cut address; the two must be the two halves of one
  pair, after the same calls;
- at every arrival a relation between the two states must hold: a machine
  location holds a source variable, a variable plus a constant, the value of
  an expression of the source, or a value it keeps on every arrival; a local
  set once from other locals keeps that definition; memory either side wrote
  is compared;
- each segment from a cut point starts from an arbitrary state satisfying its
  relation.

To find a join after a `switch`, cverif follows the targets of PC-relative
Thumb table branches (`TBB` and `TBH`). It also recognises an `ADR` followed
by an indexed load into the program counter from a read-only table of Thumb
addresses. The image's data ranges bound the search for those addresses.
The targets only suggest where to cut. The proof still executes the table
lookup and must show that each arm reaches the matching source statement.

The relation is guessed from paths sampled through the function and checked,
never assumed: a candidate that some arrival does not prove is dropped, and
the segments that started from a state the dropped candidate constrained are
explored again. A few sampled paths are random; then each join that fewer than
two paths reach, and each way into a join that no path came by yet, is gone to
on purpose: at every conditional branch the source takes the side from which
the join is nearer in its control-flow graph (inside `&&` and `||` too), and
the binary's branches follow from the path condition, since they test the same
values. A path that does not get there (the way is ruled out by what the path
did before, such as a format string that ends where a digit was wanted) is
tried again from its last branch where either side led there, taken the other
way, with the decisions before it replayed. A sampled path decides its
branches by an input that takes it where it can and asks a solver of its own
only for the other side, so that sampling a large function does not cost what
its proof does.

Each sampled arrival saves the writes made so far. In a loop clearing a
display, the first iteration can save one store, the second two, and so on.
To bound this growth, one search for joins copies at most 1,048,576 write
log entries across all its samples, counting the source and binary together.
The search can miss a useful cut when it stops early. The proof still checks
each chosen segment with its complete memory state.

A count the binary keeps as the distance between two pointers
(`end - p` for a loop the source counts down) is related to it together with
the guess that the count times the element size does not wrap round, checked
like the rest. Which statement pairs with which address is a guess too (the
two are reached on the same sampled paths after the same calls, and the
binary keeps every variable the source still needs there); where the compiler
duplicated the code after a join, one statement pairs with several addresses,
each reached from its own way into the join. In such a copy a flag word may
be related on all its bits but one or two: GCC tests `prec > 1` once instead
of storing `flags |= 16`, keeps the flags as they came in and sets the bit
itself where it hands the word on; the segment then starts with those bits of
the binary's word unknown, so it fails if the binary depends on them. A wrong guess shows as a
segment in which the two sides stop at different cut points (once no
candidate of the relation it started from is refuted any more): that pair is
dropped and the attempt starts again, the binary's address rather than the
source's statement when the address was in more such misses. The same cut
points serve a proof by induction whose step from a loop head has too many
paths (a format string's loop: flags, width and precision, then a `switch`
over the conversion): once every other attempt has failed, it is tried again
with the joins inside the loop body as cut points too. A segment that cannot be related, or
fails from its relation, leaves the function `BOUNDED`; a difference is only
ever reported from a whole path explored from the entry. `--no-joins` turns
this off.

When a loop proof runs out of work, the attempt at joins can reuse
paths sampled during induction. It can also retry a plan that reached
loops in inlined callees, which sampling the caller alone can miss.
For a large set of joins reached equally often on each sampled path,
the verifier prefers points reached from more predecessors and keeps
the ends of a run of merges. These choices only guide the search.
The proof checks the arrivals and the segments again within the usual
work allowance for joins.

## Variable-length arrays and `alloca`

`T a[n]`, `alloca(n)`, `__builtin_alloca(n)` and
`__builtin_alloca_with_align(n, a)` create a stack object whose size is a
term. In the source it is a fresh private object: uninitialised, unknown to
every pointer that existed before it, private until its address is handed
out. A variable-length array lives until its scope is left (by falling out,
`break`, `goto`, or by reaching the declaration again); an `alloca` block
lives until the function returns. `sizeof` of a variable-length array is the
value computed at its declaration. A parameter declared `int a[n]`,
`int a[static n]` or `int a[*]` is a pointer, as in C. In a declaration such
as `int a[m][n]`, only the outer dimension adjusts to a pointer. Each row
still has `n * sizeof(int)` bytes. Indexing, pointer arithmetic and
`sizeof *a` use the row size computed on function entry even if the body
later changes `n`. Indexing inside the array, a bound of at least one
element and a size that fits the stack for a local array are assumptions
of defined behaviour, like any other.

In the binary the stack pointer moves by a computed amount and the function
continues through a frame pointer. Nothing is assumed about that frame:

- every store and every load relative to the frame is proved to lie at or
  above the *current* stack pointer and below the caller's frame;
- at a call, the stack pointer is proved to be inside the megabyte below its
  value at entry, and what the binary keeps on the stack survives the call only
  where its address is proved to be at or above the stack pointer;
- the first time the binary passes the address of such an object, its block
  is proved to lie inside the function's own frame and not to overlap another
  local the callee can reach; from then on the source's object and that block
  are the same memory, and at every call the two sides must hold the same
  contents wherever either stored something (bytes the source never wrote are
  indeterminate and not compared). After the call the whole block is unknown,
  the same unknown on both sides;
- at return, the stack pointer and the callee-saved registers must be those of
  entry, whatever the size was.

A loop at whose head such an object is live (an array filled in the loop and
handed out after it, a buffer pieces are appended to) is proved by induction
like any other, with the object in the relation of the loop head: its size is
the same term at every arrival or the value of a variable of the source (a
length a first loop computed), the binary's block for it is at the same place
or where the arrival's stack pointer says, and the two hold the same bytes
wherever the source's are determinate. Every arrival is checked for all of it
(an object not yet handed out is bound to that block there, with the checks
of a call that first hands it out); the step starts with the object and the
block holding one and the same unknown, and a pointer into the object may be
related to it only by being in it, at an offset nothing else is known of.

When the path fixes the size (a bound the compiler folded, an inlined helper
called with a constant) the object is an ordinary local. What is assumed about the
size, and what is not supported, is in
[limits.md](limits.md#variable-length-arrays-and-alloca).

## Hazards: accesses below the stack pointer

The procedure call standard gives a function nothing below its stack pointer,
and an exception taken at any instruction pushes its frame there. GCC
generating Thumb-1 code (Cortex-M0/M0+) at `-Os`/`-O2` has been seen to
restore the stack pointer *before* its last access to a variable-length array
(`mov sp, r7` followed by a load from the array).

Such code computes what the source says as long as no exception is taken
between the two instructions, which is the model every other result here is
stated in. So the function is verified as usual, with the access allowed, and
keeps the status the proof gives it; the access is reported next to it:

    PROVED  vl_buf  32 bytes  1 paths  (hazard: read below the stack pointer)

`-v` lists each instruction, the summary counts the functions, and the JSON
report gives `"hazards": [{"kind": "below-sp read", "address": ..., "size": ...}]`
per function. `--strict-stack` turns every such access into a `MISMATCH`
(and so into a failing exit status). Whatever the option, nothing below the
stack pointer survives a call, and an object whose address the function
passes to a callee must lie above it.

Nor does it survive the stack pointer coming back down over it. When the stack
pointer rises (`add sp`, a pop, a load-multiple with writeback, `mov sp`), the
bytes it passes are where an exception may push its frame from then on: once
the stack pointer is lowered over them again, a read finds unknown bytes, not
what the code stored there before the rise. (A read made while they are still
below the stack pointer is a hazard as above, and verified where no exception
is taken: it finds what was stored.)

## Accesses that must be aligned

`ldm`, `stm`, `push`, `pop`, `ldrd`, `strd`, the exclusive and acquire/release
accesses and the floating-point loads and stores fault on every Cortex-M core
at an address that is not a multiple of their element size. A halfword or word
`ldr`/`str` faults so on ARMv6-M (Cortex-M0, M0+, M1) and ARMv8-M Baseline
(M23), and on ARMv7-M and ARMv8-M Mainline where CCR.UNALIGN_TRP is set. That
bit resets to 0, but start-up code, a boot loader or a debugger may set it,
and the image alone cannot establish its runtime value. cverif treats it as
clear when the build attributes declare unaligned accesses
(`Tag_CPU_unaligned_access`, recorded by GCC and clang unless
`-mno-unaligned-access`) or when a raw binary has an explicit Mainline
`--cpu` and `--unalign-trp-clear`. Both declarations leave the mandatory
alignment checks above in place.

Every access that may fault must be aligned on every path the source defines;
where it may not be, the binary traps where the source does not:

    MISMATCH  packed_get  6 bytes  binary traps (the access at 0x10002 is at an address that is not a multiple of 4, which faults on ARMv6-M) where the source does not

The source gives the alignment: an access through a pointer to a type is
undefined where the pointer is not aligned for it, so `p->x` for an `int`
member of an ordinary structure promises that `p + 4` is a multiple of 4,
while a member of a packed structure (or an element of an array member of
one, `s->v[i]`), of a structure of alignment 1 or a byte of a character buffer
promises nothing. A C access through an ordinary typed pointer also
requires alignment when an earlier store or branch has fixed the low bits
of the address. A known misalignment ends the defined path at the access.
The binary must still match earlier calls and volatile operations.
The operation `va_arg` on a `va_list` received from the caller promises
that it points at a word, as every `va_list` value does under the AAPCS. The answer is mostly found without the
solver: the low bits of the address are a constant (a constant address, an
offset from the 8-byte aligned entry stack pointer, a sum of multiples) or the
very condition the source's access put among its conditions of definedness;
the solver is asked only about the rest. Where the binary makes the access
before the source does (a load hoisted out of a loop, a loop unrolled by four),
the source runs on from its loop head until it has made it; and the low bits of
registers that the source's accesses hold aligned are guessed as facts of a
loop head, which the base case and the step check like any other. The paths
run only to choose cut points and guesses (samples, which prove nothing) take
an access whose alignment they do not decide to be aligned, and the trapping
way of an access does not count towards the limit of branches per path (it
ends the path at once).

### A new block of `malloc`, `calloc`, `realloc` or `aligned_alloc`

One alignment the source does not give is the library's: what `malloc`,
`calloc` and `realloc` return is a null pointer or one "suitably aligned so
that it may be assigned to a pointer to any type of object with a fundamental
alignment requirement" (C11 7.22.3p1; C23 adds "and size less than or equal
to the size requested"), and what `aligned_alloc` returns is aligned as asked.
A compiler whose built-ins these functions are relies on it. GCC clears a new
block of eight bytes with one `strd` where the source wrote
`memset(p, 0, 8)`, which promises nothing of `p`, and computes
`(uintptr_t)malloc(n) & 7` as 0:

    data_t *d = malloc(sizeof(data_t));     bl   malloc
    if (!d) Abort("malloc");                cbnz r0, ...
    memset(d, 0, sizeof(data_t));           strd r3, r3, [r4]

That store is not a difference, and it is not proved either. The promise is
the library's, and the allocator is code of the image like any other: nothing
proves that it returns such blocks (which address it returns next is a state
of the program, not something one function shows), and cverif gives a routine
of the image the library's meaning only where its bytes are proved to have it.
So a function is first read without the promise, a difference found so is
read again with it, and a comparison that it settles is reported open, as one
that needs what the library promises of the new object is (the allocation
contracts of [limits.md](limits.md#general)):

    INCONCLUSIVE  make  28 bytes  2 paths  the comparison relies on unverified C library allocation contracts for the alignment of the result of malloc (PROVED under those contracts)

A difference that the promise does not settle is a difference, shown as found
with it (a block of four bytes at an address that is 4 more than a multiple
of 8, not one at an odd address). A function that needs none of it has the
result it had.

The second reading is made where the build makes the promise the compiler's
to take, as for the other meanings of the library's functions (see [A build
that does not say whether it is hosted](#a-build-that-does-not-say-whether-it-is-hosted)):
the function is declared with the library's name, type and external linkage,
the program is hosted (where the name is the library's whoever defines the
function, C11 7.1.3), and the options of the unit of the calling function, and
of every function it is inlined into, leave the built-in on: not
`-ffreestanding`, `-fno-builtin` or `-fno-builtin-malloc` (for any one of the
four, read as for all four). Built so, GCC makes two `str` or a call of
`memset`, which need no alignment, and the function is proved; code that
stores a doubleword there all the same is a MISMATCH. Where nothing says how
the unit was built, the function is verified as a freestanding program's too
and the result names both readings:

    INCONCLUSIVE  make  28 bytes  2 paths  not_sure: where the C library's functions are the compiler's built-ins (a hosted build): the comparison relies on unverified C library allocation contracts for the alignment of the result of malloc (PROVED under those contracts); but where they are not (-ffreestanding or -fno-builtin; say which build it is with -fhosted, -ffreestanding or --options): MISMATCH: binary traps (the access at 0x10012 is at an address that is not a multiple of 4, which faults on every M-profile core) where the source does not

What the second reading takes is the least C11 and C23 promise, as a
condition of the result: it is null, or a multiple of 8 where at least 8
bytes were asked for, of 4 where at least 4, of 2 where at least 2 (`calloc`:
the product of its arguments; `realloc`: its second), and for `aligned_alloc`
a multiple of the alignment asked for where that is a constant power of two.
GCC itself takes 8 for every size, as C11's words allow: a binary that relies
on it for a smaller block is a difference.

An allocation function the program defines is followed into its definition
first, like any other function: where its code gives the alignment (a block
at a fixed aligned address), the caller is proved, on no promise. Where it
does not, the call is read as the library's in the second reading and the
result says `malloc, which the program defines`. A function that only returns
what `malloc` returned is not one of the library's: its callers have the
alignment their own accesses give, no more.

### Initializing a block across another `malloc`

GCC can omit the first word of a zero fill when the caller immediately
overwrites it with the result of another `malloc`
([#296](https://github.com/KarpelesLab/cverif/issues/296)).
For example, after `memset(p, 0, sizeof *p)`, a call in
`p->child = malloc(4)` cannot observe the old value of `p->child` if
the caller still has the only pointer to the block.

The allocator trial tracks one fixed-size block across direct calls to
the hosted `malloc`. It checks that the block exists and that every store
to shared memory is inside it. A store publishing the pointer, an intervening
unknown call or a volatile access prevents this treatment. Each side keeps
its own bytes until they are compared again, for example at return. An
error path that frees the block can discard its contents. The calls and
their arguments still have to match. A comparison that needs these
contracts stays `INCONCLUSIVE` because the allocator remains unverified.

### A private static across `free`

A compiler can keep the value of a file-private pointer in a register
while freeing a node from a queue ([#293](https://github.com/KarpelesLab/cverif/issues/293)).

```c
static struct queue *q;
void init(struct queue *p) { q = p; }

void clear(void) {
    while (q && q->count) {
        struct node *n = q->front;
        q->front = n->next;
        q->count--;
        free(n);
    }
}
```

An ordinary external function could call `init` and change `q`, even
if the program never takes the address of `q`. The first comparison
allows that change. If it finds a difference, cverif can try the
comparison again under the contract of the C library's `free`.
On this reading, each side keeps its own value of `q` across the call.
The contents of the queue that `q` points to can still change. Both sides
must still call `free` with matching arguments and memory.

This reading requires a hosted build with the built-in enabled and a
declaration of `void free(void *)` with external linkage and no definition
in the supplied source. It excludes volatile objects and objects whose
addresses may escape. A comparison that depends on this contract is
`INCONCLUSIVE` because cverif has no independent proof that the linked
allocator obeys it. If the build options are unknown, the report also
gives the result with the built-in disabled.

## Endless loops and functions that do not return

A loop that never ends and does nothing (`for (;;) {}`, the usual body of a
default interrupt handler or a fatal-error routine) ends the path on both
sides: the binary must reach a branch to itself having made the same calls and
the same accesses to volatile objects. Plain stores made on the way in to
memory other code can see (globals, statics, anything reached through a
pointer the function was given) are compared as well: what the binary stores
there must be what the source stores. The program itself never reads that
memory again, so a compiler may drop such a store, and GCC does: a binary
that stores *nothing* where the source stores is accepted, and the result
says `(assuming nothing reads what the source stores before a loop that never
ends)`, since an interrupt handler or a debugger would see the old value.
Stores to the function's own local objects are not compared, even when their
address was given away earlier. A
call to a function declared `noreturn` ends the path in the same way.

That a function does not return is a fact of that function, not of its name
(C11 6.7.4p8: a function declared `_Noreturn` shall not return). A static
function is its own unit's: one that returns is compared after its call though
a static function of another unit has the same name and is declared
`noreturn`. A function with external linkage is one function in every unit,
so what one unit declares holds wherever it is called: declared `noreturn`
where it is called and defined without the attribute in another unit, its
returning is undefined, and the caller's code may have nothing after the call.
The attribute is of the function whose declarator it is written before or
after, or of every function of a declaration that has it among its
specifiers: not of the next declarator of the list, nor of a function that
only has a parameter, a member of its return type or an object declared beside
it that points to a function that does not return. (Where GCC and clang
differ, the reading that compares more is taken: an attribute after the `*`
of a function that returns a pointer to a function is clang's, of the
function pointed to; one on a `typedef` of a function type is GCC's, ignored.)

The C library's `abort`, `exit` and the like need no declaration to end a
path where the call is read as the library's function. A call of one that an
object file leaves to the link is a call of a function of which nothing is
known, after which the source goes on; a hosted compiler takes it for its
built-in and leaves out what follows. A difference found there in a hosted
program is looked at again with the call read as one that does not return: if
it is gone, the result is INCONCLUSIVE (`the binary may rely on what the C
library promises of abort, whose code is not in the input`), and nothing is
proved. In a freestanding program (`-ffreestanding`) it stays a difference.

## One name at several addresses

Function symbols that share an *address* are one piece of code and a call is
compared by the code it reaches, whatever the name at the call site. The
opposite also happens: one *name* at several addresses. The image may hold the
code of a function more than once (a copy per translation unit, a copy the
linker did not fold), and a symbol table written for a stripped image may call
several addresses by the one name. Within one function the source's
`foo(); bar(); foo();` can then be `bl 0xAAAA; bl bar; bl 0xBBBB`, and no
single address for `foo` fits both calls. Nothing has to be chosen:

- **The source defines `foo`.** Every address named `foo` that a short trial
  does not refute as the function is verified against the source on its own.
  The first is listed as `foo`, the others as `foo @ 0xBBBB`, each with its own
  verdict and its bytes in the binary coverage. A call the binary makes to any
  of them is the call the source makes to `foo`, compared as a call (arguments,
  memory, result). The caller's proof then rests on the copy its call
  *reaches*, exactly as it rests on any callee compared as a call: the report
  says `modulo foo @ 0xBBBB: MISMATCH` for the callers whose calls go to a copy
  that is wrong, and not for those that only reach the others.
- **An address named `foo` that is not `foo`** for every argument (code
  specialised for some callers, or simply wrong code) is refuted by the trial
  and is no copy. It gets no verdict of its own; a call to it is followed, on
  both sides, like a call to an inlined function, and the caller is proved or
  not with the code that is really there. A version that only fits the
  constant 5 is fine for the caller that passes 5 and a `MISMATCH` for one
  that reaches it with 3. Where no verified path reaches it at all (another
  file's `static foo`, whose source was not given), none of its bytes is
  proved and it is listed among the binary functions nothing reached, as
  `foo @ 0xBBBB`.
- **The source only declares `foo`.** Calls are compared by name, so several
  addresses under the name are taken for one function. Where they hold the
  same instructions (equal bytes, branches to the same places, literals within
  the code) they are one function, and nothing is assumed. Otherwise the names
  are the only evidence, and every result that compares a call under the name
  says `(assuming the 2 addresses named foo are one function)`, also as
  `"assumes"` in the JSON.
- **Pointers.** The source's `&foo` is one value; the binary may hold the
  address of any copy. Where a comparison comes down to exactly that (the
  source gives one address of `foo`, the binary another), the function is
  `UNSUPPORTED` with that reason: neither proved, since the program could
  compare the two pointers, nor a difference.

Symbol tables (`--symbols`, a link map, an ELF symbol table, the table
`--discover` writes) may list a name any number of times; the sizes are per
address (for what is not handled, see
[limits.md](limits.md#one-name-at-several-addresses)).  (A linker veneer,
`__foo_veneer`, is not a copy: a call to it is a call to `foo`, see [Linker
stubs](#linker-stubs).)

## Functions with the same definition (identical code folding)

GCC folds two functions of a unit whose bodies are the same (`-fipa-icf`, on at
`-O2` and `-Os`): one keeps the code, the other becomes a call or a jump to it,
and callers of the second may call the first directly (`system_exit_fatal`
where the source calls `__fatal_error`). Where calls are compared as calls and
the binary calls another function of the program than the source does, the
call is the source's when the two definitions are the same: the same type,
parameters and locals by type (their names do not matter), the same
attributes, and the same statements over the same objects and callees, string
literals by their contents. The arguments are compared as for the function the
source calls, and the caller's result rests on the verdict of the function the
binary calls, listed under `modulo` like any callee compared as a call (with
the one the source names). Definitions that differ in anything else (another
constant, another literal, another global) are different functions, and such
a call is a difference; so is a call to a function the linker may replace.

Two definitions can also share a single address. For example, Rust can emit
the same instructions for constructors of two different `#[repr(C)]` structs.
Only one definition represents that address when comparing calls. When the
source has followed the other constructor, cverif can retry the caller by
executing the shared instructions and comparing their effects with the
constructor the source used. The address alone proves no agreement between
the bodies. A later call that consumes the result can still be compared as a
call and listed under `modulo`.

## Library routines without source

A division on a core without a divide instruction is a call to `__aeabi_uidiv`; a struct
assignment may be a call to `memcpy`.  The compiler knows what those routines do, and so
does cverif: both sides are held to the meaning of the name (the quotient, the copied
bytes), not to a call the source never wrote.  A result obtained that way rests on the code
the image has under that name really doing that, and that code usually comes from libgcc,
compiler-rt or the C library, with no source at hand.

So each such routine of the image gets a verdict of its own, against what its name promises.
`src/library.rs` states the contracts as a few lines of C each (`n / d`, a loop over bytes
for `memset`), and the routine's machine code is verified against that text like any
function against its source, following whatever other code it calls:

```
PROVED       __aeabi_llsl         24 bytes   1 paths  (library: 64-bit shift left)
PROVED       memset               14 bytes   3 paths  (library: memset)
PROVED       __aeabi_uidiv       268 bytes   1 paths  (library: unsigned 32-bit division)
PROVED       shl64                 8 bytes   1 paths
PROVED       udiv                  8 bytes   1 paths
INCONCLUSIVE fadd                  8 bytes   1 paths  rests on what the run-time routine __aeabi_fadd (no contract its code is proved against) does, whose code is not proved to do it
library unproved: __aeabi_fadd (1052 bytes) (no contract their code is proved against: no result that rests on them is PROVED)
```

* **PROVED**: for every argument the contract covers, the code returns and stores what the
  contract says.  Callers rest on it as on any proved callee, and its bytes count as proved.
* **MISMATCH**: the code does something else, with the arguments that show it.  Every result
  that rests on the name says `modulo NAME: MISMATCH`, and the run fails.
* **anything else**: not verified.  A result that rests on the meaning its call was given
  is then not a proof: a caller that would be `PROVED` is `INCONCLUSIVE`, naming the
  routine (a call of a program's own function is different: both sides call the same code,
  and nothing is assumed of what it does).
* A routine cverif models at call sites but has no contract for (soft-float arithmetic,
  some conversions, the atomic library) is never verified: every result that
  rests on it is `INCONCLUSIVE`, and the routine is listed, with its size.  Nothing is taken
  from a name.

What is proved today: the straight-line routines (64-bit shifts, comparisons, bit counts:
libgcc's `__popcountsi2`, `__paritysi2`, `__paritydi2`, `__ffssi2`, `__ffsdi2`, `__clrsbsi2`,
`__clrsbdi2`, `__clzdi2`, `__ctzdi2` against the built-ins they compute, the counts of zeros
for non-zero arguments only, as the built-ins are undefined for zero and a call of the
routine is too),
the run-time ABI's floating-point comparisons (`__aeabi_fcmplt`, `__aeabi_dcmpeq`, ..., where
the image uses the base calling standard: their texts are C's comparisons, which the model
gives exactly for every input, NaNs included), [conversions from 32-bit and 64-bit
integers to either precision and widening from single to double](floating-point.md),
library functions written as loops over bytes
(the size-optimised C libraries), memory routines whose loops do not pair with a loop over
bytes (below), the 32-bit division routines (below), 64-bit division in Rust's
compiler_builtins and unsigned long division in libgcc (below), and the routine through which GCC calls
into the non-secure state ([below](#calls-into-the-non-secure-state-cmse_nonsecure_call)).  Not proved: soft-float arithmetic and some conversions (the
model keeps their IEEE rounding as functions it knows nothing of, so no code can be proved to
compute them), libgcc's signed 64-bit division, and 64-bit multiplication on cores without
a long multiply.
`strcmp`, `strncmp` and `memcmp` promise only the sign of their result: they are compared
with one conforming implementation, so they can be proved but are never reported as
different on the returned value alone.

### Supplied 64-bit shift helpers

When the program supplies a definition of `__aeabi_llsl`, `__aeabi_llsr`,
`__aeabi_lasr` or their libgcc equivalents, the helper's own verdict
compares the code with that definition. For a shift written as `<<` or
`>>`, cverif executes the linked helper's instructions in the caller's
proof. A helper that always returns zero can agree with its own source
and still make the caller fail. Explicit source calls use the usual
call comparison. A weak binding that the linker can still replace
cannot establish the result of a shift.

### Division routines proved step by step

libgcc's `__udivsi3` and `__divsi3` for cores without a divide instruction (and their
`__aeabi_` entries) are unrolled long division: 32 compare-and-subtract steps, entered at the
first step the dividend needs, with a loop over groups of steps counted by marker bits in the
quotient register.  Comparing that with the quotient is the equivalence of two divider
circuits, beyond the solver; `src/verify/euclid.rs` proves it the way the algorithm is
taught.  After the steps down to level s, the remainder register holds `X = N - M 2^s` with
`X >> s < D`, and the quotient register the bits Q so far, with `M = Q D`.  The code is cut
where its paths join, and from each cut the remainder and the quotient are unknowns that
only these facts describe; every path to the next cut is proved, for every such value, to be
a step of long division (the new quotient bit c, `X' = X - c D 2^(s-1)`, still below the
divisor at the new level), which keeps `M = Q D` by arithmetic.  At a return, the value
returned has the last bits of the quotient, and the remainder `X - c D` is below D: the
division theorem then makes them the quotient and the remainder of N by D.  The signed forms
are the unsigned division of the magnitudes, with the signs C gives the quotient and the
remainder.  The proof covers every nonzero divisor.  For `INT_MIN / -1` it requires the
wrapping quotient `INT_MIN` and remainder zero, so it also covers builds with `-fwrapv`.
The routine may touch no memory but its own stack.  A routine that is wrong for one divisor,
subtracts at a wrong shift or drops a quotient bit is not proved, and nor is any caller.
The proof is made in a constant-time run as well: it is of the value returned, which is what
a caller's result rests on; a caller's constant-time claim never rests on a division
routine's, since the operands of a division helper must be public at every call.

A routine may also divide by calling one that does: a wrapper that refuses a zero divisor,
calls `__udivsi3` and computes the remainder from the quotient.  Such a routine is run with
the contract's domain as path condition, and each of its calls is taken for the division only
where the divisor it passes is one the contract covers and the code the call reaches is itself
proved to divide (two levels of such calls at most); the wrapper then has to return the
quotient (and the remainder) like any division routine.

No name decides anything here.  Where the binary calls a routine the source does not call, on
a path where the source divides (`/` or `%`), the code at the call's address is tried against
the division contract whatever its name (`__aeabi_uidivmod`, `udivmod_guarded`, a local label):
proved, the call is the source's division (and where only the quotient is proved, a
difference found later is not claimed, since the binary may read the remainder register);
not proved, the function is `INCONCLUSIVE` naming the routine; and it is a `MISMATCH` only
where the routine is shown to compute something else (run on a few dividends and divisors,
it returns another quotient or stores to memory).

Supplying a C definition of a runtime divider gives it a separate check against its
source.  When the compiler emits a call for `/` or `%`, cverif independently proves the
arithmetic contract at the linked address.  An explicit source call still compares as
a call.  An unresolved helper in an object file supplies no code to check.

### 64-bit division routines

`__aeabi_uldivmod` and `__aeabi_ldivmod` are proved by their code against the 64-bit division
contract: for every dividend in r1:r0 and every non-zero divisor in r3:r2 (and not
`INT64_MIN / -1` for the signed one) they return the quotient in r1:r0 and the remainder in
r3:r2 as C's `/` and `%` give them, keep r4-r11 and the stack pointer, and touch no memory
but their own frame and read-only data.  The code (with the routines it calls) is run with
every input unknown; each state carries what the division so far is, `n * 2^s = Q * d + X`,
and a path from one state to the next must carry that relation, which is checked as an
identity of polynomials (the products a quotient digit makes with the divisor are the same
on both sides, so no multiplier circuit is needed).  Loops are proved by induction over
invariants guessed from one iteration: the divisor shifted right with a one-bit mask
(compiler_builtins' `u64_div_rem`), or the dividend shifted left with the quotient bits in
the same registers (libgcc without a divide instruction).  On such paths the solver proves
the remainder below the divisor.  Signed division is proved case by case of the signs, on the
magnitudes (a negative dividend is two cases: `INT64_MIN`, whose magnitude is 2^63, and the
others), each case with a budget of its own.

For libgcc's unsigned long division on ARMv7-M, cverif can also prove a path directly
from entry to return by reconstructing each 16-bit quotient digit.  The routine shifts
both operands until the leading word of the divisor has its top bit set.  Dividing by
the top half of that word gives a digit estimate that needs at most two corrections.
For a two-word divisor the product with its low word can require one further correction
to the quotient.  The arithmetic bounds are in `src/verify/div64/digits.rs`.  Each
correction must follow from the path conditions, and the resulting quotient and
remainder must match all four words returned by the code.  The frame and register
checks still apply.

This proves the unsigned libgcc routine in the OneKey Classic 1S 3.21.0 image as well
as the corresponding routine built with GCC 16.  Both routines in Rust's compiler_builtins
for thumbv7em are proved (the Trezor Safe 3 bootloader).  The signed one takes some two
million work units, once per image.  Libgcc's signed routine and the ARMv6-M
shift-and-subtract loop reached by many paths through `__clzdi2` remain unproved.
A caller of a routine that remains unproved is `INCONCLUSIVE`, naming it.  A routine
not proved is not tried again in the same run, nor in the same process for
another image where the same code (every instruction reached, and the bytes around them where
constants are read, the same relative to the entry) is linked at another address: a failure is
kept, never a proof.  The attempt is bounded by a budget of work (some three times what the
proved routine takes), so that a routine that cannot be proved costs seconds, not minutes.
As for 32-bit division, a call the source does not make, on a path where the source
divides 64-bit values, is the source's division where the routine it reaches (whatever its
name) is proved to meet the contract.

A routine the program defines itself (its own `memcpy`) is verified against its own source
like any function; whether it does what the library function does is a separate question,
answered by its source against a plain implementation, or by its code against the contract
(see the `library:` line of the summary).  Until it is answered, a result that compared
calls of it as the library's is not established (`INCONCLUSIVE`, "rests on the library's
meaning for a function the program defines").

### Memory routines proved against their contracts

`memcpy`, `memmove`, `memset`, their run-time ABI forms (`__aeabi_memcpy4`,
`__aeabi_memclr`, ...) and `strlen` a word at a time (MicroPython's `string0.c`, newlib's
wrappers that call them, and newlib's own routines for every M-profile core: the C ones for
ARMv6-M, the assembly `memcpy` copying 64 bytes an iteration, the `strlen` that tests a word
with `(x - 0x01010101) & ~x & 0x80808080` or a doubleword with UADD8 and SEL) are proved by
their code, at the address the binary calls, against a contract that states what a caller
observes (`src/verify/qualify.rs`): the value returned, every byte of memory afterwards (the
copy, the fill, nothing for `strlen`), the registers the callee keeps, and which memory it
may touch at all: stores only into the destination block; loads only of bytes in an aligned
word that holds a byte of the source block (for `strlen`, in an aligned 8-byte block that
holds a byte of the string, its terminator included, so that a word or doubleword read past
the terminator is allowed and nothing past it is: no protection region of an M-profile core
is smaller than 32 bytes).  The code is run from its entry with every input unknown, and
each loop is proved by induction over an invariant whose iteration count is unknown: the
registers a step moves by a constant, the range of the destination given its final contents
so far, and facts (a pointer does not pass an end, or has room for another iteration, and
stays aligned; every byte of the string before it is non-zero; a word loaded ahead of its
test is what memory holds there) kept only where they hold at the first arrival and after
any step.  The arrivals at a loop (an aligned start and the unaligned ones, the exits of an
unrolled loop into the next) are proved together where they can be, each checked to be the
invariant's first state; a first iteration unlike the others (a first word read with the
bytes before the string masked) is run as it is.  A routine that stores one byte more, gets
one length wrong, or reads a word past the string is not proved, and neither is what rests
on it.  The outcome is kept in the cache (`--cache`), under a key that covers the tool, the
whole image, the routine's address and the contracts.  The name only says which contract to try; one routine
with several names is proved against the contract of each (the plain `__aeabi_memcpy` for
`__aeabi_memcpy4` at the same address).

`strchr` and `memchr` a word at a time (newlib's C routines, which test each word for the
terminator and for the character with the same trick) are proved the same way against what
C11 says of them: `strchr` returns the first byte of the string, its terminator included,
that is the character (the low byte of `c`), or a null pointer where none is; `memchr` the
first such byte of the `n` bytes, or a null pointer, and is read as C reads it, byte by
byte until the first match, so that `n` may reach past the object where a match comes
first.  Both may load what `strlen` may (for `memchr`, bytes in the aligned 8-byte blocks of
the bytes C reads), and store nothing.  Their byte loops are run as they are where they end
within a word (up to a word boundary, or within the word the word loop stopped at), and the
pointer a word loop leaves is restated as the string plus a fresh unknown offset, with what
is proved of it (aligned, less than a doubleword on, not past the terminator, the match or
the end of the block, every byte before it not the character, a count of bytes left
restated as `n` minus the offset), which keeps the questions about the bytes after it
small.  So newlib's `memchr` for ARMv7E-M (a byte loop up to a doubleword boundary, then a
doubleword at a time with UADD8 and SEL, then the bytes left) is proved too.  `strrchr` is
proved against what C11 says of it (the last byte of the string, its terminator included,
that is the character, or a null pointer) where its code searches by calling a `strchr`:
each call is of code proved to meet `strchr`'s contract, made on a part of the string, and
is taken for what that contract says it returns; the loop around the calls keeps the last
match and starts the next search after it (newlib's `strrchr`).  A `strchr` that returns
the byte after the one found, runs past the terminator, compares the wrong byte, skips the
character in its first bytes, or reads a word past the one it stops at, is not proved; nor
is a doubleword `memchr` that returns the wrong byte of the doubleword, takes SEL's
operands the wrong way round, or reads past the bytes it may; nor a `strrchr` that starts
the next search two bytes on, keeps or returns the wrong register, searches for the
character zero past the terminator, or calls a `strchr` that is not proved.

A copy or a fill that is not proved for every block, because its code accesses a block a
halfword or a word at a time and would trap where the block is not aligned (Rust's
`compiler_builtins` gives `__aeabi_memclr4` and `__aeabi_memcpy4` as `STM` / `LDM` loops), is
tried again with a precondition: blocks aligned to 2, then 4, then 8 bytes.  The first one
it is proved under is reported with the routine ("for blocks aligned to 4 bytes").  The
name gives no alignment: that the run-time ABI promises the `4` forms word-aligned blocks is
a promise of their callers, and it is checked at every call instead.  Each call the binary
makes of a library routine records the alignment its block arguments are proved to have on
that path (from the address's low bits, or implied by the path and by the source's
definedness conditions that hold at the call: an object of the program, a pointer the
source accesses an `int` through before the call; not an access the source makes after a
point where the program may stop, which cannot excuse a trap before it).  A result that
rests on a routine proved only for aligned blocks is `PROVED` only where every one of its
calls is proved to pass such blocks, and `INCONCLUSIVE` otherwise (a pointer parameter only
passed on is not known to be aligned: C lets a pointer converted from an integer be
misaligned).

A routine whose symbol is only a jump to the function that does the work (Rust's
`compiler_builtins` gives its C names as weak wrappers that tail-jump to the mangled routines)
is proved through the jump: its comparison with the library's text looks for its loops in
the functions it jumps to too.  A loop whose iteration decides nothing about the inputs (its
control is constants, as `compiler_builtins`' `memset` widening its fill byte to a word in a
loop) is run iteration by iteration where an invariant would forget what it computes.
`compiler_builtins`' `memcpy` for a source misaligned in its word builds the first partial
word in a stack buffer, then stores each destination word as the last source word loaded
shifted right by 8, 16 or 24 bits ORed with the next one shifted left by the rest: its loop
is proved with the fact that the register holding the last word, shifted by the amount the
loop keeps, is the source word where the moving pointer points shifted the same way (the
bytes the next store uses are the source's, whatever the buffer left in the others).
For unrolled Thumb implementations that copy two or four words in an
iteration, the verifier groups arrivals with identical stack contents. It
tracks the common alignment offset of the stores and proves how many bytes
must remain at the loop head. A shifted copy needs enough input for the next
word as well. The register and memory checks still cover each way out of
the loop, including a partial last iteration.

Rust's `__aeabi_memmove4` and `__aeabi_memmove8` can reach the proof limit
on paths that shift misaligned source words. In that case the verifier
retries with both blocks aligned to four bytes and checks this condition
at every call. A backward move can copy a few trailing bytes first, then
subtract that byte count from both end pointers in its unrolled word loop.
The proof tracks the low end of the copied range and checks each step
against the original source bytes, including where the blocks overlap.

The Thumbv6-M loop keeps a source pointer in its stack frame. For an
initialized word at a fixed, aligned offset in the frame the verifier can
propose a constant change per iteration. It checks the initial value at each
arrival and the predicted new value on every path back to the loop head.
A temporary word can instead hold any value. After restoring these words
in the symbolic model, the remaining frame must match exactly. Accesses
outside the frame and changes to saved registers still undergo the usual
checks.

`strncpy` is proved against its contract where the comparison with the library's text does
not settle it (newlib-nano's byte loop, the Trezor bootloader's): every byte of `[d, d + n)`
is the source's before `Z` and zero from there, where `Z` is the offset of the source's
terminator or `n`, whichever is less.  `Z` is an unknown that the domain says is at most
`n`, holds a zero where it is below `n`, and has only non-zero bytes before it (a statement
about every byte, used only at the bytes the code loads and at the byte the memory goal is
about); the code may read only bytes in the aligned 8-byte block of a byte C reads (the
string to its terminator, at most `n` bytes), and store only into `[d, d + n)`.  A loop's
range of the destination is either within what is copied or reaches into the padding (two
invariants, each proved or not).  newlib's version that copies a word at a time is not
proved within the work allowed yet (the solver's questions about its three loops in a row).

The name only proposes which contract to check; the meaning is given to a call only where it
reaches code that is checked against it, and every meaning counts: a value computed for the
call, what it writes and does not write (a pure function called again, a copy that leaves
the rest of memory alone, a fill of a range), the byte of a character argument, that it does
not return, a loop of the source taken for it, an entry point standing for another function
(`strcpy` for `sprintf(d, "%s", s)`), and, for a constant-time caller, that its time does not
depend on the bytes it copies (the memory routine's code is checked as constant time for
them).  A fortified call (`__memcpy_chk`) and a switch dispatcher (`__gnu_thumb1_case_uqi`)
are not given a meaning at all: their code runs on the caller's path.  An object file that is
not linked has no code for the routines it calls: a call of one is a call of an external
function, compared with the source's call of it (the same callee, the same arguments), which
is all an object file says.  A binary that leaves to such a call something the source does
itself (a copy, a division) is `UNSUPPORTED`; a difference found where the binary may rely
on what the library promises of a function whose code is not there is shown only if it
stands with those promises (`INCONCLUSIVE` otherwise).  So is one found next to a
freestanding program's ordinary call of such a function (`-ffreestanding` recorded or
given), which is given none of the library's meaning, code or not: what the call reaches may
have it, and the compiler may rely on it.  (A call written `__builtin_NAME` is the library's
function in a freestanding program too.)  Link the image with its libraries to have their routines
checked.

In a freestanding program, GCC can turn `int data[8] = {0};` into a call to
the program's own `memset`. When that happens, cverif follows the linked
implementation in the caller. This also applies to compiler-generated copies
using `memcpy` or `memmove`. Any extra effect, such as incrementing a volatile
counter, must agree with the caller's source even if the routine itself
matches its definition. An explicit `memset` next to an initializer is
compared as a call first, since it may fill a different local.

Thumb-1 `switch` dispatchers have no contract to state as C, because they jump into their
caller. ARM Compiler 5 (armcc) puts the value in r3 and calls `__ARM_common_switch8` (or a
sibling: any `__ARM_common_switch*`). The call is followed instead: the helper's
instructions run on the caller's path, like the rest of the caller. That includes saving and
restoring its scratch registers, reading the count and the entry from the table after the
call, its bound check and its jump. The name only says that the call is followed. What the
dispatch does comes from the code in the image. If the helper picks the wrong entry or the
wrong default, or leaves a register changed, the caller is a `MISMATCH` (or, for a jump into
bytes that are not code, `UNSUPPORTED`). Nothing is assumed about the table's layout, and the
helper's bytes count as proved with the caller. libgcc's `__gnu_thumb1_case_*` dispatchers
(GCC at `-Os`) are followed the same way. The dispatcher is the code at the address the call
reaches, wherever it comes from: libgcc's archive, or the program's own definition (a naked
C function, an assembly file), which is also verified on its own against its source. An
object file that is not linked has no code for the dispatcher: nothing says where the call
continues, and the caller is `UNSUPPORTED`.

## Relocatable objects: two placements

A relocatable object (`.o`) does not say where its sections will be: cverif
places them itself. A value of the object is an address of something the
linker places only if a relocation computes it (`R_ARM_ABS32` in a literal pool
or in `.data`, `R_ARM_THM_MOVW_ABS_NC`/`R_ARM_THM_MOVT_ABS`, `R_ARM_THM_CALL`
for a `bl`, ...), or if it is relative to the program counter with the place and
the target in one section (that distance is fixed, and the assembler resolves it
without a relocation). Anything absolute, and anything relative to the program
counter across sections or to an undefined symbol, needs a relocation.

A constant that no relocation computes stays what it is wherever the sections
go, so in any one placement it may equal a symbol's address by chance: a literal
`0x10038` where the source loads `=table`, a `bl` whose offset happens to reach a
function of another section, a `movw` or `movt` half with no relocation, a pointer
in `.data` with none. Such an object is wrong once linked. cverif therefore
verifies a relocatable object twice, with every section and every undefined
symbol's slot moved, in the second placement, by an amount of its own (all
different, at least 64 KiB and never a multiple of 64 KiB, so that each half of
an address moves too), every relocation applied anew. A value relocations
compute moves with its target, as the source's address does; a constant does
not, and a value relative to the program counter across sections moves by the
wrong amount. Each function's result is the worse of the two, and a source point
or code byte counts as proved only where both runs prove it. A result that the
second placement found says so ("with the sections of the object placed
elsewhere"), and its addresses are that placement's.

What two placements cannot tell apart is code that tests where it was placed
(compares an address a relocation gives with a constant) and behaves as the
source does only in these two placements. A linked image has its addresses
fixed and is verified once.

## Relocatable objects: undefined weak symbols

An object refers to a symbol it declares weak and does not define
(`extern void hook(void) __attribute__((weak));`) through relocations, like any
other undefined symbol, and its symbol table says that the reference is weak
(`STB_WEAK`). The link need not find a definition for it: where nothing defines
the symbol, its address is zero, and code tests that (`if (hook) hook();`).
The object does not say which it will be. cverif gives every undefined symbol
a slot of its own, at an address that is not zero, which is the object as a
link that defines the symbol has it: what the code does for a null address
would never run, and a binary that differs from the source there would be
proved.

So an object that refers to undefined weak symbols is verified once more for
each way a link may leave some of them undefined, in both placements of its
sections: with one such symbol twice, with two of them four times, and so on up
to four symbols. Where the symbol is left undefined, an absolute relocation
against it (`R_ARM_ABS32`, `R_ARM_TARGET1`, `R_ARM_THM_MOVW_ABS_NC`,
`R_ARM_THM_MOVT_ABS`) is applied for the address zero, as GNU ld and lld do,
and the source's address of the function or object is a null pointer: the
source takes the path its test of the address gives. A branch to such a symbol
is the linker's choice (GNU ld makes the `bl` a `nop.w`, lld a `bl` to the next
instruction, which changes `lr`), so it is left a call of the function: the
machine code may only reach it where the source calls the function too, which
is undefined behaviour with a null address, and then it does not matter what
the linker made of the instruction. Each function's result is the worst of
them all, and says which one it comes from ("where the link leaves `hook`
undefined"); a source point or a code byte counts as proved where one of them
proves it and the function is proved in all, since each takes its own path
through the same code.

The symbols that make cases are those something depends on: one whose address
a relocation of a loaded section applies or branches to, and one the source has
a function or an object of, whose address is then the symbol table's (the
loader's slot, or null where the link leaves it undefined). A symbol the table
binds weakly that only an `R_ARM_NONE` names (a relocation that applies
nothing), or only a section that is not loaded, and that the source does not
name, leaves the object's bytes and the source the same in every link: it makes
no case and does not count.

An object that refers to more than four such symbols, or has a
relocation against one that is neither absolute nor a branch, is not verified
for every link: none of its functions is proved, and the reason says so. The
linked image has every address fixed.

What the cases cost. Each case is the object verified again, every function of
it: sixteen times in two placements with four symbols. Most functions have
nothing to do with the symbols, and are the same function in every case. With
a proof cache (`--cache DIR`) such a function is verified once in each
placement and its result is taken from the cache for the other cases: the
cache's key says which symbols the link leaves undefined of each function and
object the key reaches, not of the image as a whole. A case changes three
things, and a key holds each where the function's proof can depend on it:

- the source's address of a symbol left undefined, which a proof uses only of
  a function or object that the function's source reaches (the functions it
  may run, the objects they name, what the initial contents of those name;
  the whole program for a function that calls through a pointer): each of
  them says in the key whether the link leaves it undefined;
- the bytes at the places of the absolute relocations against it, applied for
  the address zero: bytes of the image like any other, in the key wherever the
  proof may read them (the code of the functions this one's code reaches, and
  every byte that is not the code of a function, so a table of addresses in
  the data makes every key differ);
- for an object, where it is: a link that leaves it undefined has no place for
  it, so the symbol table and the addresses after it differ, and with them
  every key. Only cases that differ in weak functions share results.

A branch to such a symbol is the same bytes in every case, and what it is
compared with is the source's call, whose function the key names. So code
that calls `hook` without testing its address, which differs from the source
only where the link leaves `hook` undefined, has two keys though its bytes are
one. On an object of twenty functions of which two test the addresses of four
weak functions, a run with a cold cache verifies 100 function placements
instead of 640 (18 once and 2 sixteen times, in two placements) and takes a
third of the time. Without a cache every case is verified whole, as before.

## Relocatable objects: weak definitions

An object may also define a function under a weak symbol
(`__attribute__((weak)) void hook(void) { ... }`, or `copy` a weak alias of
`my_copy`). The link keeps that definition only where no other object defines
the symbol: a call by it may reach other code in the program that is finally
linked, and the object does not say which. So nothing is taken from the
definition for such a call, and the definition is verified against its source
on its own, as the code a link that keeps it has.

Which call is one by a weak symbol is what its relocation says, and nothing
else: the branch whose relocation names a function symbol the file defines and
binds `STB_WEAK`. The address does not tell: `copy`, a weak alias, is where
`my_copy` is as the object is laid out, and a call of `my_copy` itself (a
relocation against that symbol, or none) reaches that code in every link.

- A call by a weak symbol is compared as a call of that symbol's function,
  with the source's call by that name. It is never followed into the
  definition the object has, and nothing that definition does is used for it
  (the value it returns, the registers it keeps, that it changes nothing). The
  result rests on that definition for the links that keep it (`modulo
  my_copy: PROVED`), as on any callee compared as a call.
- The call the object binds to `copy` is not the source's call of `my_copy`,
  nor the other way round: a link that brings another `copy` makes them two
  functions, so each is a difference (`binary calls copy, which the source
  does not call at this point`).
- Code that needs what the definition does is not proved: a function that
  returns the value of its call of `copy` where the source returns its own
  argument differs wherever another `copy` returns something else, and is
  reported as it is with a function the object does not define. A result that
  is not a proof, of code that calls by a weak symbol, says so: `(a call of
  `copy` is not followed: a weak symbol of the object file, behind which the
  link may put other code)`.
- A call of a compiler's built-in, or a hosted program's call of a library
  function, that reaches a weak symbol (a weak `memcpy` of the program's, or a
  `my_copy` by a weak alias `memcpy`) is read as a call on both sides, like the
  call of a `memcpy` the object does not define, and the result also rests on
  the definition being the library's function, which is what the source's call
  means where the link keeps it: `PROVED` with a definition proved to be
  `memcpy`, `INCONCLUSIVE` (`rests on the library's meaning for a function the
  program defines`) with one that copies a byte less, for the definition and
  for the alias alike. Where the binary relies on what the library promises of
  the call (it returns the call's value for the destination, or calls
  `memcpy` for a structure assignment the source makes itself), the result is
  `INCONCLUSIVE` (`the binary may rely on what the C library promises of
  memcpy, whose code the link may replace (a weak symbol of the object
  file)` in a hosted program), right or wrong the definition: the same code
  calling a `memcpy` the object binds for good is `PROVED`.
- A piece of code that only jumps by a weak symbol is no
  [linker stub](#linker-stubs): it has no fixed target before the link.

In the linked image every binding is final: the weak definition that stayed is
the function, followed and relied on like any other.

What this does not cover: a call through a pointer that a relocation against
a weak symbol formed (a literal of `-mlong-calls` code, an entry of a table)
is taken to the definition's address as the object is laid out, like a call of
the function by its own name; and a call by a symbol that is not weak of a
definition that is (`also_add` an alias of a weak `add`) is compared as a call
of the weak one. See [limits.md](limits.md).

## Linker stubs

Where a call instruction cannot reach its target the linker puts a stub in between
(`__f_veneer`: load the address, jump).  A call to a stub is a call to its target.  What
makes a piece of code a stub is what it does, not what it is called: run with every
register unknown, it reaches without a choice a jump to one fixed address, having changed
nothing but `ip` (which the procedure call standard reserves for exactly this) and a
scratch slot below the stack pointer.  Stubs proved to be that are followed through at
every call, counted (`linker stubs: 3`), and their bytes are proved bytes.

The fixed address is normally code of the image. It may also be a function of another
image that an absolute function symbol of this one names: a non-secure image linked against
the import library of a separately linked secure image (`--cmse-implib`, `--out-implib`)
has a symbol for each secure gateway (`smcall_invoke` at `0x0c05ee89`), and calls the
gateways out of reach through veneers (`__smcall_invoke_veneer: ldr.w pc, [pc]; .word
0x0c05ee89`). Such a call is a call to the function the symbol names, as is a direct call
to that address; the match is by address, never by the veneer's name, and a veneer whose
address no symbol names is no stub.

Code of the same shape is also a function of its own when the symbol at its address has
external linkage: in an image linked with Rust, `memcpy` and `memset` are weak wrappers
that jump to compiler_builtins' `_RNv...3mem6memcpy` and `...6memset`, and newlib's
`explicit_bzero` jumps to `bzero`. A call to one is the call of that symbol, the one the
source names, as well as a call to where it goes; with no call of either name in the source
at that point, a library function's name is taken (the `memset` a compiler calls for
`T x[1] = {0}`). The library function is then verified under its name, its code followed
through the wrapper. When rust-lld makes a copy wrapper local, a Rust caller
can still use its contract if the called symbol has one address and the verifier
proves the wrapper and the code it jumps to. A linker's own stubs keep their
target's name. A call to another function than the source's, through a wrapper or not, is still a
difference, and a wrapper that goes to a routine doing something else makes the library
function under its name a `MISMATCH`.

## Code in writable memory (RAM functions)

A function the linker script places in memory that is both writable and
executable (`.ramfunc` in `.data` or `.relocate`, copied to SRAM by the startup
code so that it can run while flash is being erased) is verified like any
other, from the bytes the image gives for its address. What the image says of
such memory is what it holds when the program is loaded, not what it holds when
the function runs: the program can write there. So the result names what it
rests on, `code in writable memory, with the constants of its literal pools, is
what the image loads there when it runs (nothing has written it)`, for every
function proved along code held there: the RAM function itself, a function
that calls through a linker stub held there, and one whose callee's code there
is followed.

Under that one condition two things are read from the image: the instructions,
and the constants of the function's own literal pool (`ldr r0, =0x12345678`,
the address of a variable or of a peripheral), which the compiler puts after
the instructions as part of the same function. A pool word is one that lies
inside the extent the symbol table gives the function that is running, in data
a `$d` mapping symbol marks, and that the path has not stored to. Nothing else
of that memory is taken from the image: the program's variables in the same
section, which the same `$d` covers, and the pool of another function have
unknown contents, as in any writable memory. A pool word that is not what the
source needs is a `MISMATCH` like a wrong instruction.

A caller in flash that reaches the RAM function through a stub in flash is
compared with it call for call and rests on the callee's own verdict, as for
any call. Its own result carries the note only where its proof looked at the
callee's code as well: a caller that keeps a value in a register the callee's
code is seen not to change, for instance.

A section the image does not mark writable is read as constant wherever it is
placed: `.relocate` with code only is `AX` even where the linker script puts it
in RAM, and code there carries no note.

## Calls into the non-secure state (`cmse_nonsecure_call`)

On an ARMv8-M core with the security extension, secure code calls the non-secure side
through a pointer to a function type with `__attribute__((cmse_nonsecure_call))`. GCC
makes such a call through libgcc's `__gnu_cmse_nonsecure_call`: the caller puts the target
in r4 with bit 0 cleared (which `BLXNS` reads as "enter the non-secure state"), the
arguments in r0-r3 and the target in each argument register it does not use. That call is
the source's call through the pointer: its target is compared with the pointer's value with
bit 0 cleared, its arguments and result as for any call through a pointer. What the helper
does is not taken from its name: its code is proved (`Contract::NsCall` in
`src/verify/qualify.rs`) to make exactly one `BLXNS` of the address in r4, with r0-r3 as the
caller passed them and every other register the non-secure code can read (r5-r12, the
flags, and the floating-point registers where there is a unit) holding a constant or the
target's address, and to return that call's r0-r1 with r4-r11 and the stack pointer as they
were. The call itself is one through a pointer, whose callee keeps r4-r11 and the stack
pointer as every callee does in cverif (GCC relies on r4 where it calls through the same
pointer again). `VLSTM` and `VLLDM` do nothing without a floating-point unit, and with one
save and clear the secure floating-point registers around the call and bring them back. The
results that call through the helper rest on that proof (`modulo __gnu_cmse_nonsecure_call:
PROVED`); a helper that leaves a register holding the caller's data, changes an argument or
loses a register it must keep is not proved, and nothing calling through it is. Without the
helper's code (an object not linked) such a call is not verified. A binary that makes an
ordinary call where the source makes a non-secure one (or the reverse), keeps bit 0 of the
target, or leaves an unused argument
register holding anything but the target or a constant (the secure caller's data, handed
to the non-secure side) differs. The attribute applies where GCC applies it: to the
function type of a typedef, inside the declarator of a pointer
(`void (*__attribute__((cmse_nonsecure_call)) f)(void)`), and in the declaration of a
typedef, an object or a type name of a pointer type to the function type pointed to
(`typedef __attribute__((cmse_nonsecure_call)) cb_t ns_cb_t;` where `cb_t` is a pointer to a
function type); not among the declaration specifiers of a parameter or a structure member,
where GCC ignores it (with a warning).

## Start-up code: a loop in the source, a library call in the binary

The reset handler copies `.data` from flash and clears `.bss`, as two loops over symbols of
the linker script.  At `-O2` the compiler replaces the loops by calls to `memcpy` and
`memset`; other start-up code is written with the calls and compiled to loops.  Both are the
same stores, and in a linked image the bounds are numbers: a `memset` or `memcpy` on a block
whose address and length are constants of the image (and whose source address is, for a
copy) is carried out as its stores on either side, up to 64 KB, where a block at an unknown
address stops at 1 KB.  The loop on the other side runs its iterations, each with a constant
condition, and the two memories are compared where they are next observed (the call to
`main`).  MicroPython's `Reset_Handler` at `-O2` is proved that way, in 55 ms. Its limits are in [limits.md](limits.md#start-up-code).

## Initialisers and copies made calls, or not

A local initialised with `= {0}` or from a constant (`Features msg =
Features_init_default`) is a list of stores in the source. GCC clears a large
one with a call to `memset`, copies a template with `memcpy`, and expands a
short one inline. Both are the same stores: a library `memset`, `memcpy` or
`memmove` into the function's own frame is carried out as its stores up to 64
KB (the source stores as many bytes itself), and compared where the local is
next observed. The other way round, the source carries out a `memcpy` of a
known length as its stores, and GCC may call the library for it anyway (a
6-byte copy to an odd address at `-Os` on a core without unaligned accesses):
a binary's call of the same name with the same constant length, made before
the source's next event, is taken as that copy even when the source's next
event is a `memcpy` too. The same holds for a local the source clears with
`= {0}` where its next event is a `memset` of its own (of a variable-length
array, #87), or fills with a constant byte (clang's fill under
`-ftrivial-auto-var-init=pattern`): a binary call of `memset`, `__aeabi_memset`
or `__aeabi_memclr` of the local's size is taken as the clearing, the next one as
the source's call. Likewise for GCC's fill under `-ftrivial-auto-var-init=` of a
fixed-size local the source leaves uninitialised (#91): a binary call of `memset`
of its size, made after the function is entered where the source's next event is
a `memset`, is taken as that fill. Which call is taken for which decides only
what is compared: the routine's effect is applied to the binary either way, and
the bytes it writes are compared where they are next observed (a local the
source has given a value, filled again, differs).

## Functions that return twice

A call to `setjmp`, `_setjmp`, `sigsetjmp`,
`vfork`, MicroPython's `nlr_push`, or any function declared
`__attribute__((returns_twice))` is proved as an ordinary call, which covers
its first return. The second return resumes the same code with the same
callee-saved registers and stack pointer (the contract of the routine), with
memory that the proofs of the intervening code show to be equal on both sides,
and with non-volatile locals that C leaves indeterminate if they were modified
in between. The jump back does not restore the binary's stack frame.

For each frame slot read before being written after a possibly nonzero
return, cverif checks whether any path overwrites the slot or releases it
to a later callee that could jump back. A conflict makes the function
`INCONCLUSIVE` and removes its paths from coverage. A loop proof also counts
the slots its invariant constrains as reads at the loop head. A store just
before the loop head can matter even when the next call is inside the loop.

Two cases allow a slot to change. An object already reachable by the callee
at the original call has matching contents on both sides. Handing out the
address of a local later cannot justify an earlier read of the same slot.
For a local such as a `volatile` counter, cverif can also prove that a
particular slot holds the local's current value at every call that can jump
back. It then gives both the local and the slot the same unknown value on
the second return. This also works for direct accesses to volatile scalar
members of local structs, including nested members. The qualifier can be
on the member or on its containing struct. Each naturally aligned member
of one, two or four bytes needs a separate frame slot that the callee
cannot reach. A wider load spanning several slots is checked byte by
byte.

Taking the address of any part of the struct, accessing it as a whole,
or using overlapping union members rules out this member tracking. A
volatile local whose last stored value is needed but cannot be tracked
this way makes the result `INCONCLUSIVE`.

When the call is in a function the compiler inlined (`nlr_push` called from a
small wrapper), the same argument is made for the function under verification,
whose frame it is, with one more condition from C11 7.13.2.1p2: the second
return is only defined while the activation that made the call is alive. Once
the source's inlined callee has returned, a jump back is undefined behaviour
and nothing is required of the binary. Until then the frame slots read after
a nonzero return are checked as above.
