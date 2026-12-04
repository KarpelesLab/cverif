# Review: "Breaking Bad: How Compilers Break Constant-Time Implementations"

Moritz Schneider, Daniele Lain, Ivan Puddu, Nicolas Dutly, Srdjan Čapkun (ETH Zurich).
ASIA CCS '25, Hanoi, pp. 1690–1706. DOI [10.1145/3708821.3733909](https://doi.org/10.1145/3708821.3733909);
full text on arXiv as [2410.13489](https://arxiv.org/abs/2410.13489) (v2), which this review used.

This review sets the paper against cverif's constant-time checking (`src/ct.rs`,
[constant-time.md](constant-time.md)).  Every verdict below comes from a run of cverif on Thumb code: the paper's
examples written as C (`tests/corpus/ct_paper.c`), compiled with arm-none-eabi-gcc 16.2 and LLVM
clang 18.1, 19.1, 20.1 and 22.1 for the Cortex-M0, M3, M4 and M7 at every optimisation level (116
builds), and the paper's own machine code transliterated to Thumb-2 (`tests/corpus/ct_paper.s`).

## 1. The paper

**Problem.** Crypto libraries get side-channel resistance mostly by writing "constant-time" C:
no branch, memory index or variable-latency operand that depends on a secret, using masks
(`(x & m) | (y & ~m)`) instead of `if`.  Nothing in C makes a compiler keep that property.  The
paper asks how often today's compilers undo it in real, hardened libraries.

**Threat model.** A local or co-located attacker who observes secret-dependent control flow and
memory addresses (cache, branch predictor, single-stepping attacks such as Nemesis).  Variable
latency instructions (division, multiplication) are explicitly *out* of scope (footnote 2).
Leaks from nonces, plaintexts and the C library (musl) are not traced.

**Technique.** A dynamic, trace-differential tool (Microsurf, built on Qiling/Unicorn) runs each
binary under emulation with randomness fixed, varying only the secret key, records control-flow
and address traces, and reports differences.  It can only find leaks, not prove their absence;
control-flow differences are counted only up to the first divergence and its merge point.

**Scale.** 8 libraries (HACL\*, Libsodium, Botan, BearSSL, BoringSSL, OpenSSL, WolfSSL, MbedTLS),
11 primitives, 6 ISAs (x86-64, i386, armv7, aarch64, RISC-V, MIPS32), GCC 5–13 and LLVM 5–18,
`-O0 -O1 -O2 -O3 -Ofast -Os -Oz`: 6,608 binaries (5,716 built), 44,604 experiments (37,818
completed), about a week of compute.

**Results.** At least one compiler-introduced secret-dependent branch in 429 binaries (7.5%) and
secret-dependent access in 368 (6.4%); 13,341 flagged instances, in 5 of 8 libraries including
formally verified HACL\*.  Every architecture, both compilers and every optimisation level is
affected, the less popular ISAs (MIPS, RISC-V, i386) most; newer compilers more than older ones
(LLVM's InstCombine turns mask arithmetic into `select` from version 12 on).  Disclosed to
BearSSL, BoringSSL, Botan, HACL\* and Libsodium; two fixed.

**Concrete examples** (each with a minimal reproduction):

| # | library, code | what the compiler does |
|---|---|---|
| L1 | cryptocoding `ct_sel`: `(x & mask) \| (y & ~mask)` | (illustration of the idiom) |
| L2 | HACL\* P-256 `cmovznz4`: `mask = ~eq_mask(c, 0); r = (y & mask) \| (x & ~mask)` | LLVM 13–15: armv7/MIPS select the *address* to load (`cmp r0,#0; movne r1,r2; ldr r0,[r1]`, armv7 LLVM 15 -Os); RISC-V/i386 a branch |
| L3 | Botan GHASH key schedule: `(H0 >> 1) ^ (R * (H1 & 1))` | LLVM 15 RISC-V -O2: `beqz` over the xor |
| L4 | Botan `donna128 +=`: `carry = (l < x.l); h += carry` | GCC (MIPS, i386, all levels incl. -O0): branch over the carry addition |
| L5 | BearSSL `check_scalar` (P-256): `c \|= -EQ0(c) & CMP(k[u], N[u])` | recent LLVM on RISC-V: branch |
| L6 | BearSSL `modpow_opt` (i31/i62): `x[i] = (mask1 & y[i]) \| (mask2 & z[i])` | LLVM 15 x86-64 `cmov`, aarch64 `csel` choosing the source address; in i31 a branch over the assignment |
| L7 | BoringSSL `fiat_p256_point_add`: `if (declassify(is_zero(xneq\|yneq) & ~is_zero(z1nz) & ~is_zero(z2nz)))` | LLVM 14/15 on armv7, MIPS, i386: two or more branches, revealing which part of the condition failed |
| §7 | own example: a division whose result a secret flag discards | LLVM x86-64: a branch skipping the division |
| App. | BoringSSL `bn_mul_comba8`/`bn_sqr_comba4/8` | GCC MIPS/RISC-V: branches on carries |
| App. | Botan `hex_decode` (masked character classification) | LLVM 14/15 RISC-V and i386: branches |

The paper classifies the causes as (1) mask arithmetic recognised and turned back into a select
or branch, (2) "arithmetic shortcuts" that skip work (an xor, a carry, a division), and
(3) a compound condition split into several branches.  It concludes that defensive C is brittle
and that the principled defences are certified compilers or *binary-level certification* — "formal
or symbolic tools could prove the absence of secret-dependent operations in binaries" — which is
what cverif does for Cortex-M.

## 2. cverif against the paper

cverif's claim is stronger in kind and narrower in scope: for a function marked `CT`, on every
path of the machine code that the equivalence proof explores, every branch condition, every
load/store address and every operand of an instruction whose latency varies on that core is
proved, by self-composition and a bit-precise prover, to be the same for any two secret inputs
with the same public inputs.  It also covers what the paper leaves out: variable-latency
`UDIV`/`SDIV` and long multiplies (per core), library helpers (`__aeabi_lmul`, division), and
instructions predicated on a secret (`IT` blocks).  It only handles Thumb code of Cortex-M cores.

### 2.1 The paper's machine code, on Thumb (`tests/corpus/ct_paper.s`, Cortex-M3)

Each function computes what its C source says (equivalence proved, so these are not caught as
miscompilations) and leaks as the paper reports:

| paper | Thumb-2 code | cverif |
|---|---|---|
| L2b | `cmp r0,#0; it ne; movne r1,r2; ldr r0,[r1]; str r0,[r3]` | **CT-VIOLATION** "the address of a 4-byte load depends on secrets", witness `cin = 1` vs `0` |
| L3b | `lsls r0,r0,#31; beq 1f; eor r1,r1,#0xE1000000` | **CT-VIOLATION** branch, `h = 0` vs `1` |
| L4 | `adds/adcs` the low half, `bcc 1f; adds; adc` the carry | **CT-VIOLATION** branch `bcc` |
| L6 | `cmp r0,#0; it ne; movne r2,r3` then four `ldr`/`str` from `r2` | **CT-VIOLATION** load address |
| L7 | `orrs r0,r1; bne 1f; cbz r2,1f; cbz r3,1f` | **CT-VIOLATION** branch, `yneq = -1` vs `0` |
| §7 | `lsls r2,r2,#31; bne 1f; udiv r0,r0,r1` | **CT-VIOLATION** branch |
| (L3 predicated) | `lsls r0,r0,#31; it ne; movne r2,r1` (BearSSL `MUX`) | **PROVED [constant time]**: a skipped single-cycle move takes one cycle |

(During the transliteration cverif also rejected one of the hand-written versions as a MISMATCH:
an `ldm`/`stm` copy of four words is wrong when the destination overlaps the source, which C
allows.  The test keeps the word-by-word version.)

### 2.2 The paper's C, compiled for Cortex-M (116 builds, `tests/corpus/ct_paper.c`)

Helpers (`eq_mask`, `EQ`, `CMP`, `constant_time_is_zero_w`, ...) are marked `CT` with `SECRET`
parameters, as a user of cverif must do (see 2.4).  Every function of every build came out
`PROVED [constant time]` or `CT-VIOLATION`; no MISMATCH, INCONCLUSIVE or BOUNDED.  The
violations (gcc = GCC 16.2; clang = LLVM 18, 19, 20, 22 unless noted):

| paper | function | M0 (ARMv6-M) | M3 / M4 / M7 | what the machine code does |
|---|---|---|---|---|
| L1 | `bb_ct_sel` | clang -O1+ | – | `beq` on the bit |
| L2 | `bb_cmovznz1/4`, `bb_cmovznz4_64` | clang -O1+ | **clang -O1+, every version, every core** | exactly the paper's L2b: `cmp r0,#0; it ne; movne r1,r2; ldr r0,[r1]` (clang 18 -Os, M3) |
| L3 | `bb_ghash_precompute` | clang 19/20/22 -O1+ (`ands; beq` over loading 0xE1000000), clang -O0 (`__aeabi_lmul`) | – | the paper's L3b on Thumb |
| L3 | `bb_cond_xor` (32-bit) | clang 19/20/22 -O1+ | – | branch over the xor |
| L4 | `bb_donna128_add` | gcc and clang, **every level incl. -O0** | – | 64-bit `l < x.l` as `cmp; bhi; beq` |
| L4 | `bb_donna128_add_hi` | gcc every level; clang -O0 | – | same |
| L5 | `bb_check_scalar` | clang -O1+ | – | `bcc`/`bcs` on the byte comparison |
| L6 | `bb_ccopy_mask`, `bb_ccopy_mask64` | clang -O1+ | **clang -O1 -O2 -Os -Oz: address select; -O3: `cbz` on the condition choosing one of two unswitched loops** | L6 and the i31 "branch over the assignment" |
| L6 | `bb_ccopy_mask64` | gcc -Os (`__aeabi_lmul`) | **gcc -Os on M3 and M7: `umull` of the 0/1 condition by the secret word** | new: GCC makes `mask & y` a multiplication, variable-latency on M3/M7 (M4: 1 cycle, proved) |
| §7 | `bb_skip_div` | clang -O1+ (branch) | **clang -O1+: `it eq; udiveq r0,r0,r1`** | the paper's division skip, predicated instead of branched |
| BearSSL `MUX` | `bb_mux` | gcc -O1+ (`lsls; bpl`), clang -O1+ | – | |
| hex_decode | `bb_hex_char` | clang -O1+ | – | `bcc` on the range checks |
| L7 mask | `bb_is_nontriv_double` | clang 18 -O1+ | – | |
| L7 | `dc_point_add` (declassified) | clang 18/20/22 -O1+ | **clang 18, 20, 22 -O1+ on every core** | the paper's L7 on Thumb: `orrs r0,r1; bne; cbz r2; cmp r3,#0; it eq; bxeq lr` (clang 22 -O2, M3); gcc and clang 19 make one branch: PROVED |
| comba | `bb_mul_comba2` | every build (`__aeabi_lmul`) | every M3/M7 build (`umull`); M4 proved | not the compiler's doing: a 32×32→64 product is variable-latency on these cores |

gcc 16 leaves every mask idiom of the paper constant time on ARMv7-M except the 64-bit conditional
copy at -Os (the `umull`); on ARMv6-M (no `IT`) it branches only on 64-bit comparisons and on
BearSSL's `MUX`.  clang keeps doing on Thumb what the
paper reports for LLVM 13–15 on other ISAs, in every release from 18 to 22.

### 2.3 Where cverif saves the day

* **Every compiler-introduced leak of the paper that occurs on Thumb is found, with a witness;
  in the 116 builds and the hand-written mutants no leaky function was proved constant time.**  The paper's dynamic tool needs the
  right key pair to observe a divergence; cverif proves independence for all inputs on the paths
  it explores and gives two concrete secrets that differ when it fails.
* **Correctly compiled code is proved, not merely "not observed to leak"**: gcc 16's builds of the
  same C on the M3/M4/M7 are `PROVED [constant time]` except for the two multiplications above, which the paper's method cannot
  establish (its §9 calls for exactly this: "formal or symbolic tools could prove the absence of
  secret-dependent operations in binaries").
* **Leaks outside the paper's model are found**: variable-latency instructions (the paper excludes
  them): `it eq; udiveq` (a division executed or not), GCC's `umull` by a mask, the comba
  multiplications on the M3/M7, `__aeabi_lmul` on the M0.  And the core matters: the same `umull`
  is accepted on the M4, where it takes one cycle.
* **Predication is judged by its timing**: an `IT`-predicated single-cycle move is accepted (the
  M3/M4 tables give a skipped instruction one cycle), a predicated load, division or return is not.
* **The leak is attributed to the compiler**: equivalence is proved first, so a violation is a
  property of correct code; the source line (from DWARF) and the instruction are reported.

### 2.4 Where it does not

* **Scope.** Thumb on Cortex-M only.  The paper's x86-64, i386, aarch64, RISC-V and MIPS findings
  (cmov/csel, RISC-V branches) are out of scope as machine code; their *C patterns* transfer, and
  2.2 shows they leak on Thumb too.
* **Declassified branches (L7) were not expressible** before this round: BoringSSL branches on a
  value it declassifies, and every build, good or bad, was a violation of the source's own branch.
  Fixed (see 4).
* **Annotation burden** (fixed, see 4).  Helpers had to be marked `CT` with `SECRET`
  parameters.  With the helpers unmarked (the first run of this review), every `-O0` build, and
  `-Os` builds where GCC does not inline `ct_in_range`, were violations "argument 1 of the call
  to eq_mask depends on secrets": false alarms, never a wrong PROVED.  Helpers are now checked
  as constant time for what their callers give them.
* **Library helpers are taken to be variable time.** `__aeabi_lmul` on ARMv6-M (a few `muls`) is
  reported without looking at its code.
* **Cost when the loop does not close.** A violation found in the first loop iteration does not
  stop the equivalence proof (a mismatch takes precedence): the hand-written L6 loop took 83–130 s
  until the work limit, and a 4×4 comba multiplication (BoringSSL `bn_mul_comba4` style) ended `BOUNDED` at the
  default work limit in every GCC build for the M4.
* **Microarchitecture.** As documented: caches and predictors are covered only by refusing secret
  addresses and branches; M7/M33 timings are not published and are taken conservatively; the
  "skipped `IT` instruction takes one cycle" rule is an assumption beyond branches and loads.

## 3. Recommendations, by value and effort

| # | improvement | value | effort | status |
|---|---|---|---|---|
| 1 | Declassification (`DECLASSIFY(e)`), so that code like BoringSSL's point addition can be checked and the paper's L7 split branch told from a correct single branch | high: the only paper finding cverif could not express | medium | **done** |
| 2 | The paper's examples as a regression corpus: compiled matrix with exact leak lists for gcc 16 / clang 22, and the paper's machine code as hand-written leaky implementations | high: guards every rule the paper exercises | low | **done** (`tests/ct_paper.rs`) |
| 3 | Infer constant-time callees: a function with a body that a CT function gives secrets to is checked as CT for the parameters that receive them (sound: the caller already rests on the callee's verdict) | medium: removes the -O0/-Os annotation false alarms | medium (needs per-parameter propagation across verification order) | **done** (`--no-ct-callees` for the old behaviour) |
| 4 | Sweep several compiler releases in the tests (LLVM 18–22 are installed here; tests use the `clang` on `PATH` only), e.g. an env var listing extra compilers, checking "decided" for unmeasured ones | medium: the paper's main lesson is that releases differ (clang 19 vs 18/20/22 on L7) | low | future |
| 5 | Verify the timing of library helpers instead of refusing them by name (`__aeabi_lmul`, `__aeabi_uidiv` on v6-M), by running the constant-time check on their code in the image | medium for M0 users | medium | future |
| 6 | Stop the equivalence proof early once a non-provisional violation is found, reporting "CT-VIOLATION (equivalence not established)" | low–medium (speed) | low, but changes the precedence rule | future |
| 7 | Declassification precision: release values across secret source branches (relational matching of the two copies' source paths) and through callees | low | high | future |

## 4. What was implemented

**`DECLASSIFY(e)`** (`include/cverif.h`; `(e)` for a compiler).  The source executor records each
released value with the source's path condition at that point (`__cverif_declassify`, a built-in
of the front end, `src/c/exec.rs`); the checker (`src/ct.rs`, `Checker::declassify`) adds, for
each, the hypothesis `A' -> e = e'` to every independence obligation of the paired binary path.
The soundness argument is written where it is implemented: when `A'` holds, the second copy
follows the source to the same release, so the hypothesis is the policy's own ("runs that release
the same values take the same time"); otherwise nothing is assumed about the pair, so more pairs
are checked, never fewer; extra conjuncts of `A` only weaken the hypothesis.  Calls are never
inside source arms executed as selects, so `A` holds every source decision before the release.
Limitations, in [constant-time.md](constant-time.md#marking-functions-and-secrets): the release is not tied to a moment, a release after a secret source
branch may not suffice (a false alarm, not a wrong proof), callees' releases are not propagated.

Tests, `tests/ct_paper.rs` (corpus `tests/corpus/ct_paper.c`, `tests/corpus/ct_paper.s`):

* `handwritten`: the eight leaky Thumb implementations of 2.1 plus two more for declassification
  are CT-VIOLATION (never MISMATCH): the split branch of L7 *under* `DECLASSIFY`
  (`dc_point_add2`), and an early-exit comparison whose verdict only is declassified
  (`dc_verify_early`).  These are the mutants for the new rule: declassification releases the
  value, not its parts or the position of the first difference.  `bb_mux` (predicated move) and
  `dc_point_add` (one branch on the declassified value) are PROVED constant time; if the release
  were not applied, `dc_point_add` would be a violation.
* `compiled_{gcc,clang}_cortex_m{0,3}`: every function of every level is PROVED constant time or
  a violation; `dc_point_add_nd` (no declassification) always a violation; for GCC 16 and LLVM
  clang 22 the violations are exactly the table in the test.

**Constant-time callees** (recommendation 3; `src/ct.rs` `Checker::call_body`,
`src/verify/ct_hooks.rs` `ct_auto`).  A call in a constant-time function that gives secrets to a
function whose code is in the image no longer needs the callee to be marked: what the call gives
it is recorded per parameter (value secret, memory behind it secret) together with whether the
callee may find secrets in memory (the caller stored one where the callee can read it, or an
earlier call may have), and the callee is then checked as constant time for the union of what all
its callers give it, its own calls in turn, to a fixed point (recursion included).  The caller's
claim rests on the callee's: a violation of the callee is the caller's ("gives secrets to h_l1,
which is not constant time for the secrets its callers give it: ..."), a bounded or unestablished
callee makes the caller `BOUNDED` or `INCONCLUSIVE`, along whole chains.  The report says which
functions were checked for which callers (`[constant time, checked for caller f]`,
`"checked_for"` in the JSON).  Functions whose code is not here (externals, `__aeabi_*`) keep the
old rule.  With the paper's helpers unmarked (`BB_UNMARKED_HELPERS`), every caller of every
`-O0` and `-Os` build, GCC and clang, M0 and M3, gets the verdict it gets with the helpers marked
(`tests/ct_paper.rs`, `unmarked_helpers_*`).

Making the callee's check sound required two rules the old model lacked, and adding them showed
that the old model gave wrong proofs, for marked callees as well:

* *Secrets left in memory.*  A constant-time function that stored a secret in a public object and
  then called a function reading it (`g = k; h();` with `h` branching on `g`), or passed a local
  holding a secret to it, was `PROVED [constant time]`: calls were checked for their arguments
  only.  A call now also sees what the caller left where the callee can read it (world memory
  written since the last call, the contents of the locals whose addresses the callee can know,
  and all of memory after a call that may have left secrets): a callee checked here is then
  checked with all of memory secret, any other call is a violation.
* *Secret objects read by callees.*  A function reading a `SECRET` object, called without secret
  arguments, was taken to return public values: `if (get_key()) ...` was proved.  With secret
  objects, every callee whose code is here is now checked, and its results are secret.

Memory after a call that was given secrets was all secret, which with the first rule made every
external call after a helper call a violation (BoringSSL's `point_double` after the
`constant_time_is_zero_w` calls at `-O0`).  A callee whose check shows that it stores no value
depending on its secrets outside its own frame (and calls nothing given secrets that may) now
leaves memory as it was; callers are checked on that assumption first and checked again if a
callee turns out to store secrets.  A further defect fixed on the way: a violation of a marked
callee two calls down did not reach the first caller (the verdicts of callees were passed on in
one round).

Tests, `tests/ct.rs` `callees_{gcc,clang}` (corpus `tests/corpus/ct_callees.c`, `-O0 -O1 -O2
-Os`): helpers proved for their callers, chains and recursion (a leaking helper two levels down,
a leaking recursive helper), an external callee, the memory cases (a helper storing the secret
in a public object followed by an external call and by a load indexed by that object, a public
pointer given to a helper that stores a secret through it, a caller storing a secret a helper
branches on), and the mutant where a second caller gives a helper a secret in the parameter for
which it is not constant time: the helper and both its callers are violations (the union: a false
alarm for the first caller, never a wrong proof).  `--no-ct-callees` gives the old violations.
