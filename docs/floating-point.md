# Floating point

Floating point is supported for code built for software floating point (the
default for Cortex-M0/M3, `-msoft-float` elsewhere) and for the floating-point
units of the Cortex-M4F (FPv4-SP), M7 (FPv5 with double precision) and M33
(FPv5-SP). Values are IEEE bit patterns. Comparisons, negation, IEEE
`abs`, `minNum` and `maxNum`, conversions from signed or unsigned
32-bit and 64-bit integers to either format and widening from single to double
precision use exact bit-level formulas. The prover
models addition, multiplication, division, square root, fused multiply-add,
rounding to an integral value and other conversions as functions for which
equal operands give equal results. The runtime routines a soft-float binary calls
(`__aeabi_fadd`, `__aeabi_dcmplt`, `__aeabi_f2iz`, … and their libgcc names) and
the instructions of the floating-point unit (`VADD`, `VCMP` + `VMRS`, `VCVT`,
`VSQRT`, `VFMA`, `VRINTZ`, `VMAXNM`, `VSEL`, …) denote the same functions, so a
soft-float build, a hard-float build and the source meet on the same terms. A
proof therefore never relies on reassociation, on a reciprocal, or on any other
"fast-math" identity, and a counterexample is confirmed with exact IEEE
arithmetic before it is reported. Converting an out-of-range value to an
integer is undefined behaviour.

A unit compiled with `-freciprocal-math` can replace `a / b` with
`a * (1 / b)`. Rounding the reciprocal can change the result or overflow.
If the strict comparison fails and the binary computes this product,
cverif reports `INCONCLUSIVE` and names the option. With
`-fassociative-math` as well, it also recognises `x * (y * (1 / b))` for
`(x * y) / b`. Both options follow from `-ffast-math`. The defining unit's
debug record takes precedence over its compilation database entry and
`--options`. These checks apply to a quotient returned or stored as a
floating-point value. They never establish a proof.

The verifier can check the linked code of `__aeabi_i2f`, `__aeabi_ui2f`,
`__aeabi_i2d`, `__aeabi_ui2d`, `__aeabi_l2f`, `__aeabi_ul2f`,
`__aeabi_l2d`, `__aeabi_ul2d` and their libgcc aliases. A 32-bit integer
fits exactly in double precision. Where rounding is needed, the verifier
rounds to nearest with ties to even, including carries into the exponent.
It checks the result bits in the core registers even on a hard-float
target. A caller only gets a proof when the linked helper passes its check.

Some ARMv6-M versions of libgcc convert 64-bit integers by calling
software double multiplication and addition. These arithmetic routines
lack verified contracts, so the callers remain `INCONCLUSIVE` by
default. Naming the conversion helper with `--only` requests a proof
that follows those calls through the linked code. This can exceed the
work or path limit.

For `__aeabi_f2d` and `__extendsfdf2`, the verifier first checks all
binary32 inputs, including signed zeros, subnormals, infinities and NaNs.
The model widens the payload and quiets signalling NaNs. Some linked
routines preserve the signalling bit. If the full check finds a difference,
the verifier retries the code proof excluding signalling NaNs. A successful
retry reports that restriction and requires a proof that every call passes
an input within it. A caller that may pass a signalling NaN remains
`INCONCLUSIVE`. The `--assume no-snan` option only excludes signalling
inputs from outside the program. Code can still create one internally.

Which NaN (sign, payload) an operation returns is left open, as in C, and
compilers rely on it: GCC turns `x * 1.0f` into `x`, which keeps a signalling
NaN that the multiplication would have quieted. So values of a floating-point
type are compared modulo NaN wherever the program observes them as that type:
two values are the same when their bits are equal or both are NaNs (an exact
bit-level test; whether a value is a NaN is never left open). This applies to
the result of a `float` or `double` function (in r0, r1:r0, s0 or d0), to
floating-point members of a returned structure, to `float` and `double`
arguments of external calls (in core or floating-point registers or on the
stack), to the last value stored through a floating-point lvalue at a location
compared in memory, and to values written to volatile floating-point objects.
Everywhere else the comparison is bit-exact. The prover knows, of every
operation, that a NaN operand gives a NaN, that multiplying by ±1, dividing by 1
and adding -0 give the other operand up to which NaN, and that signs factor out
of products and quotients; these hold of the exact arithmetic counterexamples
are checked against, and a counterexample is one for which the relaxed equality
is false. The limit: a program that reads the bits of a floating-point value as
an integer (through a union, `memcpy` or a pointer cast) observes the payload,
and there the comparison is bit-exact, so a compiler that applied one of these
identities on one side only shows up as a mismatch for a NaN input.

Signalling NaNs are modelled exactly by default: a signalling NaN in, a quieted
NaN out, as the hardware does. C leaves their behaviour undefined (Annex F does
not specify it) and compilers assume they do not occur: clang compiles
`x > 0.0f ? x : 0.0f` to `VMAXNM` with zero, which returns a NaN for a
signalling NaN where the source returns 0, and that is reported as a mismatch.
`--assume no-snan` takes such inputs to be outside the contract: every
floating-point value that enters from outside — a parameter, memory the
function did not compute itself, the result of an external call, a volatile
read — is assumed not to be a signalling NaN, a precondition recorded with the
conditions for defined behaviour. Quiet NaNs remain possible inputs, so code
that differs for a quiet NaN is still a mismatch. The report prints the
assumption and the functions it was applied in. The `VMAXNM` and `VMINNM`
instructions use exact bit-level formulas. A quiet NaN loses against a
number, a signalling NaN gives a NaN and +0 ranks above -0.

For linked calls of `fabs`, `fmin` and `fmax`, including the `f` and `l`
forms, cverif checks the routine's code against its C11 contract. This
includes weak symbols from Rust's `compiler_builtins` and code that LLVM
moves into shared routines. A caller's proof depends on the checks for
every routine it uses, including routines reached on different branches.

* `fabs` returns the absolute value, mapping -0 to +0 and -∞ to +∞.
  A quiet NaN gives a quiet NaN.
* `fmin` and `fmax` return the smaller and larger number respectively.
  Either zero is allowed for opposite signed zeros. With one quiet NaN
  and one number they return the number. Two quiet NaNs give a quiet NaN.
* C11 leaves the sign and payload of a quiet NaN result open. A signalling
  NaN argument places no restriction on the return value.

If the IEEE comparison fails, cverif retries the source calls with the
choices allowed to the linked routines. If a difference remains, cverif
looks for a counterexample on inputs where C11 fixes the result of each
call. A difference confined to choices left open is `INCONCLUSIVE`.

A fused multiply-add (`VFMA`, `fma()`) rounds once and is a function of its own,
never a multiplication followed by an addition; the non-fused `VMLA`/`VMLS`/
`VNMLA`/`VNMLS` are exactly those two operations, each rounded. A source
`a * b + c` is two roundings as written, but C11 6.5p8 lets the compiler
*contract* it, within one expression, into a fused multiply-add rounded once,
and GCC (whose default in the GNU modes is `-ffp-contract=fast`) and clang
(`-ffp-contract=on`) do. Where the build allows it, a function whose binary
differs from the source as written (or for which the prover cannot decide) is
verified again with products fused with the sum or difference they are an
operand of: `a * b + c` as `fma(a, b, c)`, `a * b - c` as
`fma(a, b, -c)`, `c - a * b` as `fma(-a, b, c)`, `-(a * b) - c` as
`fma(-a, b, -c)` (a negation is exact), `acc += a * b` likewise, and `a / 2 + c`
as `fma(a, 0.5, c)` (a division by a power of two is the product by its
reciprocal). The compiler chose at each sum, and so does the proof: each sum of
each path is read with one product fused (the left or the right one where both
operands are products) or with none, as the binary has it, so a function in
which the compiler fused some products and not others is proved, and a value
is one evaluation: a sum the binary computes both ways, for a test and for a
result, is not proved. A binary that is the source under such choices is the
source, where the build allowed contraction.

What may be fused depends on the mode. With `-ffp-contract=on` (clang's
default) contraction never crosses a statement or a cast: the product must be
written as an operand of the sum. A product stored in a variable and added in
the next statement, `(float)(a * b) + c`, or a product inside a function the
compiler inlined, is rounded, and a binary that fuses it is a mismatch. (GCC's
`on` fuses across a cast to the product's own type all the same, which is
reported.) With `-ffp-contract=fast` (GCC's default in the GNU modes) GCC fuses
a product with any sum or difference it flows into: `t = a * b; return t + c;`,
`c - t`, `-t - c` (`VFNMA`), a product returned by an inlined function, a
product used by several sums (fused into each), `t + t` (the product by two)
added to something else. There, every value the source computed as a product
on the path may be fused where it is an operand of a sum or difference of the
same type, in the function or in one it follows into, use by use. Not followed
as products: a product of two values that are constants on the path (only
where it is written in the sum itself), a value that reaches the sum through a
merged conditional, and one carried round a loop that is proved by induction.
In a unit clang built, a fusion across statements is taken only where the
unit's command line (a compilation database) says `-ffp-contract=fast` or
`-ffast-math`: clang records no options, and its default does not fuse there.
Whether contraction is allowed is taken, per translation unit, from
`-ffp-contract=` (or `-ffast-math`, `-Ofast`) on the unit's line of a
compilation database, else from cverif's own `-ffp-contract=off` (only `off`,
which asks the most of the binary: `on` and `fast` given to cverif are not
taken), else from the unit's records (the flags GCC records in the debug
information). For GCC 8 through 16, where the unit's own records or build
command identify its options, the C dialect decides the default. GNU dialects
(including the default dialect) allow contraction (`fast`) and ISO dialects
disable it (`off`). Function-specific optimization options or an unknown
dialect leave the default undecided. When contraction is undecided, the unit
is read as built with `fast` (a unit clang built: with `on`), and a
function proved with a product fused is verified again with contraction off.
It is proved only if proved both ways and otherwise INCONCLUSIVE (`not_sure`). A build that does not fuse
needs nothing. `#pragma STDC FP_CONTRACT OFF`
anywhere in a unit turns it off for the whole unit. With contraction off a
fused multiply-add is a mismatch (with an input whose result differs).
`sqrt`, `fma`, `trunc`, `floor`, `ceil`, `round`, `rint`, `nearbyint` (and their `float`
versions and `__builtin_` forms) are the correctly rounded IEEE operations on
both sides, whether the binary computes them with an instruction or calls the
library; the `errno` they may set with `-fmath-errno` is not modelled.
`copysign` (and `copysignf`, `__builtin_copysign`) is the IEEE operation on the
bits, the magnitude of the first operand with the sign of the second, likewise
whether the binary calls it or (in a hosted program) has it inline.
newlib's classification macros and constants are known as the GCC built-ins
they expand to: `__builtin_signbit` (and `signbitf`, `signbitl`),
`__builtin_isinf_sign` (-1, 1 or 0), `__builtin_isinf`, `__builtin_isnan`,
`__builtin_isfinite` (1 or 0), `__builtin_inf`, `__builtin_huge_val` and
`__builtin_nan("")` (their `f` and `l` forms too); the type-generic ones test
their argument in its own type. `signbit` of a negative value is the nonzero
value the compiler named in the image gives it: the sign bit in place
(`0x80000000`) for GCC, 1 for clang.

The floating-point status register is assumed to hold its reset value, the
environment C programs run in: round to nearest, and in particular no
flush-to-zero (`FZ`), which would make the unit's arithmetic differ from IEEE on
subnormal numbers, and no default-NaN mode (which only changes NaN payloads).
An instruction that writes FPSCR (`VMSR`) or reads it other than to copy the
comparison flags (`VMRS APSR_nzcv, FPSCR`) makes the function `UNSUPPORTED`,
since it may change the rounding of all that follows. Start-up code that sets
`FZ` in FPDSCR changes what every proof is about: it is outside what cverif
sees. Half-precision conversions (`VCVTB`, `VCVTT`) are not modelled. The
build attributes (or `--fpu`) say whether the unit has double precision and the ARMv8
additions; an instruction the declared unit lacks traps (see [The core](usage.md#the-core)).

Under the hard-float calling convention (`-mfloat-abi=hard`, recognised from
the build attribute `Tag_ABI_VFP_args`) floating-point arguments, results and
homogeneous aggregates (structures and arrays of one to four `float`s or
`double`s) travel in s0-s15 / d0-d7, with single-precision arguments
back-filling the registers left free by doubles and the rest going to the
stack; s16-s31 must be preserved; variadic functions use the base convention.
This holds for the functions verified and for their calls to external
functions. Calls to the run-time helpers use the base convention as the ABI
requires.
