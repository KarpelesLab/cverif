# Checking Rust on ARM Thumb

cverif reads a subset of Rust directly from `.rs` files. It parses the source
into typed expressions and control flow, then uses the same symbolic execution,
machine-code checks and coverage reporting as for C. It does not run Cargo,
rustc or a build script. The crate still has no dependencies.

## First run

Save this as `mix.rs`.

```rust
#![no_std]

#[unsafe(no_mangle)]
pub extern "C" fn mix(x: u32, y: u32) -> u32 {
    let v = x.rotate_left(7) ^ y;
    v.wrapping_add(0x1234_5678)
}
```

Build the object and check it against the file.

```sh
rustup target add thumbv7em-none-eabi
rustc --edition=2024 --crate-type=lib --target thumbv7em-none-eabi \
      -O -C overflow-checks=off --emit=obj mix.rs -o mix.o
cverif mix.o mix.rs --constant-time mix:x
```

The result for `mix` should be `PROVED` with `[constant time]`. Changing the
rotation in the source to 8 and checking the original object gives a
`MISMATCH` with an input demonstrating the difference. The
[constant-time check](constant-time.md) is optional.

For a linked firmware, list Rust and C files together. A prototype in one
language and the definition in the other refer to one function, in either
file order. Directories are searched recursively for both extensions.

```sh
cverif firmware.elf app.c mix.rs -I include --json report.json
cverif firmware.elf --compile-commands build/compile_commands.json mix.rs
```

C preprocessor flags and compilation database entries apply to C. Supply the
Rust crate root as a source argument. Inline modules and external modules
declared with `mod` are read with the same configuration. Paths such as
`modname.rs`, `modname/mod.rs` and literal `#[path = "..."]` attributes are
resolved relative to the declaring file and module. Prefer explicit roots
when a directory also contains other crates or generated sources.
Give the build's crate name with
`--crate-name` when it differs from the file stem.

## Checking a local future

An async function constructs a future. To check the value it eventually
produces, verify the wrapper that polls it. In this example the first
poll must suspend. The second poll must see the updated capture and
return the reversed word. Save the example as `once.rs`.

```rust
#![no_std]
use core::future::{Future, poll_fn};
use core::pin::pin;
use core::task::{Context, Poll};

async fn pause(x: u32) -> u32 {
    let mut first = true;
    poll_fn(move |_| {
        if first {
            first = false;
            Poll::Pending
        } else {
            Poll::Ready(x.reverse_bits())
        }
    }).await
}

#[unsafe(no_mangle)]
pub fn poll_twice(x: u32, cx: &mut Context<'_>) -> u32 {
    let mut f = pin!(pause(x));
    if f.as_mut().poll(cx).is_ready() {
        return 0;
    }
    match f.poll(cx) {
        Poll::Ready(word) => word,
        Poll::Pending => 1,
    }
}
```

```sh
rustc --edition=2024 --crate-type=lib --target thumbv7em-none-eabi \
      -C opt-level=s --emit=obj once.rs -o once.o
cverif once.o once.rs
```

Expect `PROVED` for `poll_twice`. To check the suspension behavior,
change `first = false;` to `first = true;` and run cverif again on the
same object. The second poll now stays pending. For `x = 0` the source
returns 1 and the binary returns 0.

The proof covers the wrapper and the code it executes. Rustc may also
emit unused helpers or omit the separate constructor for `pause`. Check
`-v` for unmatched symbols and the coverage of the whole object. A
constructor retained as a separate entry point needs its own return
layout. Without that information the constructor stays `UNSUPPORTED`.

### Checking an async constructor

For a standalone crate, `--rust-layout` can describe the unresumed state
of an async function with named scalar parameters. Use the
defining path followed by `::<future>`. Supply the frame size, alignment,
one byte offset for each captured argument, and `<state>@offset` for the
discriminant. The assumed initial state is a single zero byte. Up to four
bytes return in the low bytes of `r0`. Larger frames use a private result
buffer passed in `r0`. The verdict lists the layout and ABI assumptions.

For example, adding `#[inline(never)]` to `pause` in the example above
retained its constructor in an ARMv7E-M build with rustc 1.100.0. The
following specification describes that build.

```sh
cverif once.o once.rs \
    --rust-layout 'once::pause::<future> size=16 align=4 x@0 <state>@12'
```

For a generic function, supply a separate layout for each concrete
constructor. Use the full name shown in the verdict, including the
type and const arguments without spaces. For example, two calls to
`async fn choose<T, const FIRST: bool>(x: T, y: T) -> T` can produce
both a small register result and a larger result in memory.

```sh
cverif app.o app.rs \
    --rust-layout 'app::choose::<u8,false>::<future> size=3 align=1 x@1 y@2 <state>@0' \
    --rust-layout 'app::choose::<u32,true>::<future> size=12 align=4 x@0 y@4 <state>@8'
```

The instance must occur in a call the verifier can resolve from the
source. A layout for `u32` does not apply to `usize` or to a different
const argument. The wrapper proof follows the constructor's machine
code even when no layout was supplied.

Confirm all offsets and the state encoding independently for the exact
build. The compiler can place storage for a suspended operation between
the argument and the discriminant. The check compares only the live
fields of the unresumed variant. A proof of the constructor alone says
nothing about the result of polling it.

## Cargo builds

Capture the build messages for the firmware you are checking. For example,
a package that produces a Thumb executable named `sensor` can use

```sh
cargo build --release --target thumbv7em-none-eabi --message-format=json > build.jsonl
cverif target/thumbv7em-none-eabi/release/sensor --cargo-messages build.jsonl
```

cverif reads each crate root using its build name, its edition, enabled
features, build-script `cfg` settings and output directory, debug
assertions, test mode and overflow profile. Use `--cargo-crate sensor` to select the crate and its resolved
library dependencies. This excludes unrelated targets such as host build
dependencies. Procedural macro and build-script targets are skipped.
Supply the original files at the paths recorded by Cargo. The messages
omit some rustc flags. Give extra conditions as described below. With
overflow checks enabled cverif normally has to prove that the operation
cannot panic on each path reaching it. For aborting builds, see
[Checking panic paths](#checking-panic-paths).

For calls into other crates, capture Cargo's resolved dependency graph
with the same platform, features and lockfile as the build.

```sh
cargo metadata --offline --format-version=1 --filter-platform thumbv7em-none-eabi > metadata.json
cverif target/thumbv7em-none-eabi/release/sensor --cargo-messages build.jsonl \
    --cargo-metadata metadata.json --cargo-crate sensor
```

cverif reads these files without running Cargo. It matches normal
dependencies by package ID and uses Cargo's resolved names, including
renames and inherited workspace dependencies. Calls can use direct paths,
`use` aliases and re-exports of ordinary and generic free functions.
Each generic call supplies its concrete types and const arguments. Its
expanded body uses the defining crate’s imports, helpers and overflow
settings. Multiple callers of the same instance share one definition.
When rustc emits a separate function, the Rust v0 symbol can also name
the crate that instantiated it. cverif checks that the named crate calls
that exact specialization, directly or through another generic body.
An unrelated crate or an ambiguous source path cannot supply the match.
The report lists the source root chosen for each dependency.

A build can link several packages under one crate name: two versions of a
library (`hex_conservative` 0.1 and 0.2 under the `bitcoin` crates), or two
packages of one name under different renames. Each dependency edge names
its package, so every crate reaches the right one through its own alias.
In the results the items of each such package go by a name of their own:
the crate name followed by `_v` and the version where `--cargo-metadata`
gives a different version for each (`dup_v0_1_0::f`, `dup_v0_2_0::f`), by
`_p1`, `_p2`, ... in the order of the package IDs otherwise. The report
lists that name with the crate's source root.

The symbols of such crates spell the same path (`dup::f` twice), and
nothing recorded by the build says which symbol belongs to which package.
cverif does not choose by the spelling or the order: every address the
image has for the path is a candidate for each package's function, and a
function is placed at the address where its code proves to be it. The
function is then verified there in full, and a call is the call the
source makes only if it reaches the address of that package's function.
A function that fits no candidate has no verdict and its callers do not
prove. Where two versions define a function identically, either address
may be taken for either: both prove, and so does a caller of either. A
path that only one of the packages defines is bound like any other. A
static of a path both define is not placed by its symbol: code that
reads a constant one is still compared by the values at the address the
binary reads.

A package that only re-exports a same-named Cargo dependency (the
compatibility release `nb` 0.1 forwards to `nb` 1) keeps the plain name;
it may hold nothing but `extern crate` and re-exports. A direct
`--cargo-crate` selection must still name a crate that only one package
has.

`use my_math::*` and `use my_math::prelude::*` can import public names
from a resolved dependency. A dependency glob requires a known set of
items that the dependency declares or that are modelled: functions,
constants, statics, records, enums, type aliases, traits, declarative
macros or modules. Each is then what a named import of it is. A record
or a constant of a record that is not modelled leaves the function that
uses it unsupported, and a trait among them may supply methods in the
module that takes the glob, as an imported trait does: a call there that
a method of that trait could compete for is unsupported ("possible trait
method 'len'"). An import competes for a call of a method of an array, a
slice or a number only where it may have a method of that name: a trait
of the crate or of a dependency whose declaration has one (the methods
of a trait it requires are in scope where that trait is, not where it
is), a trait of the standard library that the documentation gives one,
an import without a name, one that does not resolve, an item of a crate
that is not given, and an item of the library that is not known to be no
trait. So `a.len()` is read beside
`use core::fmt::Write;` or `use dep::Scale;`, and not beside `use
dep::Measure;` where `Measure` has a `len`. A function of a trait that
takes no receiver competes for no call that compiles: `u32::from(x)`
beside a trait in scope that gives `u32` another `from` is ambiguous to
rustc (E0034). Private and `pub(crate)` items stay inside their crate. Multiple
globs can import the same definition through different re-exports, provided
they reach the same library and item. A re-export of an item of the
standard library by its path there (`pub use core::cmp::max;`) is among
the names the glob gives, and is what a named import of it is: of no
known kind, so a function that uses the name is read only where the
named import is. An unresolved export, or a name that might shadow
primitive types or the standard `Option` and `Result` constructors,
blocks the glob.

A prelude can re-export a trait anonymously with `pub use crate::Scale as _;`.
A glob of that prelude brings the trait into scope without binding the
name `Scale`. Further globs carry the import only where its visibility
allows. Calls that an anonymous trait could affect stay unsupported.

A direct Cargo dependency can supply a plain `#[repr(C)]` struct with
integer or floating-point fields up to 64 bits, or raw pointers to
those scalars. For example, a buffer descriptor can contain a
`*const core::ffi::c_uchar` and a `usize`. Field access and
`offset_of!` use the defining crate's layout, including through a
renamed import. A struct with a single fixed array of these numeric
types can also come from a dependency. This includes concrete aliases
that bindgen emits for opaque C objects, such as `type Font = Storage<u32, 11>`
for `#[repr(C)] pub struct Storage<T: Copy, const N: usize>(pub [T; N])`.
Pointer arithmetic uses the size of the entire array. For a zero-length
array such as `#[repr(C)] pub struct Queue { private: [u8; 0] }`,
only raw pointers to the handle can cross the function boundary.
The usual calling convention restrictions still apply. Other generic
records, custom alignment, packing and Drop remain unsupported.

With `--cargo-metadata`, an owned record from a dependency can call
`buf.as_ref()` when the defining crate supplies a unique, concrete
`AsRef<[u8]>` implementation. The verifier follows its body to obtain
the pointer and length. It checks the dependency graph for other
possible implementations. A competing method, a temporary or borrowed
receiver, or incomplete dependency information leaves the call
unsupported. Other methods on imported structs remain unsupported.

An immutable Rust `extern "C"` static of this array-wrapper type
can name a `const` struct defined in the C sources. For example,
`&FONT` can supply the address of a font to a C function. The C
definition must have the same nonzero size and alignment as the
wrapper. The verifier compares its initializer using the C definition,
regardless of the order of the input files. It leaves field reads and
typed dereferences of that opaque wrapper unsupported. The C record can
contain pointers, bit fields or padding that the array does not describe.

Without `--cargo-metadata`, a binary can still call its own package's
library. cverif also reads simple one-line entries in `[dependencies]` such
as `math = { path = "../math" }` and
`calc = { package = "math", path = "../math" }`. The manifest must
match a compiled library's path. Supply metadata for optional,
target-specific, registry and other dependencies. Calls through unresolved
paths stay unsupported.

### Checking a saved Rust expansion

If a crate uses procedural derives, you can supply its complete expanded
Rust text as the source to check. Capture the expansion separately, in
the trusted build environment. For example, for a workspace library
`sensor-types` built with a compiler that supports `-Zunpretty=expanded`,
use the same compiler, target, features, profile, build flags and inputs
that produced the firmware.

```sh
cargo rustc --offline --release --target thumbv7em-none-eabi \
    -p sensor-types --lib -- -Zunpretty=expanded > sensor_types.expanded.rs
cverif firmware.elf --cargo-messages build.jsonl --cargo-metadata metadata.json \
    --cargo-crate sensor --rust-expanded sensor_types=sensor_types.expanded.rs
```

The first command can run build scripts and procedural macros. cverif
only reads files. Check that the dependency features match those of the
firmware build, since selecting a package on its own can change them.
Use the crate name from the report, or its instance name when several
versions are linked. If the library and binary share a name, select
each by the original crate root, for example
`--rust-expanded src/lib.rs=library.expanded.rs`. Repeat
`--rust-expanded` for other crates.

The proof concerns the supplied text. The report records the assumption
that this text faithfully represents the original crate. In particular,
rustc's pretty printer can lose macro hygiene and source spans. Review
name resolution and generated code before relying on the result. cverif
reads generated methods and destructors under the usual Rust restrictions.
Reported locations are in the supplied file.

Use a self-contained `.rs` file with rustc's injected `std` or `core`
prelude for the recorded Cargo edition (2015, 2018, 2021 or 2024).
cverif accepts the prelude import after `extern crate` and the older
form with the prelude before `#[macro_use] extern crate`. For edition
2015, keep rustc's extra `#![no_std]` at the top even if the crate
uses `std`. Keep the original Cargo records unchanged and omit both
the original crate and the expansion from positional sources.
An unreadable expansion stops the run. This option is unavailable
with `--compare`.

### Checking crate loading on BitBox02

For a Cargo build of BitBox02 9.30.0 with Rust 1.96.0 targeting
`thumbv7em-none-eabi`, cverif read 35 of the 36 crate roots listed in
[#264](https://github.com/KarpelesLab/cverif/issues/264) directly,
including `bitbox02_rust_c`. The remaining crate, `bip39`, used a
procedural derive. Two more crates in this build needed expansions too.
For each warning, supply the expansion of the crate **using** the derive.
For example, `bitbox_proto` uses `::prost::Message`, so supply the
expansion of `bitbox_proto`.

With the build records, target configuration and saved expansions in
the current directory, this command checked one exported function in
the linked object.

```sh
cverif bitbox.o --cargo-messages messages.jsonl --cargo-metadata metadata.json \
    --cargo-crate bitbox02_rust_c --rust-cfg bb.cfg --rust-panic-abort \
    --rust-expanded bitbox_proto=bitbox_proto.expanded.rs \
    --rust-expanded bip39=bip39.expanded.rs \
    --rust-expanded bip32_ed25519=bip32_ed25519.expanded.rs \
    --only rust_util_bytes
```

With those inputs, cverif skipped no crate roots and reported `PROVED`
for `rust_util_bytes`. The selection limits function verification to
that entry point. Other functions can still require layout information,
and the report lists unverified static initializers as `DATA-UNVERIF`.

## Attributes for tools and tests

`#[rustfmt::skip]` informs a formatter, and the attributes of the
`diagnostic` namespace, such as `#[diagnostic::on_unimplemented(...)]`
and `#[diagnostic::do_not_recommend]`, only shape the messages of the
compiler. The item or the macro definition under one of them is read as
it is written. A module, a crate or an import named `rustfmt` or
`diagnostic` comes before the tool, and an attribute under it would be a
macro: a crate that uses one of these attributes and names its tool
anywhere else is not read. Attributes of other tools, such as `clippy::`,
still prevent reading the crate.

`#[should_panic]` and `#[ignore]`, with or without arguments, say how the
test harness runs a test. When Cargo or a complete set of build predicates
rules out `cfg(test)`, cverif skips ordinary `#[test]` functions before
expanding macros in their bodies. An import that could shadow the
attribute still stops the crate. In a test build or when the build is
unknown, these functions stay unsupported and their bodies are checked
for items that could affect the crate. On other functions the two
harness attributes change nothing.

## Conditional compilation

For item attributes `cfg` and `cfg_attr`, give the predicates enabled when
the object was built. The simplest way to record them is to ask rustc with
the same target and flags.

```sh
rustc --print cfg --target thumbv7em-none-eabi -O --cfg 'feature="fast"' > build.cfg
cverif mix.o mix.rs --rust-cfg build.cfg
```

`--rust-cfg` treats the file as a complete list. Only use it when the file
includes the crate's features and any flags set by build scripts. To name
individual known predicates instead, repeat `--cfg 'feature="fast"'`.
Unspecified predicates remain unknown in this mode, except for the fixed
Thumb architecture, pointer width and byte order. Unknown conditions can
leave a function unsupported or a file unreadable. The report records the
supplied settings.

At the outer level of a function body, cverif also selects conditional
blocks, `let` statements and direct calls ending in a semicolon. It does
this before expanding macros, so a disabled block can refer to an optional
dependency that Cargo left out. Tokens passed to a macro stay intact
until the macro has matched them. A condition that cannot be decided
stays on its statement and can prevent verification.

A module under a condition that is not known is left out, and whether
rustc compiled it is not known either. An `impl` in it would hold for the
whole crate, so the crate is read only where the module adds nothing to
the rest of it: it holds no `impl` and no `mod child;`, it exports no
macro, and every macro and attribute that is left in it is one of those
that add no item (see "Modules and macros"). A `#[cfg(test)] mod tests
{ ... }` with test functions and assertions is passed over this way.

A module in a file of its own, such as `#[cfg(feature = "std")] mod
imp;`, is held to the same test. Its file is read from where rustc looks
for it: `imp.rs` or `imp/mod.rs` beside the file that declares it, or the
file a `#[path]` names. Where there is no such file, the module is in no
crate that rustc compiles from these files: with the condition false it
is left out, and with the condition true rustc stops at the declaration.
The crate is then read without it. A text that is given without its
files has none to look in, and such a declaration prevents reading it.

A refusal that a condition causes names the condition and what decides
it:

```text
unsupported Rust impl on line 2 in the module 'imp' that an attribute
leaves out: the condition #[cfg(feature = "std")] is not decided:
--cfg 'feature="std"' says that the build set it, and only the complete
list of the build (--rust-cfg) says that it did not; --cargo-messages
gives what a Cargo build set
```

`--cfg` can only say that a predicate was set. That it was not set is
known from a complete list, or from the messages of a Cargo build for
the features, `test` and `debug_assertions`. The same is said for a
condition on a `use`, an `extern crate`, a `Drop` implementation, a
macro definition, an item macro or a `#[macro_use]` module, each of
which prevents reading the crate while it is open.

One item macro is read under an open condition: the standard
`compile_error!`, as in `#[cfg(all(feature = "a", feature = "b"))]
compile_error!("pick one");`. A build in which the condition holds stops
there and leaves no object, so the invocation is not in the build whose
object is verified, and it is left out. Nothing is concluded from it
about the condition anywhere else. The name has to be written bare, with
only conditions and lint levels on it, and no macro of the crate and no
import may have the name `compile_error`.

A `#[cfg_attr(condition, ...)]` whose condition is not decided adds its
attributes or none. Where nothing is read from any of them, the item
reads the same both ways and the attribute is passed over: a lint level,
`doc`, `inline`, `cold`, `must_use`, `deprecated`, at the head of a file
`no_std` or a `feature` of rustdoc's gates, or another `cfg_attr` of only
these. This covers `#[cfg_attr(docsrs, doc(cfg(feature = "std")))]`,
`#![cfg_attr(not(feature = "std"), no_std)]` and
`#![cfg_attr(docsrs, feature(doc_cfg))]`. With any other attribute
(a derive, `repr`, `no_mangle`, another `feature`, an attribute under a
path) the crate is not read until the condition is given.

`#![feature(...)]` is read at the head of a crate where every gate it
names is one of rustdoc: `doc_cfg`, `doc_auto_cfg`, `doc_cfg_hide`. These
let `#[doc(cfg(...))]` and its relatives be written, which say how the
documentation presents an item and are `doc` attributes, read from
nowhere. Any other gate may change what the items of the crate mean, and
a crate that names one is not read.

Rust can call functions declared in an `extern "C"` block. For example,
this declaration lets Rust call the C function `unsigned increment(unsigned)`
as `unsafe { bump(x) }`.

```rust
unsafe extern "C" {
    #[link_name = "increment"]
    fn bump(x: u32) -> u32;
}
```

Without `link_name`, the declaration uses the Rust identifier as the
symbol. Use simple function declarations with named parameters. Reading
an import block stops at the first unsupported declaration.

## Compile-time evaluation

Integer, boolean and floating-point constants can call free `const fn`
items in the same crate or a resolved Cargo library.
Re-exported functions use the original crate's helpers and constants,
even if the caller has items with the same names. Inherent functions without a receiver can
use the concrete owner's associated constants and call other functions
through `Self`. For example, `Buffer::<8>::width()` can use the value of
`N` from `impl<const N: usize> Buffer<N>`. This also works for a unit
struct such as `struct Buffer<const N: usize>;`.

A generic free function can take scalar type arguments and integer,
character or boolean const arguments. A typed argument or a direct
result annotation can supply an omitted scalar type. Use explicit
arguments if the type would depend on a later cast or operator.

```rust
const fn bytes<T, const N: usize>() -> usize {
    core::mem::size_of::<T>() * N
}
const fn id<T: Copy>(x: T) -> T { x }
const SIZE: usize = bytes::<u16, 3>();
const TAG: u8 = id(7);
```

Inherent functions without a receiver can also declare their own
arguments. In `Buffer::<4>::layout::<u16, 2>()`, the impl supplies the
buffer length and the function receives `u16` and `2`. An impl parameter
that needs a record's trait bounds, a method taking `self` or a call
requiring unresolved trait dispatch can prevent constant evaluation.

The verifier evaluates the typed source, including forward calls, local
variables, assignment, `if`, `while`, `loop`, early returns and recursion.
A loop can compute a divisor before any code runs on the target.

```rust
const fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}
const DIVISOR: u32 = gcd(84, 36);
```

These expressions can supply array lengths and repeat counts such as
`[0u8; width(3) + 1]`, including in static initializers. Braced arguments
to a const parameter on a type alias or a slice chunk method can also
use them. An inline `const { ... }` block can evaluate a scalar or array
result or check an assertion. It has no access to surrounding runtime
locals. Use a suffix or a type annotation when the result type is ambiguous.

A braced const argument can also stand in the header of an item, as in
`impl Buffer<{ N + 1 }> { ... }` or `fn make() -> Buffer<{ 4 }> { ... }`.
The braces belong to the header and the body of the item comes after
them. Such an argument is not evaluated yet: a function that needs the
impl or the signature is unsupported on its own, and the rest of the
crate is read.

A constant can hold a fixed array of up to 16,384 scalar elements.
Initializers include lists, repetitions, byte string copies such as
`*b"RUST"` and calls to supported `const fn` items. A function can take
an array by value, update elements of a local copy and return the result.
Each subscript must be in bounds when evaluated. For a return type
`[T; N]`, the declared array type can determine both arguments. For
example, `const A: [u8; 4] = fill(7);` can use
`const fn fill<T: Copy, const N: usize>(x: T) -> [T; N] { [x; N] }`.

```rust
const fn prefix(mut a: [u16; 4]) -> [u16; 4] {
    let mut i = 1usize;
    while i < a.len() {
        a[i] += a[i - 1];
        i += 1;
    }
    a
}

const TABLE: [u16; 4] = prefix([2, 3, 5, 7]);
const TOTAL: u16 = TABLE[TABLE.len() - 1];
static WORDS: [u16; 4] = TABLE;
```

A constant can borrow a byte string literal as `&[u8; N]` or `&[u8]`,
or a UTF-8 string literal as `&str`. For example, given
`const DIGITS: &[u8; 16] = b"0123456789abcdef";`, a function can read
`DIGITS[(x & 15) as usize]`. The array length must match the decoded byte
count. Another constant can use `DIGITS[DIGITS.len() - 1]` with the same
bounds checks as an array, or borrow the table as a slice with
`const TABLE: &[u8] = DIGITS;`. A string constant also supports
`.as_bytes()` in a constant expression, including UTF-8 text. All these
views must resolve to a literal.
When the compiler folds away two literals, a comparison that depends
on whether they share storage stays unsupported.

During constant evaluation, `.len()` and `.is_empty()` on arrays and
`.as_bytes()` on strings require complete local trait declarations,
no competing trait method and no unresolved trait imports. Nested arrays
and arrays of pointers, records or 128-bit
integers remain unsupported in constants.

For `f32` and `f64`, each arithmetic operation rounds to its own precision.
Explicit bit conversions preserve signed zeros and NaN payloads.
Arithmetic producing a NaN, casts between floating widths on a NaN, and
`min` or `max` on two differently signed zeros stay unsupported because
these operations need not produce a unique bit pattern.

Ordinary constant integer arithmetic checks overflow even in a release build.
Explicit wrapping and saturating operations keep their own semantics.
A constant can select either scalar field of an immediate tuple. For
example, `3u8.overflowing_pow(17).0` gives the wrapped value and
`3u8.overflowing_pow(17).1` gives the overflow flag.
Evaluation stops on a reached panic, unsupported operation, uninitialized
read, or exhaustion of the step or nesting limit. A function depending on
an unresolved value stays unsupported. Calls outside a constant expression
still use the normal function body and the build's overflow setting.

## Static storage

The verifier compares supported `static` and `static mut` initializers
with the image. A crate containing only static data can be checked when
a defined object has corresponding storage in the image. Read the
initialized data count and differences for this case. Function coverage
and the score measure code only and remain zero for a data-only image. Each function sees the current value of a mutable static,
which may have changed since initialization. Initializers can use scalar
constant expressions, arrays of scalars, and references
to named scalars and arrays. A static slice can refer to an array in the
same crate or a resolved Cargo dependency. Nonempty string and byte string
literals can initialize borrowed strings, slices and byte arrays, directly
or through a constant. The verifier checks the bytes at the address in
each static and the byte count of each slice or string. An array
can use `*b"RUST"` to copy the four bytes into its own storage. Use
`&raw const` or `&raw mut` for raw addresses of scalars.

Names follow the same export and module rules as free functions. An
`extern "C"` block can declare a static with an optional `#[link_name]`.
A matching C declaration and Rust definition of a scalar share storage.
An unsupported initializer appears under `DATA-UNVERIF`, and a function
that uses that static stays unsupported.

A static marked `#[global_allocator]` is read as the static it declares.
The attribute registers that static as the allocator of the program and
changes nothing else in the crate, so its other functions are checked as
usual. Importing `core::alloc::GlobalAlloc` makes its four allocation
methods available for method lookup. It does not prevent checking
unrelated methods such as `len` on an array.
An immutable static declared with a unit struct and initialized
by that struct's constructor has no bytes to compare. Its name stays
reserved. Accesses that require its address remain unsupported, as do
explicitly exported zero-sized statics.
The entry points rustc generates for the registration
(`__rust_alloc` and its siblings) have no source and stay unmatched. The
attribute on any other item, with arguments, or beside an import of the
name `global_allocator` still prevents reading the crate.

## Modules and macros

Use the crate root when a Rust file declares external modules. For example,
`cverif image.elf src/lib.rs` follows `mod packet;` into `src/packet.rs`
or `src/packet/mod.rs`. A literal `#[path]` can select another file.
Each file retains its own source locations in the coverage report.
The standard string, character and numeric modules can share names
with primitive types. For example, `use core::{str, usize};` and
`use std::usize;` leave `&str` and `usize` available as types. The same
holds when a glob brings in these modules through a local or Cargo
re-export. An integer module glob such as `use core::usize::*;` gives
the constants `MIN` and `MAX`. A glob of `core::str` itself remains
unsupported. If a local module shares a primitive's name, an item path
such as `char::MAX` resolves through that module. A named or glob import
of a local `bool` module also leaves `bool` available as a type while
`bool::encode` calls the module's function. An import that could redefine
a primitive type still prevents reading the crate.

The path of a `use` starts at the root of the crate in Rust 2015, and
from Rust 2018 on in the scope of its module, where `::name` is the
crate `name`. Each is read by the edition of the crate. Cargo's messages
give it for every crate of a build, and `--edition 2021` (or 2015, 2018,
2024) gives it for a file read alone. So `use ::cipher::StreamCipher;`
beside `mod cipher;` is the dependency in a Rust 2021 crate and the
module in a Rust 2015 one, and in Rust 2015 `use unit::SIZE;` in a module
is the `unit` of the root whatever the module itself has.

Without the edition, an import is read only where both say the same:
`::name` where the root of the crate has no `name` (Rust 2015 compiles
no crate then), and a path without `::` unless the module and the root
both have its first name and these are not one item. Otherwise the crate
is not read:

```text
'::cipher' is the 'cipher' of the crate root in Rust 2015 and the crate
'cipher' from Rust 2018 on, and the edition is not known: give
--edition, or the messages of the Cargo build
```

`::core`, `::std` and `::alloc` are the library unless an item of the
crate has that name. `use ::{a, b};` and a rooted import inside a block
are not read, and a path with a leading `::` in an expression or a type
leaves its function unsupported.

### What else the edition changes

A crate compiled as one edition and read by the rules of another is not
the program rustc compiled. These rules are read by the edition, and
where it is not known only what every edition reads the same is read:

| Rule | Changes in | With the edition | Without it |
| --- | --- | --- | --- |
| Where the path of a `use` starts | 2018 | read | read where both starts are one item |
| A temporary of the last expression of a block: dropped before the block's variables, or after them | 2024 | Rust 2024 is read; before, the function is unsupported where a variable with a destructor stands between the two places | the same functions are unsupported |
| `into_iter()` on an array: elements, or references as by `iter()` | 2021 | read | unsupported |
| `c"..."`, `cr"..."` and `'r#name` in a macro: one token, or several | 2021 | read | the invocation is not expanded |
| A macro's `expr` fragment with a top-level `_` or inline `const` block | 2024 | follows the definition's edition | ambiguous arm selection is refused |
| `try_into` of the crate that borrows its receiver, behind `TryInto::try_into` of the prelude | 2021 | Rust 2018 without an import of `TryInto` is read; otherwise unsupported | unsupported |
| `poll` on a pin: `Future::poll` of the prelude, or the future's own method | 2024 | Rust 2024, or an import of `Future`, is read; otherwise unsupported | unsupported unless `Future` is imported |
| `into_future` of the crate that borrows its receiver, behind `IntoFuture::into_future` | 2024 | before Rust 2024 without an import is read; otherwise unsupported | unsupported |

A refusal names the rule and, without the edition, how to give it:

```text
a temporary of the last expression of a block is dropped before '_local'
from Rust 2024 on and after it before, and the edition is not known:
give --edition, or the messages of the Cargo build
```

Some rules still require a conservative reading in every edition.
For instance, a `pat` capture beside a `|` can prevent choosing a macro
arm. A closure that captures a value with a destructor or a panic
message with arguments leaves its function unsupported. The same
applies to `if let` on a temporary with a destructor, a `let` chain,
a trait object without `dyn` and a leading `::` outside an import.

Two kinds of rule follow two editions. The prelude is that of the crate
being compiled. Every other rule above follows the tokens it is written
with, and what a macro writes keeps the edition of the crate that defines
the macro: `use unit::SIZE;` written by a macro of a Rust 2015 crate
starts at the root of the crate that invokes it, and `x.into_iter()`
written by a macro of a Rust 2018 crate borrows the array, whatever the
edition of the invoking crate. Each crate's macros and arguments are
split into tokens by the edition of the crate that wrote them. In
modules whose `use` trees are all original source, each import starts
where the crate's own edition says, even when it expands a macro of
another edition. In modules with generated imports, and for other rules
that depend on the origin of individual tokens, a crate that expands a
macro of another or unknown edition is read like a crate without an
edition. The refusal identifies the affected rule.

```text
into_iter() on an array gives the elements from Rust 2021 on and
references to them before, and the crate expands a macro of a crate of
another edition, whose tokens keep that edition: which edition each
token has is not followed
```

The macros of the standard library are read by what they do in the
compiler of the build, not by an edition.

`extern crate core;`, `use core;` and `use core::{self, fmt};` give the
name `core` to the crate it names already, and declare nothing; the same
holds for `use std;`. Any other item, import or extern crate alias named
`core` or `std` could be something else: the functions that use paths of
the library are then unsupported, and an import of `core::str` prevents
reading the crate. A Cargo dependency of that name is the crate meant,
with or without such a declaration.

A module and an explicitly imported value can share a name. With
`mod cast;` and `pub use crate::cast::cast;`, the call `cast(x)` uses
the imported function and `cast::other(x)` uses the module. The import
must directly name a known value in this crate. A grouped `self` import
such as `use crate::cast::{self as path};` gives only the module.

Module-level globs such as `use crate::ops::*` and `use super::*` can
import visible items from known local modules. `use Kind::*` brings the
variants of a local enum into scope for construction and pattern matching.
Variant-level `#[cfg]` and `#[cfg_attr]` are evaluated before importing
names or numbering discriminants. Local declarations and explicit imports
take precedence. A child module needs its own imports. Public re-exports
can be followed through other local modules. A glob can bring a local
module named like a Cargo dependency if the importing module has no
import paths that could change meaning. In Rust 2018 and later,
`use ::bytes::Buf;` refers to the dependency even when a glob brings
a local `bytes` module into scope.

A name of the module stands before the one a glob gives only where the
two are of one kind: a function, a constant or a static on one side, a
module, a type or a trait on the other. In `mod x25519; pub use
x25519::*;` with a function `x25519` in the module, the root has both
the module and the function. Only the item of the module itself is read
under such a name, so a use of the other one leaves its function
unsupported. A trait that a glob gives is in scope whatever its name:
`const Size: u32 = 9;` beside a glob that gives a trait `Size` leaves
the methods of the trait in scope, and the module is then one that may
have a trait in scope ("possible trait method 'len'"). The same holds
where the kind of what the glob gives is not known, as for a re-export
of an item of the standard library.

A name of the standard prelude, of a primitive type or of a crate means
something without a declaration or an import (`Drop`, `Option`, `Some`,
`drop`, `u32`, `core`). Where the module has such a name and a glob
gives another item under it, of a kind that the one of the module does
not stand before, the crate is not read:

```text
the glob import 'crate::names::*' gives a 'Drop' beside the 'Drop' of
the module 'crate', and the two may be of different kinds
```

A name can also be of two kinds with two visibilities: `pub mod size_of
{ .. }` beside a private `fn size_of`, or `pub struct Wrapper(u32);`,
whose constructor is visible only where its field is. An import from
another module brings the kind that is visible there and not the other,
while the model follows one path for both. Read as the hidden item, the
name is an error in rustc wherever nothing else gives it, so this cannot
go wrong unless something does, and those two cases are refused. One is
a name that means something by itself (`size_of::<u32>()` is then the
function of the prelude, not the private one):

```text
the import 'user::size_of' leads to a name of two kinds, one of them
not visible here, and 'size_of' means something without an import
```

The other is a glob import in the same module that gives the name in
the hidden kind, which rustc then takes from the glob:

```text
the import 'user::pick' leads to a name of two kinds, one of them not
visible here, and a glob import gives a 'pick' that may be of that kind
```

A glob that leads to the same item is no such case. From another crate,
the constructor of any struct without named fields counts as hidden
(`#[non_exhaustive]` keeps it in its crate). A variant of a dependency's
enum is a value wherever it is visible, unless it has named fields or is
`#[non_exhaustive]` itself; `#[non_exhaustive]` on the enum says nothing
of its constructors. The variants are read with their attributes, so
`use dep::Parity::None;` is read where `None` is a unit or tuple variant
and every variant of `Parity` has only `default`, lint levels and `doc`
on it. `None` is then the variant, as a value and in a pattern. Where
the variant has named fields the import is refused with the message
above, since `None` is still the prelude's wherever a value is meant,
and where a variant of the enum has another attribute the name is not
followed and a function that uses it is unsupported.

Ambiguous names, cyclic glob
imports and globs from unavailable modules or enums with unresolved
variant lists prevent reading the crate. Cross-crate globs require a
resolved Cargo dependency as described above.

A module can re-export the root of the standard core library with
`pub use core::*;`, as in `pub mod _core { pub use core::*; }`. cverif
keeps no list of what core holds. A path through such a module, such as
`crate::_core::cmp::max` or `super::mem::swap` from a nested module, names
the item of core when the module declares nothing of that name, and is
then read as `core::cmp::max` is. A nested module or an import through
`crate`, `self` or `super` of the same name comes first. Beside the glob
the module can hold only nested modules and such imports. Any other item
or import would be read in a scope where the glob can hide a prelude
name, and prevents reading the crate. So do a second glob in the module,
a glob import of the module itself (also from a dependent crate), a
binding of the name `core` anywhere in the crate, and the same glob at
the crate root. The root glob `use std::*;` stays unsupported.

The standard hint modules can also be imported with `use core::hint::*;`
or `use std::hint::*;`. A local function or explicit import named
`spin_loop` takes precedence. A call to the standard `hint::spin_loop()`
or the older `sync::atomic::spin_loop_hint()` requires a matching Thumb
`yield` instruction. Other hint functions participate in name resolution
but calls to them remain unsupported.

The front end expands lexical `macro_rules!` definitions in modules,
including definitions inherited by child files. `#[macro_use] mod helpers;`
makes macros from a local module visible to subsequent items in its parent.
This also works for inline modules. A `#[macro_export]` definition is
available at the crate root, including when defined in a child file.
Item and expression calls can use a path such as `crate::add!(x)` or a
module-level import such as `use crate::add as inc;`. A textual definition
in scope takes precedence for an unqualified call. A module can also
expose a private macro with `pub(crate) use add;` or
`pub(super) use add as inc;`. These imports bind the definition visible
at the `use` in the same module. A later definition with the same name
does not change the imported macro.

A module can re-export its own `#[macro_export]` macro with a bare
`pub use add;` or `pub use add as inc;`. In Rust 2018 and later a
statement starting with `::helpers::ops::inc!(x);` looks up `helpers`
in Cargo's dependencies even if a local module has the same name.
A conditional block produced by the macro uses the calling crate's
configuration. For example, a logging call can expand to an empty
statement in a build without the logging feature. This also works at
the start of a nested block or after a semicolon there, including when
`trace!(x);` expands to another call such as `logging!(emit!(x))`.
The inner call must be the entire expansion for it to inherit the
statement's semicolon.

A macro definition can carry documentation, lint attributes,
`#[deprecated]` and `#[rustfmt::skip]`. Any other attribute on it
prevents reading the crate, since it could change what the definition
means.

An attribute on an item macro invocation, as in `#[rustfmt::skip]` before
`impl_all! { u8, u16 }`, is an attribute of the invocation. rustc does not
hand it on to the items the macro makes. Documentation, lint attributes,
`#[deprecated]` and `#[rustfmt::skip]` there are read as nothing. Any
other attribute on an invocation prevents reading the crate: it could be
a macro that rewrites the invocation, or a condition that is not known.
An `include!` with attributes is not read either.

With `#[macro_export(local_inner_macros)]`, a name that the macro writes
itself names a macro at the root of the macro's own crate, as
`$crate::inner!(x)` does for `inner!(x)`. The name keeps that root
wherever the invocation is finally made: also when the macro hands
`inner` to another macro, which then writes `$n!(x)`. Nothing is added
to the tokens, so another macro still sees a name, `!` and a group.
Three things follow:

- a name that the macro captured from its caller is looked up where the
  macro is used, and so is a path such as `helpers::inner!(x)`;
- a macro in scope where the outer macro is used is not the one meant,
  and neither is a `#[macro_use]` import or a standard macro such as
  `stringify!`: where the root of the crate has no macro of that name,
  the function that uses the expansion is unsupported, and an item made
  this way prevents reading the crate, as rustc rejects both;
- a macro that such an expansion defines, with one of those names in its
  body, prevents reading the crate.

With Cargo dependency information, `helpers::add!(x)` and
`use helpers::add as inc;` can use exported macros and public re-exports.
A crate root can also declare `#[macro_use] extern crate helpers;` or a
selection such as `#[macro_use(add)] extern crate helpers;`. The
declaration can stand anywhere among the items of the root file. Its
macros are in scope in the whole crate, including the items before it.
One inside a module or produced by a macro prevents reading the crate.
A `$crate`
path inside an expansion resolves functions and nested macro calls in
the defining library, even when an intermediate crate renamed the macro.
A glob such as `use helpers::*;` or `use crate::tools::*;` imports
visible path-based macros, including public re-exports. A macro and a
function with the same name can coexist. An explicit macro import takes
precedence over a glob or a `#[macro_use]` crate import. A glob can
repeat the same export as `#[macro_use]`. Competing definitions from
globs and cyclic glob dependencies remain unsupported.

A function can start with a crate-rooted module import such as
`use crate::{tools as ops};` and invoke `ops::step!(x)` in its body.
The path is checked again after expansion. If another block might
change the meaning of `ops`, the crate stays unread. Imports in
sibling methods belong to those methods alone. An exported macro
can also call a macro through a crate it re-exports, for example
`$crate::tools::step!(x)` after `pub extern crate tools;`.

An item macro can declare the module or enum that a glob imports,
even when the glob comes first. The initial macro index leaves out
globs with an as yet undeclared source. After expansion every glob
must resolve with the required visibility, and every macro expanded
by path must still resolve to the same definition.

A re-export is followed through the dependencies of a dependency. With
`pub use deep::prelude;` in one crate, `pub use middle::prelude::add;`
or `pub use middle::prelude::*;` in the next brings the macro that
`deep` put in its `prelude`, and so does a path through a crate that
was re-exported (`pub extern crate deep;`, then `middle::deep::add`) or
through a public module inside a private one that the root re-exports.
`#[macro_use] extern crate near;` then brings the macro with the rest
of the root of `near`, under the name it has there. This matters for a
name the standard library has too: such a `write!` is the macro of
`deep`, not the standard one. An import whose path goes through a
module that a glob brings, as in `mod m { pub use middle::*; }` with
`pub use m::prelude::add;`, waits for that glob. Where what it names is
then a module of the crate with no macro of that name, the import is
not worked out and prevents reading the crate ("unsupported Rust import
... through a glob").

An import that names an item of a module with glob imports, such as
`pub use self::inner::Item;` beside `mod inner { use super::*; ... }`,
could be the import of a macro that a glob brings into that module. It
waits for the module only when the name is one a macro has, in the crate
or in a dependency, or one that such an import gives to a macro. So a
module can import the items of a child that globs it back, as long as no
macro has their names; when one has, this is "cyclic Rust glob imports".

`#[macro_use] extern crate alloc;` names the standard alloc library
when the build has no dependency called `alloc`. It brings `vec!` and
`format!` into scope. A definition of the same name in the textual
scope or a named import still comes first, as it does in rustc.
Every verdict of such a crate names the assumption that `alloc` is the
standard library, which adds no other macro. A dependency named `alloc`
supplies its own macros instead, and one that was not read (a procedural
macro crate) prevents reading the crate. So does `#[macro_use]` on `std`,
`core` or any crate that is not a dependency of the build.

An immutable local such as `let v: alloc::vec::Vec<u8> = vec![1, 2];`
can be queried with `v.len()` and `v.is_empty()`. An imported or
renamed `Vec` works too. The macro can be qualified as `::alloc::vec!`
or imported under another name with `use alloc::vec as bytes;`.
A local macro with the same name still takes precedence.
Elements can be integer literals, parameters or local variables, up
to 64 bits wide. The type annotation can be
omitted when an element gives the type, as in `let v = vec![x, 2u8];`.
A list of unsuffixed literals defaults to `i32`. An empty list or a
list with locals whose type is still unknown needs an annotation.
Repeats such as `vec![x; 8]` and `vec![x; Packet::WIDTH]` accept an
integer literal or a named `usize` constant as the count. Even a
zero count evaluates the element once and constrains its type.

An immutable local such as `let s = format!("{{{}}}", "é");` also
supports `s.len()` and `s.is_empty()`. Length counts UTF-8 bytes,
four in this example. The template must be a string literal with
only ordinary text, escaped braces and plain `{}` fields. Each field
takes a string literal. Captures, format specifiers and other arguments
leave the function `UNSUPPORTED`.

You can also call these methods directly, as in `vec![x, 2].len()`
and `format!("").is_empty()`. For both `Vec` and `String`, the proof
records the assumption that
Rust may elide allocation and deallocation. When rustc keeps a call
to `__rust_no_alloc_shim_is_unstable_v2`, the verifier executes the
linked instructions. A missing shim or an unmatched call that may
construct or drop the value leaves the function `UNSUPPORTED`.
Access to the buffer, moves and mutation also leave that function
unsupported. The rest of the crate is still read.

`include!("tables.rs");` in item position reads that file as items of the
module that invokes it. A relative path starts at the directory of the
file that holds the invocation, also inside an inline module, and an
included file names its own includes from where it is. The path can be a
plain string literal, or `concat!` of such literals and `env!("OUT_DIR")`,
as in `include!(concat!(env!("OUT_DIR"), "/bindings.rs"));`. `OUT_DIR` is
the `out_dir` that Cargo's `build-script-executed` message records for
the package (see [Cargo builds](#cargo-builds)). cverif does not run the
build script: it reads the file that is in that directory now, and a
file that differs from the one that was compiled shows as a mismatch.
Macros and items of an included file are in scope as if written in
place, and locations inside it are reported at the line of the
invocation. These cases prevent reading the crate:

- the file is absent, or the path is written any other way (an escape in
  the literal, another macro or variable in `concat!`);
- `OUT_DIR` is not known: no `--cargo-messages`, no build-script message
  for the package, two runs of its script with different directories, or
  a script that sets `OUT_DIR` itself;
- the invocation has attributes or comes out of a macro expansion;
- the included file declares the file of a module (`mod child;`) or starts
  with an inner attribute;
- an import or an exported macro of the crate has the name `include`,
  `concat` or `env`, or the textual scope defines `concat!` or `env!`.

A macro of the crate named `include` in the textual scope is used as
that macro. An `include!` in an expression or a function body is not
expanded. The file could hold a block with items of its own, so it
prevents reading the crate, as any macro that is not read does (see
below). Reading a source string with `rust::parse_text` has no files to
include.

An item macro from a dependency can emit `mod packet;`, a module with
a literal `#[path]`, or a `#[macro_use]` module. cverif follows those
declarations relative to the file and module that invoked the macro.
Nested files can use imported macros themselves. Missing, ambiguous
or recursive module files prevent reading the crate. Reading a source
string with `rust::parse_text` still requires all modules to be inline.

Expansion handles item and expression invocations, common captures and
nested repetitions. Associated items in traits and implementations,
including `unsafe trait` and `unsafe impl`, are filtered by `cfg` before
their macros expand. Item macros can nest up to 128 invocations deep,
rustc's default recursion limit. A recursive call can define macros
visible to subsequent items in its caller. Expansion also has separate
limits on total work, expression nesting and module depth.
Repeated uses of an imported macro share its definition within a file.
Each invocation still resolves the name and matches the arguments anew.

A doc comment in a macro argument becomes a `doc` attribute before
matching. For example, `/// text` supplies `#[doc = r" text"]` to a
`#[$m:meta]` matcher. Both line and block comments work, including
inner documentation such as `//! text`. An ordinary comment supplies
no tokens. A doc comment in the matcher itself is ignored.

An `item` capture takes an ordinary declaration or
definition with its outer attributes and visibility. In `$($i:item)*`,
each item includes its own semicolon when required, as in `struct Unit;`,
`const N: u32 = { 3 };` or `make!();`. A braced function body or a
`make! {}` invocation leaves any following separator to the matcher.
A forwarded item stays opaque through a `tt` capture. A braced macro in
a signature where the item body could start, or an item used inside
the definition of another macro, can prevent expansion.

A `pat` capture can include alternatives such as
`5..=9 | 17` and stops before a guard or initializer. Use
`$($p:pat_param)|+` to capture separate alternatives. Combining `pat`
and a literal `|` in a matcher is edition-dependent and unsupported.
A forwarded pattern stays opaque to literal matching, even through
a `tt` capture. A `lifetime` capture keeps its spelling and can name
a label at the call site. An `expr`, `ty` or `path` capture ends where
rustc ends it:

- a type or a path ends after its own generic arguments, as in
  `Option<Vec<u8>>`, and before a token that is no part of it, such as
  the `=`, `|`, `>` or `{` a matcher asks for next. A function pointer,
  a reference, `dyn` and `impl` with their bounds, a qualified path such
  as `<T as Trait>::Out` and a macro in type position are followed.
  A `ty` capture also accepts lists of bounds such as `A + B`,
  `?Sized + Send`, `'a + Send` and `for<'a> Fn(&'a T) + 'static`.
  Matching the fragment does not require modelling the type when the
  expansion discards it.
- A `ty` or `path` capture can end inside a joined token.
  Both `Vec<u8>= x` and `Vec<Vec<u8>>= x` leave `=` for the matcher.
  In `Vec<u8>>= x` the remaining token is `>=`. Each arm starts with
  the original tokens, so a later `tt` arm still sees `>>=` whole.
- In an expression, `<`, `<<`, `|` and `||` after an operand are
  operators, as in `a < b` and `x | 1`. Where an operand is expected, `<`
  opens a qualified path and `|` the parameters of a closure, and the
  commas in either do not end the expression. The type after `as` takes
  its generic arguments, and so does the result type of a closure.
  A repetition such as `$($t:ty, $msg:expr)*` can start the next type
  with a name immediately after a literal, as in `u8, "a" u16, "b"`.

If cverif cannot determine the extent, it reports "ambiguous Rust macro
fragment boundary". This can happen with a `<` or `|` after an
unrecognized token in an expression.

rustc tries the arms of a macro in order. A fragment that it starts
on and cannot parse is an error of the build. A `ty` or `path` capture
can appear in any arm, as in
`($t:ty) => ...; ($t:ty, $($l:lifetime)?) => ...`. The matcher checks
what follows the parsed type to decide whether the arm matches.
A `path` begins with a name or `::`, never with the `<` of a qualified
path. If several arms could match, cverif refuses types beginning with
edition-dependent names such as `async`, `await`, `try` or `gen`.

A forwarded type stays whole. In `choose!(x $t)` with `$t:ty` bound to
`&u32`, the expression `x` ends before the type. Writing `choose!(x &u32)`
directly gives a single expression. The same rule keeps the leading
`::` of a forwarded path inside the path. A forwarded path matches
`path` and `ty`, and can start a list of bounds in a `ty` capture. An expression,
a literal or a block begins no type. With competing arms, an `expr`
capture can take a literal, a name whose meaning is independent of
the edition, or a forwarded expression, literal or block. A path of such
names can end in a call, as in `limits::upper(x, y)` or
`first::<u32, u8>(x, 0)`. Commas inside the call, its type arguments or a
qualified path such as `<T as Metric<A, B>>::SIZE` stay in the expression.
Fields and method calls can follow an operand. For example, a macro with
one-argument and two-argument arms can forward `$pair.lo, $pair.hi`
from the first arm to the second.

An `expr` arm can match `_` or `const { 4 }` as a whole argument
when the macro was defined in Rust 2024. Earlier definitions and
`expr_2021` fragments leave these arguments for later arms. This
distinction applies only at the top level. For example,
`(const { 4 })` matches either fragment. A public re-export keeps
the edition of the original definition. Where this rule decides
between arms, cverif needs the definition's edition. It also leaves
the choice unresolved for generated definitions and for block-local
definitions after an expansion has mixed editions.

A closure such as `|x, y| x ^ y` or `move || x.rotate_left(3)` counts
as one argument in competing arms. Its body can be a block or a simple
expression. Simple operands can be joined by `+`, `-`, `*`, `/`, `%`,
`&`, `|`, `^`, `<<` or `>>`. Comparisons and the boolean operators
`!`, `&&` and `||` work in predicates such as `check!(x < y && y != 0, x)`.
A comparison with a qualified name such as `x < <T as Metric<A, B>>::SIZE`
keeps the comma inside the type arguments. An operand can include
parentheses, indexing, calls with explicit type arguments and casts,
as in `(x as u8) as u32` or
`p.cast::<u8>() as usize`. Commas in a cast target such as
`*const Pair<A, B>` stay with the type. An incomplete cast, a split
closing angle or an edition-dependent name in the type can still
prevent choosing an arm.

Lint attributes on statements,
expressions and match arms leave evaluation unchanged. A `meta` capture
can carry an attribute path, delimited arguments or a literal name-value
pair. A `vis` capture takes `pub`, a restriction such as `pub(crate)`,
`pub(super)`, `pub(self)` or `pub(in path)`, or nothing. Another
parenthesis after `pub` stays with what follows, such as the fields of
`pub (u32)`. At the end of the input it matches nothing, not even the
empty visibility. A forwarded visibility stays opaque even when empty.
It can be captured again by `vis` or `tt`, or begin an `item` capture.
A literal `pub` cannot match it. One that reaches the definition of
another macro, or a capture that needs its syntax read such as `ty`,
prevents reading the crate. Generated items use the same `cfg`
selection as ordinary source items. Local variables and labels introduced
in an expansion have their own scope. Captured
tokens keep the caller's scope, including when forwarded to another
macro. Fragment matching and hygiene remain partial. Unsupported
expansions can leave an expression unreadable or prevent reading the
module. The `cfg!` macro uses the same
build predicates as `#[cfg]`.

cverif never runs procedural macros. A library can re-export custom
derive names through `#[macro_use] extern crate` and `pub use` when the
Cargo build identifies the exporting crate and its source declares
only explicit, nonstandard derive names starting with a capital letter.
For example, `prost` re-exports the `Message` derive alongside a trait
of the same name. cverif tracks the macro name separately through globs
and renames. Using `#[derive(::prost::Message)]` prevents reading
the consuming crate directly. You can [check its saved expansion](#checking-a-saved-rust-expansion).
Unreadable declarations, root item macros,
conditional exports and attributes that could change the exports
keep the macro crate opaque.

A macro that is still in the text of an item once expansion is over is
not read, and neither is what it makes. An item written in a block
reaches as far as rustc lets it: an `impl` there holds for the whole
crate, and a `#[macro_export]` definition is a macro of the crate root.
So `dep::attach!(Guard)` in one function could give `Guard` a destructor
that every other function runs. Such a macro prevents reading the crate
("unexpanded Rust macro 'dep::attach!' on line 5 may add items to the
crate") unless it is known to add no item. The message goes on with what
is known of the crate the path starts in, once the imports of the module
are followed:

- its source is not given. A `macro_rules!` macro of a dependency is
  read, and expanded, with the messages of the Cargo build
  (`--cargo-messages`, `--cargo-metadata`);
- the build has a procedural macro crate of that name (Cargo's messages
  mark its target `proc-macro`). A procedural macro is a program the
  compiler runs, and what it writes is never read. The same is said of
  an attribute or a derive under the name of such a crate;
- the crate was read and has no `macro_rules!` macro under the path,
  which is what a re-exported procedural macro looks like;
- the crate could not be read, for the reason its own message gives;
- the name is `core`, `std` or `alloc`, and the macro is not one of
  those listed below or the name is not known to be the library's
  there.

A macro of the crate itself is refused where its definition or its
arguments could write an item, as described below, and nothing is said
of a bare name that no import binds. The macros known to add no item
are:

- a macro of the standard library that makes an expression of its
  arguments, a literal or assembly: `assert!` and its relatives,
  `panic!`, `unreachable!`, `todo!`, `unimplemented!`, `matches!`,
  `write!`, `writeln!`, `format_args!`, `concat!`, `stringify!`, `line!`,
  `column!`, `file!`, `module_path!`, `env!`, `option_env!`,
  `include_str!`, `include_bytes!`, `compile_error!`, `cfg!`, `try!`,
  `core::pin::pin!`, `core::task::ready!`, `core::ptr::addr_of!`,
  `core::ptr::addr_of_mut!`, `core::mem::offset_of!`, the three
  assembly macros of `core::arch`, `vec!` and `format!` of alloc, and
  `print!`, `println!`, `eprint!`, `eprintln!` and `dbg!` of std. The
  name has to be the library's: a bare name that no import and no macro
  of the crate takes, a path through `core`, `std` or `alloc` where that
  name is known to be the library, or an import of one of those, also
  inside the block. A block import such as `use Choice::*` brings
  only variants when `Choice` is an unshadowed enum declared in the
  same module. In a nested module this requires Rust 2018 or later.
  In a module that an attribute leaves out, `core`,
  `std` and `alloc` are the libraries where nothing in the text of the
  module declares or imports such a name, so `core::assert!(..)` in a
  `#[cfg(feature = "std")] mod imp;` is passed over as `assert!(..)` is.
  `include!` is not in the list, and neither is a standard macro that is
  not named here;
- a `macro_rules!` macro whose definition is read, where one invocation
  could not be expanded. A `macro_rules!` macro only arranges the tokens
  of its definition and of its arguments. Where neither holds `impl`,
  `macro_rules`, a `#`, or a `!` that could follow a name or a captured
  fragment, no expansion holds an impl, a macro definition, an
  attribute or another macro. A `#` of the definition is allowed where
  the attribute it begins is written out there and is built in:
  `#[inline]`, `#[cold]`, `#[must_use]`, `#[doc ...]`, `#[deprecated]`,
  `#[cfg(...)]` or a lint level, with the name followed by `]`, `(` or
  `=`. A transcription copies the tokens of a definition in order, so
  that `#` stands before the same bracket in every expansion, and
  rustc rejects a macro under the name of a built-in attribute. A `#`
  among the arguments, one before a captured name (`#[$name]`), and
  one before a path or a `cfg_attr` are refused.

The function that holds such a macro is unsupported where the macro is
not one the front end evaluates, and the rest of the crate is read. The
arguments of a macro that stays are checked like any other text of the
item: an `impl` in a block there, or another macro, is seen.

An attribute inside an item follows the same rule, since an attribute
macro or a derive writes what it likes in place of the item it stands
on ("unexpanded Rust attribute 'dep' inside an item on line 4"). Read
as before are the built-in attributes (lints, `#[inline]`, `#[cold]`,
`#[repr]`, `#[doc]`, `#[must_use]`, `#[deprecated]`, `#[no_mangle]`,
`#[link_section]` and the like, `#[cfg]`), `#[rustfmt::skip]` and the
`diagnostic` attributes where no name of the block is `rustfmt` or
`diagnostic`, the derives of `Clone`, `Copy`, `Debug`, `Default`, `Eq`,
`Ord`, `PartialEq`, `PartialOrd` and `Hash` where those names are the
standard ones, and a `#[cfg_attr]` whose condition is known to be false
or whose attributes are all of these. Anything else prevents reading
the crate: an attribute under a path, a derive of another crate,
`#[macro_export]` on a definition in a block, `#[path]` on a module of
a block. The attributes on the fields of a struct and the variants of
an enum are no macros and are not concerned.

A `macro_rules!` definition at a statement boundary in a function can
be used from there to the end of the block, ahead of a same-named
macro from the module, an import or a dependency. A macro such as
`macro_rules! add { ($x:expr) => { $x.wrapping_add(3) } }` takes its
operand from the call. When an arm could capture a local or label in
scope at the definition, the function stays unsupported. The expansion
is still checked for items that could affect other functions. A
definition under an unresolved attribute or in a nested token tree
keeps the previous restrictions on unexpanded invocations.

An import that takes the name `derive` or `test` is the attribute from
there on, as both are names of the standard prelude. A crate that has
such an import and uses the attribute is not read ("an import may
shadow the Rust attribute 'derive'").

`matches!` uses the same patterns and guards as `match` and evaluates its
input once. By default, for `assert!`, `assert_eq!` and `assert_ne!`, cverif must prove
the condition on every path reaching the assertion. A possible panic leaves
the function unsupported. Debug variants require a known `debug_assertions`
setting from Cargo or the supplied cfg flags. When disabled, their arguments
can still constrain inferred types but have no runtime effects.
For `panic!`, `unreachable!`, `todo!` and `unimplemented!`, the verifier
must prove the invocation is unreachable. This also works in expressions
such as a final wildcard arm of a match. Formatting and unwinding on a
panic path remain unsupported.

## Borrowed struct layouts

Rust can reorder fields of a struct with the default representation.
For references to such a struct in a standalone crate or a Cargo build,
supply the layout from the exact build with `--rust-layout`. Repeat the option for each
struct. For example, this command uses the layout of a guard in
`arrayvec` 0.7.9 for a particular Thumb build.

```sh
cverif arrayvec.o src/lib.rs --crate-name arrayvec --rust-cfg arm.cfg \
    --rust-layout 'arrayvec::arrayvec::WritebackGuard size=8 align=4 target@0 len@4' \
    --only 'arrayvec::<arrayvec::WritebackGuard as core::ops::drop::Drop>::drop'
```

Use the defining crate, module and struct names. The size, alignment
and each `field@offset` are decimal byte counts. Include every field
once. A field named `size` can be written as `size@0`. The verifier
checks each field's type, alignment, bounds and separation from other
fields. It reports the supplied layout as a build assumption.

For Cargo, use the name of the defining target, even if a dependent
crate imports it under a different name. When several library versions
are present, use the instance name shown by cverif. Exactly one selected
target must match. The defining crate must be readable even in lenient
mode. Unrelated crates can still be skipped.

Obtain these facts independently of the instructions under verification.
For example, the following compile-time checks in the defining module
confirm the values for the guard above. Use the same compiler, target,
configuration and layout options as the build you are checking.

```rust
const _: () = {
    type Guard = WritebackGuard<'static>;
    assert!(core::mem::size_of::<Guard>() == 8);
    assert!(core::mem::align_of::<Guard>() == 4);
    assert!(core::mem::offset_of!(Guard, target) == 0);
    assert!(core::mem::offset_of!(Guard, len) == 4);
};
```

A borrowed struct can also contain a standard `VecDeque` of numbers
or fixed nonempty numeric arrays. Supply the offset of the collection
in the struct, then the offsets of `buf`, `head` and `len` **relative
to the collection**. For example, this input places the length at
byte 16 of the enclosing record.

```sh
--rust-layout 'app::Queue size=20 align=4 limit@0 items@4 items.buf@0 items.head@8 items.len@12'
```

Check both types against the same compiler build, for example with
rustc's `-Zprint-type-sizes`. This accepts a 16-byte deque aligned to
four bytes with an eight-byte buffer descriptor and two four-byte
indices. The verifier models `len()`, `is_empty()`, `truncate(n)` and
`clear()`. For these element types, `truncate(n)` reduces the length to
the smaller of its previous value and `n`. It leaves the head unchanged
even when `n` is zero. Clearing the deque zeroes both length and head.
Both operations leave the buffer unchanged.

For `capacity()`, `front()`, `back()`, `get(i)`, `front_mut()`,
`back_mut()`, `get_mut(i)`, `pop_front()`, `pop_back()`, `push_front(x)`,
`push_back(x)`, `push_front_mut(x)` or `push_back_mut(x)`, also supply
both four-byte word offsets **relative to the buffer descriptor**.
Check the `RawVec` and `RawVecInner` fields for the same build.
When reading capacity, the verifier assumes the stored `RawVec` capacity
has its high bit clear (at most `isize::MAX`). Zero-sized elements,
whose reported capacity is `usize::MAX`, are unsupported.

```sh
--rust-layout 'app::Queue size=20 align=4 limit@0 items@4 items.buf@0 items.buf.cap@0 items.buf.ptr@4 items.head@8 items.len@12'
```

The verifier checks the index against the length before accessing
storage. A successful pop decrements the length, and a front pop also
advances the head with wraparound at capacity. An empty pop leaves the
deque unchanged. Borrowed array elements can contain up to 16,384
numbers. Popping an array by value requires a byte array. For a helper
that returns the resulting `Option<[u8; N]>`, supply its native layout
too. When the compiler leaves a deque method or memory copy out of
line, include the linked code so the verifier can check the helper.

A push evaluates the value once. The verifier then assumes the current
length does not exceed the capacity and checks whether the two are
equal. With space available, it writes the element into
the wrapped slot and increments the length. A front push also moves
the head back one slot. The `push_front_mut` and `push_back_mut` methods
return a mutable reference to the newly written element, so the caller
can fill a frame in place. The verifier reports the assumption that the
destination slot lies outside the deque descriptor. In a function
taking the deque holder by mutable reference, it also assumes that
shared byte-array parameters stay disjoint from the slot and the
updated descriptor fields during that call. Raw pointer parameters
receive no such protection.

If the deque can be full, including at zero capacity, the growth path
remains open and the verifier reports `BOUNDED` when the other paths
agree. A difference on another path can still produce `MISMATCH`.
A guard such as `q.len() < q.capacity()` rules out growth. A separate
application limit alone does not establish spare capacity. Allocation,
growth and dropping an owned deque remain unsupported.

A byte deque can append a named shared `&[u8]` parameter with
`q.items.extend(data.iter().copied())`. Supply the same buffer offsets
as for a push. The verifier checks how much space is available, copies
the bytes in order across the end of the buffer if necessary, and
updates the length. The head stays in place. The following example
also rules out growth.

```rust
fn put(q: &mut Queue, data: &[u8]) -> bool {
    if data.len() > 3 || data.len() > q.items.capacity() - q.items.len() {
        return false;
    }
    q.items.extend(data.iter().copied());
    true
}
```

The verifier assumes the deque begins with a valid head and length
and its storage lies outside the descriptor. The input slice remains
readable throughout the call, so its bytes cannot overlap the length
field or the destination bytes. A reassigned slice must still match
the pointer and length of a shared input. A raw pointer or mutable
slice alone does not establish this. Variable copy lengths up to
16 bytes can be checked by enumerating the lengths. Longer variable
copies and possible growth keep the result `BOUNDED` when the checked
paths agree. A known constant length can also use the ordinary inline
copy limit, provided each part of a wrapped copy can be checked.

For a tuple struct, use each field's zero-based declaration index.
For example, in this build of
`struct Reports(usize, VecDeque<[u8; 64]>);`, the deque in field
`1` comes first in memory and field `0` starts at byte 16.

```sh
--rust-layout 'app::Reports size=20 align=4 0@16 1@0 1.buf@0 1.buf.cap@0 1.buf.ptr@4 1.head@8 1.len@12'
```

Alongside these collections, the option accepts scalar fields,
including thin references, in named and tuple structs. Lifetime
parameters are allowed. Type and const parameters and explicit
representations remain unsupported.
Without a layout, borrowing a struct with unspecified field order stays
unsupported.

In the defining crate, an opaque handle `p` can be borrowed as
`&*p.cast::<Header>()` or `&mut *(p.cast::<Header>())` when the build
supplies the layout of `Header`. The cast must be dereferenced and
borrowed immediately. The layout does not enable raw pointer arithmetic
or passing or returning `Header` or a raw pointer to it.

A borrowed fieldless enum without `#[repr]` can also use an explicit
layout. For example, for a build where `Font` uses one byte to store
its discriminant, supply

```sh
--rust-layout 'app::ui::Font size=1 align=1 <variant>@0'
```

Check the enum's size, alignment and discriminant width with the matching
rustc build, for example with `-Zprint-type-sizes`. This fact says that
the tag occupies the entire object and uses declaration order starting
at zero. Size and alignment must agree and be 1, 2 or 4 bytes. The
definition must have 2 to 96 unit variants with implicit discriminants.
The checker can match a value through `&Font` and replace it through
`&mut Font`. A function that takes or returns the enum by value still
requires a supported calling convention.

## Standard-library sources

A binary can contain an instantiation of a default method whose body
lives in the Rust standard library. Use `--rust-src` with the `library`
directory of the **same toolchain that produced the image**. For
example, with the matching toolchain active and its `rust-src` component
installed, the following command also checks the default pinned destructor
emitted for the guard above.

```sh
library="$(rustc --print sysroot)/lib/rustlib/src/rust/library"
cverif arrayvec.o src/lib.rs --crate-name arrayvec --rust-cfg arm.cfg \
    --rust-layout 'arrayvec::arrayvec::WritebackGuard size=8 align=4 target@0 len@4' \
    --rust-src "$library" --rust-panic-abort
```

The current reader handles only the empty default
`core::ops::drop::Drop::pin_drop(self: Pin<&mut Self>)`. It follows
plain module declarations from `core/src/lib.rs` through `ops/mod.rs`
to `ops/drop.rs`. A toolchain without this method, a changed body or a
conditional declaration is unsupported. Omit the option for those builds.

The application must define an ordinary `Drop::drop` implementation
with a known receiver layout. The verifier matches the exact Rust v0
symbol for the trait default and checks the instructions against its
source, including the absence of externally visible writes. The report
records the assumptions that the supplied source matches the build and
that the pinned reference passes as one pointer word. Without this input
the default stays outside the source comparison.

## Checking panic paths

By default cverif requires a proof that each runtime check succeeds.
If a build uses `-C panic=abort` and only the occurrence of the panic
matters, use `--rust-panic-abort` to check both outcomes. For example,
a function returning `a[i]` for a byte slice should return the right
byte when `i < a.len()` and enter a panic routine otherwise.

```sh
rustc --edition=2024 --crate-type=lib --target thumbv7em-none-eabi \
      -O -C panic=abort -C overflow-checks=yes --emit=obj \
      tests/corpus/rust_panic.rs -o checks.o
cverif checks.o tests/corpus/rust_panic.rs --rust-panic-abort --rust-overflow-checks
```

The option supplies `cfg(panic = "abort")`. The verifier compares which
inputs fail, earlier calls, volatile accesses and the contents of external
memory at the panic. It follows local helpers to a recognized `core`
panic routine. In an object file the verifier assumes that an unresolved
panic import terminates execution. In a linked image it runs the panic
code and checks that it ends in an unconditional branch to itself or
a short spin loop using `yield` hints. The linked code must have named,
sized panic routines and leave external memory unchanged.

For `-C panic=immediate-abort`, pass the build's `rustc --print cfg`
output with `--rust-cfg` alongside `--rust-panic-abort`. Rustc reports
both `panic="abort"` and `panic="immediate-abort"` for this mode.
The latter predicate can also be given with `--cfg 'panic="immediate-abort"'`.
In this mode the verifier requires the Thumb `udf #254` instruction
on a failing path. It checks the same prior effects and assumes the
fault terminates execution. Other traps and unresolved panic imports
cannot establish an immediate abort. Ordinary `panic=abort` checks
still require a recognized panic routine.

The proof records the abort assumption and ignores diagnostic arguments.
A different message, location or panic kind can therefore give the same
result. Use the default check if the handler logs, recovers, unwinds or
has other effects that matter.

Supported checks include indexing, arithmetic, assertions, explicit panics
and selected option, result and slice operations. A message with formatting
operands still requires a proof that the failing branch is unreachable.
The abort contract is unavailable for constant-time checks. An unknown
external call or an unrecognized panic handler can prevent a proof.

For a function returning `!` or an empty enum such as `enum Empty {}`,
cverif checks that the body diverges. A final `panic!("bad")` works,
as do branches that both panic. A direct call to such a helper can
appear in one branch of an expression that returns a value in the other.
The verifier checks the call and any writes before the panic, even when
the compiler inlines the helper. Explicit `return` statements in these
functions and imports without a body are unsupported.

## Inline Thumb assembly

For `core::arch::asm!` and named imports of that macro, cverif substitutes
registers into the source template and runs the [Thumb assembler and
executor](assembly.md). The verifier chooses its own registers for `reg`
operands. It also accepts explicit general-purpose registers such as
`"r0"` and integer `const` operands. For example,

```rust
fn reverse(x: u32) -> u32 {
    let y: u32;
    unsafe {
        core::arch::asm!("rev {out}, {input}",
            out = lateout(reg) y, input = in(reg) x,
            options(nomem, nostack, pure, preserves_flags));
    }
    y
}
```

Use side-effect-free 32-bit integer or raw pointer inputs and explicitly
typed local outputs. Operands can use `in`, `out`, `inout`, `lateout` and
`inlateout`.
Raw register names in instructions require an explicit register operand.
A late output can share an input register, so a later instruction that
still needs the original input can prevent verification.

Supported templates contain straight-line integer instructions, hints,
selected system instructions, single-register loads and stores, and
`ldrd` and `strd` with both transfer registers specified. A single-register
transfer can use a base register and an immediate or register offset,
including a scaled index. Paired transfers use a word-aligned address
and an optional immediate offset in multiples of four. Both words share
memory with the surrounding Rust code.

```rust
unsafe fn read_word(ptr: *const u32) -> u32 {
    let x: u32;
    unsafe {
        core::arch::asm!("ldr {0}, [{1}]", lateout(reg) x, in(reg) ptr,
            options(readonly, nostack, preserves_flags));
    }
    x
}
```

The default includes a memory clobber. `readonly` permits loads and
forbids stores. `nomem` forbids both. Use `pure` with either option
and an output. The other supported options are `nostack` and
`preserves_flags`. Address writeback, exclusive or peripheral accesses,
stack access, branches, labels, carry inputs, `sym` and `clobber_abi`
remain unsupported.

A [supervisor call](assembly.md#system-instructions) (`svc`) requires
the default memory clobber and explicit registers (`"r0"` through
`"r3"` or `"r12"`) for all register operands. For example, this call
passes a pointer to a local array and discards the returned register.
The verifier checks both words before the call and allows the handler
to change them.

```rust
unsafe fn request(x: u32) -> u32 {
    let mut pair = [x, 7u32];
    let p = pair.as_mut_ptr();
    unsafe { core::arch::asm!("svc #2", inout("r0") p => _, options(nostack)) }
    pair[1]
}
```

## Naked Thumb functions

A function marked `#[unsafe(naked)]` can contain one call to
`core::arch::naked_asm!`, including through a named import.

```rust
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub extern "C" fn add_seven(_: u32) -> u32 {
    core::arch::naked_asm!("adds r0, #{n}", "bx lr", n = const 7);
}
```

The macro accepts one or more ASCII template strings, explicit registers
in the instructions and 32-bit integer `const` operands. Double the braces
of register lists or use `options(raw)` on a template without operands.
A direct `b` or `bl` can use a function operand such as
`naked_asm!("b {go}", go = sym add_seven)`. The function must have a known
linker name consisting of a single identifier. The verifier resolves
`export_name` and `link_name` before checking the target.

The [assembly identity check](assembly.md#functions-written-in-assembly)
checks the encodings, including local branch targets and the return
instruction. For `tbb` and `tbh`, it also checks table entries written
as halfword distances between local labels, such as `.byte (3f - 2b)/2`.
It reports `PROVED` with the note *by identity with the asm text* on a
match. Callers treat the function as opaque. Identity alone
leaves a requested constant-time check `INCONCLUSIVE`. Mangled or static
`sym` operands and additional Rust statements remain unsupported.

## Function names and calling conventions

- `#[no_mangle]` and `#[unsafe(no_mangle)]` use the function name. For
  `#[export_name = "mix"]` or `#[unsafe(export_name = "mix")]`, use the
  exported symbol `mix` in `--only`, `--constant-time` and the other options.
  Direct calls in Rust still use the source identifier.
  Literal linker names can include spaces, hyphens and colons, including
  diagnostic names used to detect duplicate crates. Escaped names remain
  unsupported.
- Ordinary non-generic free functions use `crate_name::module::function`
  in the report and on the command line, for example
  `--only mix::fold --constant-time mix::fold:x`. The crate name comes from
  `#![crate_name = "..."]` or the file stem with hyphens replaced by underscores.
  Only complete paths in Rust v0 or legacy mangling match. A nested item
  with the same final name does not count. Ambiguous paths are left unbound.
  Use `--crate-name` for a custom build name.
- For methods of local types, legacy Rust symbols can include the
  module containing the `impl`, the path of the type and the path of
  the trait. Concrete implementations such as `impl Pack<u16>` and
  `impl Mix<u16> for Word<usize>` preserve the arguments. The verifier
  checks the complete spelling, including local record paths and
  `usize` constants. An unread generic impl with a possible primitive
  parameter name can make these paths ambiguous.
  A legacy symbol for a trait's default method omits the implementing
  type. The verifier only matches this form in a relocatable object
  with one source crate, all trait implementations accounted for, one
  implementation of that trait and a unique address. Rust v0 symbols
  include the implementing type.
- A module, type or trait can share its name with a function, constant
  or static. Legacy symbols cannot distinguish an item nested in that
  value from an item under the same module, type or trait, so the
  verifier leaves those paths unbound. Rust v0 preserves the distinction.
- Legacy symbols for generic functions omit concrete arguments. For
  local free functions, methods of generic impls and `Future::poll`,
  the verifier can distinguish specializations in a single crate's
  relocatable object. For methods it supports direct parameters of
  the owner in declaration order, as in `impl<T> Pack<T>`, with an
  optional non-generic local trait. Each specialization must have
  a distinct set of callers with unmangled global names, and no caller
  can use two specializations of that item. Direct Thumb branch
  relocations must account for exactly those callers. Each caller and
  target must occupy its own section without aliases. If any symbol or
  caller is missing or ambiguous, the whole group stays unbound.
  These relocations identify the code to check. The verifier still checks
  the instructions and their effects.
- An `impl` inside a block can give a type of the crate a destructor or
  a method that takes precedence over a trait method throughout the crate.
  An anonymous unit constant such as
  `const _: () = { impl Drop for Guard { ... } };` can group several
  impls under one `cfg`. The verifier reads them in the enclosing module
  when the condition is decided and the block contains only impls.
  A local import or type alias could change which type an impl applies to.
  A block can also declare a unit struct, implement traits for it and
  expose it through an associated type such as `type Output = Marker;`.
  The verifier reserves that implementation and leaves the associated
  type unresolved. A module item also named `Marker` remains distinct.
  A projection macro can group helper structs, empty marker traits and
  checking functions with methods of an outer type. The helper names
  stay local. The verifier reserves those methods, including methods
  emitted by nested macros, so an unsupported projection cannot be
  mistaken for a trait method with the same name. A destructor in
  such a block still prevents reading the crate.
- An impl for a type declared in the same block stays local. The same
  holds for a marker assertion at the start of a block such as
  `trait Check: Sync {} impl Check for Word {}`. The trait and the impl
  must both be empty. These cases let the verifier read the rest of the
  crate even if the enclosing function remains unsupported. Other impls
  in blocks can prevent reading the crate ("unsupported Rust impl inside
  a block"), including those a macro produces. See "Modules and macros"
  for the checks on macros that remain unexpanded.
- Block-local `use` declarations can name known `core` and `std` items
  or functions and constants reached through `crate`, `self` and `super`.
  Groups and aliases such as `use core::task::{Poll, ready as require};`
  are visible throughout their block, including before the declaration.
  Closures retain imports from their definition. A nested block can
  introduce a different alias while `self::name` still names the module
  item. Block-local glob imports, anonymous imports and unresolved
  targets stay unsupported.
- Concrete type aliases inside a block are visible before the declaration.
  A local alias can name another alias or a struct declared later in the
  block. For example, `type Buffer = [Word; N];` can precede both
  `type Word = u16;` and `const N: usize = 4;`. Nested blocks can shadow
  the alias. Closures use the binding at their definition, and `self::Word`
  still names the module item. An alias keeps the original type's methods
  and layout requirements.
- Generic type aliases can declare type and `const N: usize` parameters at
  module or block scope. Trailing defaults can use earlier parameters.
  For example, `type Buffer<T = u8, const N: usize = 4> = [T; N];`
  makes `Buffer` an array of four bytes. `Buffer<u16>` changes the element
  type and `Buffer<u16, 2>` also changes the length. With
  `type Pair<T, U = T> = (T, U);`, `Pair<u16>` has two `u16` fields.
  Explicit arguments resolve at the use site. Defaults and the target
  use the alias's defining scope, including local constants and qualified
  paths such as `self::Word`. In expressions, the verifier cannot assume
  that inference chose a default in a call like `Alias::new()`.
  Aliases can refer to other aliases, forward arguments to generic records,
  and use supported arrays, pointers, tuples, `Option` and `Result` types.
  Expansion stops at 24 levels or 128 applications. Cycles, forward
  references between parameters, bounds and const expressions beyond
  supported array lengths remain unsupported.
  An unresolved inherent impl on a generic alias can block implicit
  method calls with the same name. An explicit trait path still identifies
  which implementation to use.
- Inherent methods use the type's original path, such as
  `app::packet::Header::read`. Calls can use `Self`, a named import or a
  type alias. The v0 symbol has to identify that owner and item as a method.
- A local struct can implement `Neg` for unary `-`, `Not`
  for unary `!`, and the binary arithmetic, bitwise and shift traits
  in `core::ops` or `std::ops`. A unary operation consumes the struct and
  can return a different type through `Self::Output`. For example,
  `impl Add for Word` and `impl Add<u32> for Word` can coexist. The
  verifier evaluates both operands from left to right and checks the
  selected method with its declared `Output` type. The right operand can
  be the same struct, another concrete struct or a supported primitive.
  An inherent `add(self, ...)` wins for `word.add(x)`, while `word + x`
  and `Add::add(word, x)` use the trait implementation. A qualified path
  such as `<Word as Add<u32>>::Output` can name the result type.
  The usual by-value layout and ABI limits apply. Borrowed operands and
  ambiguous operand types such as competing `Add<usize>` and `Add<u32>`
  remain unsupported for infix calls.
- An operator implementation on a generic struct is specialized for the
  concrete owners named in the source. For example, in
  `impl<T: Add<Output = T>> Add for Word<T>`, the verifier checks
  `self.0 + rhs.0` as unsigned addition for `Word<u32>`. An implementation can specify
  `Add<T>` or use a `const N: usize` parameter in the body. Type aliases
  preserve the original owner, including the distinction between
  `Word<usize>` and `Word<u32>`. Each type or const parameter must be
  determined by the owner. Scalar operator bounds support a right operand
  and an `Output` of the same type as the parameter. Bounds requiring a
  trait solver and parameters inferred only from the right operand remain
  unsupported.
- The corresponding compound assignments use their own traits, such as
  `AddAssign` for `+=` and `ShlAssign` for `<<=`. Each method takes
  `&mut self`, a concrete right operand by value, and returns unit.
  For an overloaded assignment, the verifier evaluates the destination
  address once before the right operand. The method then updates that
  place. Built-in assignments on primitives evaluate the right operand
  first.
- Built-in `#[derive(PartialEq, Eq, Clone, Copy)]` on a local struct
  or a fieldless enum with an explicit integer representation can
  supply `==`, `!=`, `eq`, `ne`, `clone` and `clone_from`. This includes
  tuple structs, concrete generic instances and calls through `T: Eq` or
  `T: Copy`. Use a qualified call such as `<H as PartialEq>::eq(a, b)`
  when an inherent method or another trait has the same name. The
  verifier checks separately emitted methods by their Rust v0 symbols.
  Equality short-circuits in declaration order. Cloning copies fields
  into fresh storage and leaves padding unspecified. Supported fields
  include primitive numbers, booleans, small arrays and nested records
  with the corresponding derive. The verifier limits recursive expansion
  to 128 components including the enclosing record. A field with a
  user-defined implementation can prevent expansion. A derive imported
  from an unknown module prevents reading the crate. An imported
  trait or type alias declared in this crate or a resolved Cargo
  dependency can share a name with a derive. For example, `#[derive(Hash)]` still names the standard
  macro when `use crate::Hash;` brings only a trait into scope.
- `#[derive(Default)]` initializes each field in declaration order. A
  nested field can use its own derive or a supported handwritten
  `impl Default`. This includes calls such as `Header::default()`,
  `<Header as Default>::default()` and `T::default()` with `T: Default`.
  The absolute paths `::core::default::Default` and
  `::std::default::Default` work in implementations and calls where
  the library name is unambiguous. In a saved expansion, cverif reads
  the implementation body, including the default call for each field.
  A return type, argument, annotation or later use of a local can supply
  the type of `Default::default()`. Struct updates such as
  `Header { tag, ..Default::default() }` evaluate the base once after
  the explicit fields. Blocks can define concrete structs and derive
  `Default` on them. On a fieldless integer-representation enum, the
  derive selects the variant marked `#[default]`, including when its
  discriminant is negative. The usual layout and calling convention limits apply.
  Standalone default values also include numbers, booleans, characters,
  raw data pointers, supported options, tuples of up to 12 elements and
  arrays of 1 to 32 elements. Expansion stops at 128 components.
- A local trait with a concrete implementation can use static dispatch,
  including default methods and qualified calls like `<H as Read>::delta(h)`.
  With `Read::delta(h)` the first argument determines the receiver type.
  Pass an explicit borrow when the method takes `&self` or `&mut self`.
  Associated types such as `Self::Word` and `<H as Read>::Word` can appear
  in signatures and type aliases. Scalar and array constants can come
  from an inherent impl, a trait impl or a trait default. A default body
  resolves `Self::N` through the trait, even when `H::N` is inherent.
  Blocks can declare scalar and array constants and `const fn` items,
  including generic functions.
  Both are visible throughout the block, including before their
  declarations. Constants can appear in array lengths, patterns and
  nested closures. Closures use the constants
  in scope at the definition. A block constant can shadow a module
  constant, which remains accessible by its qualified path. Local
  functions can call one another during constant evaluation, including
  recursively. A generic function uses the constants and type aliases
  visible at its declaration, even when a nested block shadows them.
  Calling a block-local function at runtime or capturing
  an enclosing function’s local variables remains unsupported.
  Anonymous block constants can check compile-time conditions, as in
  `const _: () = assert!(core::mem::size_of::<u32>() == 4);`.
  Each assertion must evaluate to true. A failed or unresolved assertion
  leaves the function unsupported.
  Local generic traits can take primitive type arguments. For example,
  `<H as Get<u32>>::get(h)` and `Get::<usize>::get(h)` may select different
  methods even though both results have the same width on Thumb.
  Generic bounds and default methods can use items inherited through
  simple local supertraits. For example, if `trait Codec: Input {}` and
  `Input` declares `read` and `Word`, a function with `T: Codec` can use
  `x.read()`, `T::read(x)` and `T::Word`. A default body can use
  `self.read()` and `Self::Word`. The concrete implementation of `Input`
  supplies any overrides.
  A supertrait can take fixed primitive types or the child's parameters.
  With `trait Source<T>: Get<T> {}`, a bound of `Source<usize>` selects
  `Get<usize>` even when the same record also implements `Get<u32>`.
  Each level can reorder or repeat parameters, as in
  `trait Child<A, B>: Parent<B, A, B> {}`. A function like
  `fn read<U, R: Source<U>>(x: &R) -> U { x.get() }` can call the
  inherited method on the record when the caller supplies `U`.
  If two paths lead to the same ancestor, it contributes its items once.
  If different traits declare the same name, use a qualified call like
  `<T as Input>::read(x)`. Missing local impls, cycles, projections such
  as `Parent<T::Word>` and trait declarations with `where` clauses can
  prevent resolution.
  An empty enum such as `enum BigEndian {}` can own static methods and
  associated items. This allows `BigEndian::read(x)` and
  `<BigEndian as Codec>::read(x)` without assuming any values or layout
  for the empty enum. Ambiguous lookup and unresolved overrides can leave
  a body unsupported.
- A native function can receive `&dyn Trait` or `&mut dyn Trait` for a
  simple local trait. cverif assumes a data pointer followed by a vtable
  pointer. It checks the indirect target at the method's slot and passes
  the data pointer as `self`. The report records the assumed rustc layout.
  After three header words, local supertraits precede the child's methods.
  Each trait instance contributes its methods once in declaration order,
  even when two parents share it. A secondary supertrait with its own or
  inherited methods adds a pointer for upcasting. For example, if
  `Left: Base`, `Right: Base` and `Child: Left + Right`, each with one
  method, the order is `Base`, `Left`, `Right`, a pointer to the `Right`
  vtable, then `Child`. Methods with `where Self: Sized` take no slot,
  including generic helpers. A method taking `self` by value occupies a
  slot but cannot be called through the borrowed object. A `use` alias
  can name the object trait or one of its local supertraits.
  A local trait can take type arguments such as `&dyn Input<u32>`.
  If `Input<T>` declares `fn read(&self, x: T) -> T`, that object passes
  and returns a `u32` at the call. Arguments can be `u32`, `i32`, `usize`,
  `isize` or aliases for those types. Simple bounds such as `T: Copy`
  are checked for each argument. A supertrait can take fixed arguments
  or reuse the child's parameters in any order. The verifier follows up
  to 256 trait instances per object. If multiple ancestors declare the
  same method, name its declaring trait, as in `Left::read(op, x)`.
  For `trait Both: Input<u32> + Input<usize> {}`, the two instances have
  separate slots even on a 32-bit target. Select one with
  `Input::<u32>::read(op, x)` or `<dyn Both as Input<usize>>::read(op, n)`.
  These qualified calls require explicit trait arguments. The receiver
  must already have the specified object type. Upcasts can change the
  vtable pointer and remain unsupported.
  For a trait declaring `type Word;`, a parameter such as
  `&dyn Input<Word = u32>` or `&mut dyn Input<Word = i32>` supplies the
  type for `Self::Word` in method parameters and results. Local
  supertraits can declare these types too. Each associated type needs
  one unambiguous binding to one of the same word types. Bindings follow
  the positional arguments, as in `&dyn Codec<u32, Output = i32>`.
  The verifier assumes associated types take
  no vtable slots. A parent containing only type declarations contributes
  no upcast pointer unless it inherits methods. Const parameters, unknown
  bounds, bounded or generic associated types, unresolved ancestors,
  other generic methods and ambiguous lookups can prevent this check.
- Function pointers such as `fn(u32) -> u32` and `unsafe extern "C" fn(i32)`
  use 32-bit integer arguments with a 32-bit integer or unit result.
  The verifier compares both the call target and its arguments. The same
  argument and result restrictions apply to dynamic methods after `self`.
- Generic free functions are specialized at source call sites. The front
  end can infer types and scalar const arguments from typed operands.
  For example, passing a `&Buffer<usize, 4>` to a parameter declared as
  `&Buffer<T, N>` determines both `T` and `N`. Inference also follows raw
  pointers, tuple fields and the payloads of supported `Option<T>`,
  `Poll<T>` and `Result<T, E>` types. Shared and mutable slice arguments
  can supply the element type in `&[T]` and `&mut [T]`. Generic bodies
  can use `len()` and `is_empty()` on these slices. Only fixed arrays
  supply a compile-time length. A typed binding or a function's declared
  return type can also constrain a call whose result is a scalar `T` or
  a fixed array such as `[T; N]`. For example, `let a: [u16; 4] = fill(7);`
  determines both arguments of `fn fill<T: Copy, const N: usize>(x: T) -> [T; N]`.
  This works for a direct initializer, explicit return or final expression.
  A direct argument to an ordinary free function in the same crate can
  also use the parameter type. For example, in `consume(fill(7))` with
  `fn consume(a: [usize; 4])`, the inner call gets `T = usize` and `N = 4`.
  Type aliases in the parameter resolve in the module declaring `consume`.
  A cast, operator, index or method after the call stops result inference.
  Use `fold::<u32, 4>(a)` when inference cannot determine both arguments.
  Type aliases preserve the distinction between `usize` and `u32` for
  symbol lookup. Lifetime parameters do not affect the machine calling
  convention.
  A type argument can itself be a fixed array, native scalar tuple,
  reference, raw pointer or a supported tagged `Option`, `Poll` or `Result`.
  For example, `pass::<[u8; 4]>(a, b, flag)` and `pass::<&mut [u8]>(a, b, flag)`
  have distinct Rust v0 symbols. Pass an explicit type argument when
  pointer or slice mutability is unavailable from the caller's signature.
  The usual layout and calling convention restrictions still apply.
- Generic free functions can call `cmp`, `min`, `max` and `clamp` on an
  integer, `bool` or `char` parameter with a standard `Ord` bound.
  A `PartialOrd` bound also works for floating-point comparisons such as
  `fn ordered<T: PartialOrd>(x: T, y: T) -> bool { x.partial_cmp(&y).is_some() }`.
  Qualified calls such as `T::eq(&x, &y)` and `<T as Ord>::cmp(&x, &y)`
  require the corresponding trait or a bound that implies it.
  Bounds can appear inline or in a `where` clause. A direct parameter,
  local copy or borrow keeps its own bounds even when two parameters
  specialize to the same type. Unknown traits and predicates on references
  or associated types can prevent method lookup.
- Concrete structs can implement `AsRef<[u8]>` and `AsMut<[u8]>` or
  the same traits for other numeric slices. The verifier follows the
  method body to determine the buffer and length. An inferred call
  such as `buf.as_ref()` requires a unique implementation, including
  any alternatives whose bodies the verifier cannot read. An explicit
  call such as `<Buffer as AsRef<[u8]>>::as_ref(buf)` selects that
  particular implementation.
- A parameter such as `T: AsRef<[u8]>` can receive a numeric array or
  a borrowed slice. For `[u8]` the standard implementation on `&str` and
  `&mut str` exposes the UTF-8 bytes. String and byte string literals
  retain distinct types such as `&str` and `&[u8; 4]` when passed directly
  or copied through a local. A call to `input.as_ref()` uses the original buffer
  and length when the standard bound matches its element type. The same
  applies to a `where` clause. Forwarding `input.as_ref()` to a generic
  helper preserves the shared slice type, even when the input is mutable
  or the result passes through a local. Explicit range borrows such as
  `&x[..]` and `&mut x[1..]` also supply their mutability when the element
  type is known. Unknown mutability and competing trait definitions can
  prevent this check.
- A generic function can borrow a concrete record through a local trait
  bound, such as `fn read<T: Input>(x: &T) -> T::Word { x.read() }`.
  Direct parameter calls, associated items and qualified calls use the
  bound even if the concrete record has an inherent item of the same name.
  Bounds can use a `where` clause and equalities like `Input<Word = u32>`.
  In `Child<usize, Word = u32>`, the argument selects `Child<usize>`
  before the verifier checks the inherited `Word` type.
  A direct equality can also supply a primitive type argument. In
  `fn read<U, R: Input<Word = U>>(x: &R) -> U { x.read() }`, the caller's
  argument determines `R`. The selected implementation of `Input` then
  determines `U`, preserving the distinction between `usize` and `u32`.
  Positional arguments to the trait must already be known. Multiple
  equalities for the same type parameter must agree.
  A free function can also use borrowed `&impl Input` or `&mut impl Input`
  arguments. Each such argument has its own inferred record type.
  Local bindings such as `let input = x;` preserve the parameter's
  bounds. When two parameters specialize to the same concrete type,
  each keeps its own method lookup. Return-position `impl Trait` and
  bounds that need a general trait solver remain unsupported.
- Generic structs can use primitive types, named records with known
  layouts and `usize` lengths. Examples include `Counter<u32>`,
  `Holder<Word>` and `Buffer<u8, 16>`. The front end specializes inherent
  methods and local trait implementations for the owners named in the
  source. A constructor can use `Counter::<u32>(x)` or take its type from
  an annotation, a direct call's parameter or the return type of a
  function ending with the constructor. V0 symbols identify the
  owner and its arguments, as in `app::Counter<usize>::read`.
  In `impl<T: Input> Holder<T>`, `self.inner.read()` uses the declared
  bound if `inner` has type `T`. A method or impl can also specify
  `where T: Input`. A local borrow such as `let x = &self.inner;`
  preserves that lookup. Use `<T as Input>::read(x)` to name one of
  several competing bounds. Method calls that need primitive trait
  substitution or an unknown receiver type remain unsupported.
  A method call is the first method the receiver fits as it is written,
  then borrowed, then mutably borrowed, and after those the same three
  for what a reference points to. At each step a method of the type
  itself comes before one of a trait in scope, and the name alone
  decides. So a method of the crate that borrows its receiver stands
  behind every method of that name that a trait in scope has at an
  earlier step. For an iterator `it` with a `count(&self)` of its own,
  `it.count()` is `Iterator::count`, which takes the iterator as it is.
  This also holds when the implementation names the trait through a
  prelude module such as `core::prelude::v1::Iterator` or uses a raw
  identifier such as `core::iter::r#Iterator`. A path through a Cargo
  dependency can name the same trait under an alias, as in
  `pub use core::iter::Iterator as Steps;`.

  A call is read as the method of the crate only where no trait in scope
  can have one before it, and is unsupported otherwise ("the method
  'max' of the crate borrows its receiver, and `Ord::max` of the prelude
  is found before it where the receiver's type implements `Ord`"). The
  refusal names both methods. What decides:

  - A method of the same name with another number of parameters is not
    the one the call names: rustc would not compile the call as that
    method's.
  - A trait of the crate is in scope in its own module and wherever an
    import brings it, by name, by a glob or in a block. Its declaration
    says how each method takes the receiver. The type implements it by
    an `impl` of the crate, all of which are read. An impl for a type
    parameter (`impl<X> Tr for X`, `impl<X> Tr for &X`) holds for every
    type and every reference, whatever its bounds. An impl whose trait
    or type does not resolve to a declaration, such as one for a type
    alias, is taken to be one for the receiver's type.
  - A trait of the standard library is in scope by the prelude of the
    crate's edition or by an import. The verifier has the methods of the
    traits of the prelude, and of `Any`, `Borrow`, `BorrowMut`,
    `CloneToUninit`, `Error`, `Hash`, `Hasher`, `BuildHasher`,
    `RangeBounds`, the formatting traits and the operator traits, as the
    documentation of Rust 1.101 lists them, with how each takes its
    receiver. A type of the crate implements one by an impl of the
    crate, by a derive, or by an impl of the library. Those are `Into`,
    `TryInto`, `Any`, `Borrow` and `BorrowMut` for every type;
    `IntoIterator` for an iterator, `IntoFuture` for a future,
    `ToOwned` for a type that is `Clone` and `ToString` for one that is
    `Display`; `Clone`, `Copy` and `Deref` for every `&T`; and for a
    reference to a type that implements them, the comparison,
    formatting and hashing traits, `AsRef`, `AsMut`, `Iterator` and its
    two subtraits, `Future`, `fmt::Write`, `Hasher`, `Error` and the
    `Fn` traits. rustdoc 1.101 lists no other impl of the library for
    a struct of a crate, whichever of these traits the struct has.
  - A trait of a dependency that an import brings into scope is taken to
    apply where it declares a method of the name that fits an earlier
    step.
  - A trait of the crate that is not read (the text has more `trait`
    than declarations were read) may be one of the module: an impl whose
    trait is not known is then taken to give the type the method.
  - Anything else an import may bring is taken to be a trait with the
    method: an import without a name (`use path as _`), one that does
    not resolve, an item of the library that is neither one of the
    traits above nor one of the modules, types, functions and macros
    the verifier knows to be none ("the import of 'core::ops::Coroutine'
    may bring a trait into scope that has a method 'borrow', which is
    then found before it"), and an item of a crate that is not given
    (`use other::Take;` in a file that is read alone): such a trait may
    have an impl for every type. An import is known to be no trait where
    it names a module, a type or an alias of its crate, and, where every
    `trait` of that crate was read, anything else under a module or a
    type of that crate.

  The verifier has one type for `&T` and `&mut T`. A receiver that is a
  parameter of the function is the reference its type is written to be
  (`x: &It`, `x: &'a mut It`, `&self`, `&mut self`). Any other receiver
  that is a reference, such as a `let` or a parameter whose type is an
  alias, is looked up as both, and the call is read where both name the
  method of the crate. So with `let x = &mut it;`, `x.count()` is
  unsupported for the iterator above: on a `&mut It` it is
  `Iterator::count` of `&mut It`, and on a `&It` it is the type's own.
  Likewise `x.clone_from(y)` is `Clone::clone_from` of the reference
  itself on a `&P`, and `x.eq(y)` is `PartialEq::eq` of `&mut P` on a
  `&mut P`. Name the method by its path (`It::count(x)`) to have it
  read.

  A receiver whose type is a parameter, or `Self` in a method that a
  trait gives a body, implements what its bounds say, which this rule
  does not follow; nor does it follow what a number, a tuple or an array
  implements, for a method that a trait of the crate gives one of them.
  There the name and the number of arguments decide alone: `into`, `try_into`, `into_iter`, `into_future`, `max`, `min`
  and `clamp` for a method that borrows, and `eq`, `ne`, `lt`, `le`,
  `gt`, `ge`, `partial_cmp`, `cmp`, `clone` and `as_ref` for one that
  borrows mutably.
- `extern "C" fn` and `extern fn` use the ARM calling convention. Rust's
  native ABI is unstable. For native functions cverif checks word-sized
  scalars and unit results under an explicit AAPCS assumption.
  `no_mangle` alone does not specify a C ABI. If rustc removes unused
  arguments from a private function, checking its standalone symbol
  against the full source signature can report a mismatch.
- Rustc can specialize a private generic helper for a constant passed by
  its only caller. In a relocatable object with source for every function,
  cverif can retry a standalone mismatch by following that call in both
  source and machine code. A result marked `as called from read` covers
  the helper in that caller only. Both bodies must be reached and the
  caller must be proved. This requires one direct reference in the expanded
  crate, a local symbol with no aliases and an ordinary free function as
  the caller. Public helpers, address-taken helpers, unread functions and
  assembly can prevent the retry. Selecting the helper alone with `--only`
  retains the standalone check.
- A Cargo dependency can also supply a public generic whose machine code
  is local to the object that instantiated it. The compiler can optimize
  that copy for arguments shared by several callers. To retry a mismatch,
  cverif requires a unique instantiating crate in the v0 symbol, separate
  function sections, and one unconditional direct call from each selected
  caller. The calling functions must account for every relocation to the
  helper. The retry checks the helper inside each caller in both source
  and machine code. An `as called from` result covers only the behavior
  observable through those calls. Exporting the symbol, taking its address
  or omitting a caller leaves the standalone check in place.
- For native functions and methods with `#[track_caller]`, cverif assumes
  rustc passes the caller location in an extra word after the declared
  arguments. Its value remains unconstrained. Implementations inherit the
  attribute from a local trait method. A tracked function that can panic
  still needs the [abort contract](#checking-panic-paths) to compare
  failing paths. Reading `core::panic::Location::caller()`, converting a
  tracked function to a function pointer and comparing a call without
  following the tracked body remain unsupported.
- For native 8-bit and 16-bit integers, the verifier leaves upper bits
  of incoming register and stack words unconstrained and checks only the
  low bits of the result. Standalone `bool` arguments and results use
  a full word containing zero or one. This also applies to fieldless
  `repr(u8)` enums with exactly the discriminants 0 and 1. Signed
  `repr(i8)` enums still use a byte under the native ABI.
  For the C ABI, integer arguments
  and results smaller than a word are sign- or zero-extended as AAPCS
  requires.
- Native `i64` and `u64` use AAPCS doubleword alignment, with the low
  word first. Native tuples and `#[repr(C)]` structs with two integer
  fields pass each field as a separate scalar argument in field order.
  A 64-bit field starts at an even register or an 8-byte stack boundary.
  When both fields are at most 32 bits wide, results use the low bits
  of `r0` and `r1`. For example, `(u8, i16)` returns the first field in
  the low byte of `r0` and the second in the low halfword of `r1`.
  If either field is 64 bits, `r0` points to a private 16-byte result
  buffer aligned to 8 bytes. The fields begin at offsets 0 and 8.
  The verifier ignores padding and checks every value byte. The report
  lists the relevant assumptions.
- Native `f32` and `f64` follow the floating-point calling convention
  recorded in the image. Base AAPCS uses core registers and the stack,
  with doubleword alignment for `f64`. AAPCS-VFP allocates floating-point
  arguments in `s0` through `s15` independently of integer arguments.
  A double takes an aligned pair, and a later single can fill a gap.
  Floating-point results use `s0` or `d0` under AAPCS-VFP. The report
  states the assumed convention. Rustc may emit calls to runtime helpers
  even on hard-float targets. Verifying those calls requires linked code
  and a proof of its contract. The verifier checks linked casts from
  `i32`, `u32`, `i64` and `u64` to both float types, including narrower
  inputs extended to 32 bits. For `f32` to `f64` it checks whether the helper
  quiets signalling NaNs. A helper that preserves the signalling bit can
  support a proof when every call excludes those inputs. See
  [floating-point conversions](floating-point.md).
- Native tuples and `#[repr(C)]` structs can also pair a float with
  another float or an integer. The fields arrive as separate scalar
  arguments. If either field is 64 bits, the result uses the same
  16-byte buffer as integer pairs, even for `(f64, f64)` under AAPCS-VFP.
  Smaller results use `r0` and `r1` in field order under base AAPCS.
  Under AAPCS-VFP, two `f32` fields return in `s0` and `s1`. Both
  `(f32, u32)` and `(u32, f32)` return their float in `s0` and their
  integer in `r0`.
- In native tuples and `repr(C)` structs with two fields, a `bool` can
  accompany another `bool`, an integer up to 64 bits or a float. Each
  argument field follows its own scalar convention. A boolean therefore
  arrives as a full word containing zero or one, even on the stack.
  For a result in registers, only bit 0 of the boolean's register
  matters. For instance, `(u32, bool)` from `overflowing_add` returns the
  sum in `r0` and the overflow flag in bit 0 of `r1`. A 64-bit field
  requires a private result buffer as for integer pairs. In this case
  the verifier checks the full byte containing the boolean.
- Each field of a native pair can also be a fieldless enum with an
  integer representation, including `core::cmp::Ordering`. For example,
  a `#[repr(C)]` struct containing an enum with `#[repr(i8)]` followed
  by a `u32` returns the tag in the low byte of `r0` and the number in
  `r1`. The input tag must be a declared discriminant, even if the
  function only copies the pair. A `#[repr(u8)]` enum with exactly
  the two discriminants zero and one follows the boolean pair convention
  above. A signed byte enum with the same discriminants uses all eight
  bits of its result field.
- The verifier recognizes `core::num::NonZero<T>`, named aliases such as
  `NonZeroU8` and `NonZeroI64`, and their `std::num` re-exports. The integer
  can be signed or unsigned with 8, 16, 32 or 64 bits. `usize` and `isize`
  are 32 bits on Thumb.
  It supports `new`, `get`, `MIN`, `MAX` and `BITS`. A path such as
  `NonZero::<u16>::new` fixes the integer type. Both `NonZero::new` and
  `NonZero::get` can infer it from a typed argument.
  Type aliases, references and layout queries can also name
  `Option<NonZero<T>>`. Arrays and slices preserve that distinction for
  every element, including when an argument arrives as a private copy.
  The verifier assumes that bare arguments and values read through
  references are nonzero and checks that a bare result is nonzero.
  Both the bare and optional forms follow the underlying integer's
  calling convention. Native Rust uses only the low bits of narrow
  scalars and `extern "C"` uses sign or zero extension. For a 64-bit
  value, the two words together determine whether the value is zero.
  In an `Option`, zero means `None`, and every other bit pattern means
  `Some` of that value. Comparisons order `None` before every `Some`,
  including the signed minimum.
  Both signs support `checked_mul`, `saturating_mul`, `checked_pow`,
  `saturating_pow`, `count_ones`,
  `leading_zeros`, `trailing_zeros`, `highest_one`, `lowest_one` and
  the two `isolate_*_one` methods. Unsigned values support `checked_add`
  and `saturating_add` with a primitive integer, plus `midpoint`,
  `div_ceil`, `bit_width`, `is_power_of_two` and `cast_signed`.
  Signed values support `cast_unsigned`, `is_negative`, `is_positive`,
  `abs`, `unsigned_abs` and checked, wrapping, saturating and overflowing
  absolute value and negation. Overflowing methods produce local pairs.
  Unary methods can be passed directly to supported combinators, for
  example `word.map_or(0, NonZeroU32::get)` or
  `words.iter().copied().filter_map(NonZeroU32::new)`.
  Native `Poll<NonZeroU32>`, `Result<NonZeroU32, ()>` and
  `Result<(), NonZeroU32>` use zero for `Pending`, `Err(())` and
  `Ok(())` respectively. The same rule applies to the other supported
  signed and unsigned widths and to named unit structs. When both
  `Result` variants carry data, an explicit tag selects which value
  must be valid. For example, `Err(0)` is valid in
  `Result<NonZeroU32, u32>`. When rustc calls `NonZero::new` or
  `NonZero::get` out of line, supply the linked image so that cverif
  can follow the method's instructions.
  128-bit `NonZero` types and nested optional layouts remain unsupported.
- Native `Option<T>`, `Result<T, E>` and `Poll<T>` with 8-, 16- or 32-bit integer
  payloads of a single width use a tag word followed by a payload word.
  The tag is zero for `None`
  or `Ok`, one for `Some` or `Err`. For `Poll`, zero means `Ready` and one
  means `Pending`. For byte payloads the incoming tag
  is zero extended and the returned tag uses a single bit. For 16- and
  32-bit payloads the tag occupies as many low bits as the payload.
  Only the payload's low bits are checked on paths carrying an integer.
  The report records the assumed register convention. For `Result<(), E>`
  or `Result<T, ()>`, the unit variant leaves that word unspecified,
  as do `None` and `Pending`.
  An opaque call returning this pair can remain unsupported.
  When every variant has zero payload bytes, as in `Option<()>`, `Poll<()>` and
  `Result<(), ()>`, the entire value is a single zero-extended boolean
  tag. The verifier checks the full register on return.
  A plain unit struct such as `struct TooShort;` can also be a payload,
  as in `Result<usize, TooShort>`. Its constructor has no payload bits.
  Each type keeps its own identity, so `?` cannot silently skip a
  user-defined conversion. Custom defaults, destructors and standalone
  arguments of these types remain unsupported.
- Native `Option<bool>`, `Poll<bool>`, `Result<bool, ()>` and
  `Result<(), bool>` use one byte. This also applies when a supported
  unit struct replaces `()`. The verifier assumes that the payload
  uses zero for false and one for true, and that two denotes the
  empty arm. It checks all eight bits on return. Patterns such as
  `Some(false)`, `Poll::Ready(true)` and `Err(false)` test both the
  variant and the boolean value.
- Native `Result` also supports integer payloads of different widths.
  On Thumb the verifier assumes an unsigned tag at offset zero as wide
  as the smaller payload. Each variant aligns its field independently.
  For example, `Result<u16, u8>` occupies one word. Its `Ok` value starts
  at byte two and its `Err` value at byte one. Larger mixed results
  use private aligned copies for arguments and a result buffer in `r0`.
  Only the tag and bytes of the selected payload are checked.
  When both variants carry data, either can also hold a `bool` or
  `char`. Equal-width integer, boolean and character payloads use
  separate tag and value arguments.
  Validity checks apply only to the active field. For example, in
  `Result<char, u32>` the value `0xd800` is legal in `Err` even though
  it cannot be a Rust `char`.
  For `Option`, `Poll` and `Result` where every non-unit payload is a
  64-bit integer, the tag and value are separate 64-bit arguments.
  Results use a 16-byte buffer aligned to eight bytes. These native
  layouts are build assumptions and can vary between compilers.
- For native `Option<char>`, `Poll<char>`, `Result<char, ()>` and
  `Result<(), char>`, supply the build's empty word with
  `--rust-char-empty 0x110000` or `--rust-char-empty 0xffffffff`.
  These were observed with rustc 1.95 and 1.100 respectively on Thumb.
  Confirm the value independently with the same compiler and target,
  for example by emitting LLVM IR for a separate function that returns
  `None::<char>`. Look for `ret i32 1114112` or `ret i32 -1`.
  The choice applies to the whole build and appears in the verdict.
  All other valid inputs must be Unicode scalar values. Without this
  option these signatures stay unsupported. Local character conversions
  such as `char::from_u32(n).unwrap_or('?')` need no layout setting.
- For a local `Option<[u8; N]>`, `match` and `let Some(bytes) = … else`
  can use a copy made by calling `.copied()` on `Option<&[u8; N]>`.
  A copy reads the array at the time of the call, only for `Some`.
  Native Rust signatures taking or returning the array option by value
  require a layout for each length. For example, for 64-byte reports use
  `--rust-layout 'Option<[u8;64]> size=65 align=1 tag@0 some@1'`.
  Confirm the layout with the same rustc and target using independent
  functions that construct each arm. The first byte is zero for `None`
  and one for `Some`. The remaining `N` bytes are observable only for
  `Some`. On Thumb, the full value travels in one word up to four bytes
  and in a private buffer for larger sizes. Supported lengths range
  from 1 to 16,384. Local use alone requires no layout.
- For a native `Result<u8, E>`, the error can have a first variant with
  `char` and `usize` (or `u32`) fields, followed by two unit variants.
  Use the defining path of the enum, including its crate and module.
  For example, for `hex` 0.4.3 on Thumb with rustc 1.96, supply
  `--rust-layout 'Result<u8,hex::error::FromHexError> ok=0x110002'`.
  This works with both Cargo and standalone sources. The enum must
  have no explicit representation. The setting only describes this
  Result, so it does not enable passing `E` itself by value.
  The build must use eight-byte private buffers aligned to four bytes.
  The first word is the character, `0x110000` or `0x110001` for the
  respective unit errors, or the specified `Ok` word. At offset four
  the checker compares a full index for the character error and one
  byte for `Ok`. Neither unit error has an observable second word.
  Confirm these assumptions independently for the exact build, e.g.
  by emitting LLVM IR for separate functions constructing each arm.
  A function returning `Ok(byte)` stores `i32 1114114` for the tag
  above, or `i32 -1` for `ok=0xffffffff` (observed with rustc 1.101).
  Without this layout input the signature stays unsupported.
- For `Result<(), E>` with the same three error variants, supply a
  separate layout such as
  `--rust-layout 'Result<(),hex::error::FromHexError> ok=0x110002'`.
  The native Thumb result must use two registers. Only a character
  error has an observable second word, its index. Verify the first
  word of `Ok(())` with a separate build probe. Rustc 1.96 used
  `0x110002` and rustc 1.101 used `0xffffffff` on Thumb. Supplying
  one result layout leaves the other signature unsupported.
- A fieldless enum with an explicit integer representation can also
  have a spare bit pattern for an empty arm. If the build uses this
  representation, supply the fully qualified defining path and the
  unsigned bit pattern with `--rust-enum-empty app::Code=0`. The
  setting applies to native `Option<Code>`, `Poll<Code>`,
  `Result<Code, ()>` and `Result<(), Code>` throughout the build.
  A value outside the declared width or equal to a discriminant is
  rejected. The report lists the assumed encoding.
  Generated conversions can use `::core::option::Option` and
  `::core::result::Result`, or their `std` re-exports. Constructors and
  patterns can use qualified variant names such as `Option::None`,
  `Result::Ok` and `::core::result::Result::Err`. The same layout facts
  are required.
  For example, to check a function returning `a.partial_cmp(&b)`,
  first compile a separate function returning `None::<core::cmp::Ordering>`
  for the same target with the same toolchain. In LLVM IR, `ret i8 -2`
  means `--rust-enum-empty core::cmp::Ordering=0xfe` (observed on
  Rust 1.100) and `ret i8 2` means `--rust-enum-empty core::cmp::Ordering=2`
  (observed on Rust 1.95). A local `Option<Ordering>` requires no setting.
- Native `Option`, `Poll` and `Result` can hold `f32` or `f64`. When all
  non-unit payloads have the same floating-point type, the tag and
  payload are separate arguments. An `Option<f32>` result uses `r0` for
  the tag and either `r1` (base AAPCS) or `s0` (AAPCS-VFP) for the value.
  An `Option<f64>` result uses a 16-byte buffer aligned to eight
  bytes. Mixed types such as `Result<f32, u32>` and
  `Result<f32, f64>` use private buffers even when the alternatives are
  the same size. Moving the selected payload preserves every bit,
  including the sign of zero and the payload of a NaN.
- For a private function that always returns the same variant, rustc can
  omit the tag and return the integer payload alone in `r0`. Confirm the
  convention independently from the exact build, for example by inspecting
  the optimized function signature and its callers. Use the full name in
  the report, as in `--rust-return 'app::read=Some'` or
  `--rust-return 'executor::<Counter as core::future::future::Future>::poll=Ready'`.
  The option is repeatable and applies only to local, mangled native Rust
  symbols. It accepts `Some`, `Ok`, `Err` and `Ready` with the integer
  payloads described above. The report lists the convention as an
  assumption. The verifier still checks that every returning source path
  produces that variant, compares the payload bits with `r0` and checks
  memory effects. Argument passing is unchanged. Without this option the
  verifier expects the usual tag and payload pair.
- A slice argument is assumed to be a pointer followed by a 32-bit length.
  At the entry to a Rust function under verification, including with the
  C ABI, the data pointer of a slice or string must be non-null even for an
  empty view. The one-past address must fit in 32 bits without wrapping.
  The byte length must fit in `isize::MAX`. This is at most 536,870,911
  elements for a slice of `u32` on Thumb. These input assumptions do not
  apply to locally constructed views. C calls to Rust functions taking
  slice references and opaque calls with these arguments remain unsupported.
- An incoming reference to a fixed array must be non-null and its
  one-past address must fit in 32 bits. This lets the verifier check
  copies that compare the current address with the end of the array.
  Raw pointers to arrays carry neither assumption.
- When a verified function explicitly takes a `&mut str` or a `&mut [T]`
  of primitive elements, its byte range must be disjoint from every
  other explicit string or primitive slice argument. This assumption appears in the
  report. Adjacent ranges are valid. Empty views can start anywhere
  within the other range, and two shared slices may overlap. The check
  uses the parameter types as written, including optional lifetimes and
  generic element parameters specialized to a known primitive.
  Raw pointers, type aliases, wrapped slices and elements with interior
  mutability do not imply disjointness. The check only applies on entry
  to the verified function, including under the C ABI.
- Two explicit reference parameters to the same nonempty aggregate or
  128-bit integer type have disjoint byte ranges on entry if either
  reference is mutable. This includes fixed arrays and data enums.
  For nonempty numeric arrays this also applies across different lengths
  and element widths. A three-byte input array and a six-byte mutable
  output array may be adjacent. Neither may overlap the other.
  For example, `dst: &mut u128` and `src: &u128` must be at least 16 bytes
  apart. This assumption appears in the report. Shared references can
  still overlap each other, and raw pointers supply no such guarantee.
- Native Rust `&[T]`, `&mut [T]`, `&str` and `&mut str` results use `r0` for the
  data pointer and `r1` for the element count or string byte length,
  under both base AAPCS and AAPCS-VFP. Even an empty subslice keeps its
  original address. A view returned from the verified function must fit
  in `isize::MAX` bytes. Within the function, a view from an inlined
  helper keeps its full length, just like a locally constructed view.
  The verifier assumes no extra length bound at that internal return.
  A returned substring also requires valid UTF-8 boundaries. A guard
  like `if s.is_char_boundary(i) { &s[..i] } else { s }` can prove this.
  The verifier rejects views into the returning function's local storage.
  Rust's type and lifetime checks and the validity of unsafe pointers
  remain prerequisites. An inlined helper can return a view into a caller's
  array. Opaque calls returning slices and C ABI slice returns remain
  unsupported. For constant-time checks, `--constant-time f:buf` marks the
  slice pointer and length as secret. Use `--constant-time 'f:*buf'` to
  mark the elements as secret. The check considers both result registers
  when deciding whether the returned value is public.
- Native Rust passes and returns `Option<&T>`, `Poll<&T>` and
  `Result<&T, ()>` or `Result<(), &T>` in one pointer word when `T`
  has a supported fixed size. This includes mutable borrows. A null
  pointer denotes the empty arm. A present result must identify the
  expected storage and cannot refer to an expired local. The verifier
  assumes that incoming references are non-null when present and their
  one-past addresses do not wrap. For constant-time checks on a parameter
  `x`, mark `x` for the pointer or `*x` for the referenced bytes.
- Native Rust uses a separate tag for raw data pointers in `Option`,
  `Poll` and `Result`. For example, `Option<*const u32>` returns its
  tag in `r0` and its pointer in `r1`. A tag of one and a null pointer
  means `Some(null)`. A tag of zero means `None` regardless of the second
  word. Mixed results such as `Result<*mut u8, u8>` follow the mixed
  payload rules above. For an argument `x` whose non-unit alternatives
  have the same raw pointer type, the timing mark `x` covers both tag
  and pointer. Use `*x` for the bytes behind the pointer.
- Native Rust can pass or return a borrowed slice or string in an
  `Option`, a `Poll` or a `Result` whose other variant is unit. For example,
  `Option<&mut [u32]>`, `Result<&str, ()>` and `Result<(), &[u8]>` use
  two words. A null pointer denotes the absent view. Its length word
  is unspecified and may contain any value. A present view must have a
  non-null pointer even when empty, and its length is checked. An error
  value carrying data, such as `Result<&[u8], u32>`, requires a different
  layout and remains unsupported.
- An array passed by value under the C ABI uses AAPCS aggregate layout.
  Under the native Rust ABI an array up to four bytes uses one integer
  word, even for `[f32; 1]` on a hard-float target. Larger array results
  use a private caller-provided location in `r0` with element alignment.
  Larger by-value arguments arrive as pointers to distinct private
  copies with element alignment. A callee may change these copies within
  their bounds. Their final contents are discarded. Ordinary pointer
  arguments can still alias each other. These assumptions appear in the
  report. Opaque native calls with indirect arrays or homogeneous
  floating-point arrays remain unsupported.
- A named or tuple struct accessed through a reference needs a known
  representation such as `#[repr(C)]` or a single-field `#[repr(transparent)]`.
  For default representations, see [borrowed struct layouts](#borrowed-struct-layouts).
  A transparent wrapper with one field of type `bool`, `f32`, `f64` or
  an 8- to 64-bit integer uses that field's calling convention. Narrow
  integers follow the extension rules of the selected ABI, while `bool`
  uses a full word containing zero or one. A wrapper around `u64`
  returns in `r0` and `r1`. A wrapper around `f64` returns in those
  registers under base AAPCS and in `d0` under AAPCS-VFP.
  These rules also apply through nested single-field transparent wrappers.
  For example, if `Ticks` wraps `Count` and `Count` wraps `u64`, returning
  `Ticks` uses `r0` and `r1`. Every wrapper in the chain must be
  `repr(transparent)`. Opaque calls with these wrappers and other
  transparent field types remain unsupported by value.
- An opaque FFI handle such as
  `#[repr(C)] struct Handle { _private: [u8; 0] }` can be passed and
  returned through raw pointers. The single zero-length array sets
  the field alignment and contributes no bytes. Element offsets leave
  the address unchanged, while byte offsets still move it. Raw pointers
  may be null or unaligned. Passing the handle by value or reference
  and combining zero-sized fields with other fields remain unsupported.
- For `repr(C)` structs behind references, `packed` caps field alignment
  at one byte and `packed(N)` caps it at N bytes. For example, a `u32`
  following a `u8` starts at offset 2 with `#[repr(C, packed(2))]`.
  `align(N)` raises the alignment of the whole struct and can add trailing
  padding. These rules apply to nested fields, size and offset queries.
  If rustc turns a packed access into an Arm runtime call, cverif
  follows the linked instructions of `__aeabi_uread4`, `__aeabi_uread8`,
  `__aeabi_uwrite4` or `__aeabi_uwrite8`. Supply the linked ELF so the
  verifier can check the bytes loaded or stored.
  Passing or returning such a struct by value remains unsupported.
- For `repr(C)` structs passed by value under the native ABI, the
  pair conventions above apply to two numeric or boolean fields. Structs with
  one or at least three numeric fields (integers up to 64 bits, `f32`
  or `f64`) use the same storage convention as native arrays, with
  the struct's own size and alignment. This also applies to homogeneous
  floats on hard-float targets. For example, a `repr(C)` struct of three
  `f32` fields uses private buffers under native Rust and three VFP
  registers under `extern "C"` with AAPCS-VFP. Returns compare every field
  and ignore padding. Fieldless enums with an integer representation
  can take the place of numeric fields. Each enum occupies its full
  declared width in an aggregate copy.
  Native tuples of at least three equal-width fields use the same
  convention under an explicit assumption of declaration order.
  Their final field can be numeric or an enum. All preceding fields
  must be numeric or all have the same enum type. For example,
  `(Mode, Mode, u8)` works for a byte-sized `Mode`, but rustc can
  reorder the first two fields of `(u8, Mode, u8)`. Larger mixed-width
  tuples remain unsupported.
  Local field operations can use the default layout when offsets stay private.
  Fields can be read directly from temporary values such as `pair(x).1`
  or `(if flag { a } else { b }).value`. The verifier evaluates the
  expression once and keeps borrowed temporary fields separate from the
  original inputs.
- Data enums with a known tag and supported scalar, array, struct
  or data enum fields can be passed and returned by value.
  Under `extern "C"` they use AAPCS aggregate layout. A result larger
  than four bytes uses a private buffer aligned for the enum and
  passed in `r0`.
- Under the native Rust ABI, cverif assumes a scalar pair if each
  variant with data contains one scalar field and those fields
  all have the same width, offset and register class. For example,
  `#[repr(u8)] enum Event { Empty, Word(u32) }` passes its tag and
  payload as separate arguments. The result uses `r0` and `r1`.
  Floating-point payloads follow the selected AAPCS convention.
  A 64-bit tag or payload uses doubleword alignment on entry and
  requires a private result buffer in `r0`. For scalar pairs with
  a `u8` tag and exactly the discriminants 0 and 1, the tag argument
  is zero-extended and the tag result uses bit zero of `r0`. Other
  tags use their full width. A `bool` payload occupies a byte.
  A `repr(transparent)` wrapper around a scalar follows the scalar
  convention. An array or `repr(C)` struct remains an aggregate
  even when it contains a single scalar. A nested data enum also
  remains an aggregate, including when the inner enum would pass
  as a pair on its own.
- Other native data enums, including variants with multiple fields,
  use one core word up to four bytes. Larger values use the same
  private copy and result buffers as native arrays, aligned for the
  enum. In both calling conventions only the tag and the active
  fields must be valid on entry and match on return. Calls carrying
  data enums by value require following the callee body.

## Semantics and limits

The input is assumed to be valid Rust. cverif checks the compiled result and
does not type-check a crate or prove that its unsafe code meets Rust's safety
requirements.

- Supported scalars include `bool`, signed and unsigned 8-, 16-, 32- and
  64-bit integers, and 32-bit `usize` and `isize`. Integer operations keep
  their Rust widths. Integer casts truncate or extend according to the source
  type. Comparisons produce booleans. Supported inherent operations
  can use explicit primitive receivers, for example
  `u16::wrapping_mul(5, x)` or `<u32>::from_be_bytes(bytes)`.
  Angle-qualified paths also accept concrete primitive type aliases.
  A generic parameter with a same-named trait item needs separate
  resolution and does not acquire the primitive operation by substitution.
- The numeric aliases in `core::ffi` and `std::ffi` use the Thumb C
  widths. For example, `c_uchar` is `u8`, `c_long` is `i32` and
  `c_ulonglong` is `u64`. To use plain `c_char`, supply the target
  configuration with `--rust-cfg`. With `target_arch="arm"`,
  `target_os="none"` and `target_abi="eabi"` or `"eabihf"`, it is
  `u8`. Other or unspecified targets leave `c_char` unsupported.
- Both `u128` and `i128` values use two 64-bit halves. The verifier checks
  full-width literals, integer casts, comparisons, bitwise operations, shifts,
  rotations, bit counts, bit and byte reversal, and little-endian and
  big-endian conversions. Addition, subtraction, multiplication, negation
  and signed absolute values support overflow checks and their explicit
  wrapping, checked, overflowing and saturating methods where defined.
  Division and remainder support both signed and unsigned operands.
  Checked results can use local `Option` values. A variable divisor can
  lead to a large division loop in the binary and a bounded verdict.
  The verifier leaves unresolved runtime helper calls unsupported.
  Native by-value arguments use two 8-byte aligned halves in low-to-high
  order. A result uses a private, 8-byte aligned 16-byte buffer passed
  in `r0`. This convention is an explicit assumption. References and
  aligned raw pointer reads and writes use the same 16-byte layout,
  including in compound assignments. The raw pointer methods
  `read_unaligned` and `write_unaligned` and their `core::ptr` equivalents
  can access all 16 bytes at any byte alignment. A read supplies the
  entire value before a following write, even when the ranges overlap.
  Arrays and slices of these types support indexing, copies, fills and
  bounded swap and reverse operations. Passing a 128-bit integer by
  value under the C ABI, volatile pointer methods and conversion to or
  from floating point remain unsupported.
- Standard `From` and `Into` conversions accept a typed input and a known
  destination. Examples include `i64::from(x)`, `let n: u32 = x.into();`,
  `<i32 as From<i8>>::from(x)` and `Into::<u32>::into(x)`. A function item
  such as `u32::from` can be a callback to `map` or `map_err`.
  The verifier handles identity, lossless integer widening, `bool` to
  integers or floats, `u8` to `char`, and `char` to unsigned integers
  of at least 32 bits. Integer to float conversions accept up to 16-bit
  integers for `f32` and 32-bit integers for `f64`. Widening `f32` to
  `f64` is also supported. A linked software conversion routine needs
  its own proof.
- A thin `core::ptr::NonNull<T>` can be a local, an argument or a result
  in the Rust or C ABI. Supported targets include numbers, fixed numeric
  arrays and structs with a known representation. A bare `NonNull`
  occupies one nonzero word. It can be misaligned or dangling.
  `Option<NonNull<T>>` occupies one word too, with zero for `None`.
  In particular, `NonNull::new(p)` preserves the null case, while
  `unsafe { NonNull::new_unchecked(p) }` requires a non-null input.
  The verifier follows a defined callee with a bare `NonNull` argument
  or result. Opaque imports with that signature remain unsupported.
- Construct a `NonNull` from a reference with `NonNull::from`,
  `NonNull::from_ref`, `NonNull::from_mut` or a typed `into()`.
  For example, a local `let p: NonNull<u32> = x.into();` can supply
  `p.as_ptr()` or `p.cast::<u8>().addr().get()`. Address changes
  through `with_addr` and `map_addr` use `NonZeroUsize`. Offsets,
  reads and writes use the same element sizes and memory as raw pointer
  operations. Converting a pointer cannot extend the lifetime of the
  storage or grant write access through a shared reference.
- `NonNull::dangling()` uses the address `align_of::<T>()` in the
  modeled core implementation. The report names this assumption.
  In `if empty { NonNull::dangling().as_ptr() } else { p }`, a raw
  pointer `p` supplies the element type and its alignment. The expected
  raw pointer type of a return value or assignment works too.
  `without_provenance` and `with_exposed_provenance` take a
  `NonZeroUsize`, and `expose_provenance` returns one. A typed
  assignment, function parameter or result can determine the target.
  These operations preserve address bits. Proving an address calculation
  does not establish permission to access memory. As with raw pointers,
  the validity of any unsafe access is a source requirement.
- For numeric elements, `NonNull<[T]>` passes a non-null address
  and an element count in the native Rust ABI. Construct it with
  `NonNull::slice_from_raw_parts(data, len)` or from a borrowed
  slice. The length is an unrestricted `usize` even when the data
  pointer is dangling. `len`, `is_empty`, `addr` and casts can inspect
  this pair without reading the data. Byte offsets, `with_addr` and
  `map_addr` preserve the length. A local `as_ptr()` result supports
  length and address queries and casts to thin raw pointers.
  `as_ref` and `as_mut` require the usual validity of a slice borrow.
  In the native Rust ABI, `Option<NonNull<[T]>>` uses the same
  two words. A null address selects `None` and leaves the length
  unspecified. With `Some`, the verifier checks both words, including
  the address of an empty slice. The C ABI for these slice pointers
  and other dynamically sized `NonNull` targets remain unsupported.
- A concrete `impl From<Input> for LocalType` can supply the conversion
  for `LocalType::from`, `From::from`, `.into()` or `?`. The method body
  is checked with its declared argument and return types. A conversion
  to a unit struct supports a direct constructor body such as
  `fn from(_: Old) -> Self { Self }`. The input expression is still
  evaluated. Generic implementations, custom `Into` bodies and
  competing implementations with the same Thumb representation
  (for example `From<usize>` and `From<u32>` on one type) are unsupported.
- A `char` input is assumed to be a Unicode scalar value. Character ranges
  skip the surrogate interval. The verifier handles character and byte
  literals, ASCII tests and case conversion, digit conversions, UTF-8 and
  UTF-16 lengths, and selected Unicode predicates. Checking code that reads a lookup table
  can require the linked image containing the table.
- Borrowed `str` values use the slice calling convention. String and byte
  string literals retain embedded zero bytes and their exact length.
  Methods include `len`, `is_empty`, `as_bytes` and `as_ptr`. Equality,
  prefix and suffix checks on strings and byte slices need a bounded
  comparison length. The same limit applies to `strip_prefix` and
  `strip_suffix`. A match returns the remaining string or byte slice,
  including an empty view when the pattern consumes the entire input.
  For example, `s.strip_prefix("GET ")` returns `None` on a shorter input.
  Strings also accept a constant character pattern such as `'猫'`.
  Strings, byte slices and byte arrays support `trim_ascii_start`,
  `trim_ascii_end` and `trim_ascii`. These remove spaces, horizontal tabs,
  line feeds, form feeds and carriage returns. A vertical tab stays in
  the result. When every byte is whitespace, the empty result points
  to the end of the input for `trim_ascii` and `trim_ascii_start`, and
  to the beginning for `trim_ascii_end`. Induction can check both scans
  for arbitrary input lengths, including loops unrolled by rustc.
  `core::slice::from_ref` and `from_mut` borrow a single scalar element
  as a slice of length one. `core::str::from_utf8_unchecked` and
  `from_utf8_unchecked_mut` reuse the address and length of a borrowed
  byte slice or byte array. `as_bytes` and `as_bytes_mut` expose the
  bytes of a string in place. Unsafe callers must supply valid UTF-8
  and restore validity after mutable byte access before using the
  string again. Checked `core::str::from_utf8` and `from_utf8_mut` validate
  borrowed byte arrays and slices. The checker can validate the whole
  input in one expression for a known length up to 1,024 bytes or a
  variable length up to 16 bytes. For other lengths it scans one UTF-8
  scalar at a time until the first error or the end. A bad prefix can
  therefore decide the result regardless of the length of the tail.
  A scan that reaches an exploration limit leaves the proof open.
  The local `Result` preserves
  the original view on success, so writes through the mutable string
  update the input bytes. On failure, `valid_up_to()` counts the
  valid prefix and `error_len()` returns the malformed sequence length
  or `None` for a truncated final character. For example,
  `from_utf8(b"a\xe2\x82")` reports a valid prefix of one byte and an
  incomplete sequence. If rustc emits a separate validator, the checker
  needs its linked code. Passing the validation result itself across
  a native ABI boundary remains unsupported.
- `s.chars().any(predicate)` and `s.chars().all(predicate)` visit Unicode
  scalar values from the start of a borrowed string. The receiver is
  evaluated once. The callback runs once per scalar until the first
  match for `any` or the first failure for `all`. Neither callback runs on
  an empty string. The report records the Rust requirement that the
  visited bytes of a `str` encode complete, valid UTF-8 scalars. A checked
  conversion from bytes still has to handle malformed inputs. If rustc
  emits `Chars::next` separately, include its code in the image.
- A C string literal such as `c"é\xff"` or `cr#"a"b"#` gives a borrowed
  `CStr`. The bytes include exactly one final zero. The first example
  has three bytes before the terminator, two for `é` and one for `\xff`.
  An interior zero is rejected, including one written with an escape.
  The method `as_ptr()` requires the bare-metal ARM EABI target cfg
  that establishes the signedness of `core::ffi::c_char`.
- With that same target configuration, `unsafe { CStr::from_ptr(p) }`
  takes a raw pointer to `c_char` and borrows the bytes through the
  first zero. The caller must supply a readable, NUL-terminated string
  in one allocation and keep its bytes unchanged for the borrow.
  A literal can supply the length directly. When the binary calls
  `strlen`, include its linked code so the verifier can check the scan.
- `core::ffi::CStr::from_bytes_until_nul` scans a borrowed byte array or
  slice up to its first zero byte. Empty inputs and inputs without a
  terminator give `Err`. The constructor `CStr::from_bytes_with_nul`
  requires exactly one zero byte in the final position. Empty inputs
  and inputs with no zero byte yield `FromBytesWithNulError::NotNulTerminated`.
  An earlier zero, including one followed by another zero, yields
  `InteriorNul { position }` with the index of the first zero.
  Both constructors return the same view on success and have distinct
  error types. On success, `inspect` and `ok().inspect` lend the
  callback a `&&CStr`. The callback can read or copy the shared view.
  For `from_bytes_with_nul`, a `map` callback can return a supported
  number, boolean, character, unit, borrowed slice or string. A failed
  conversion keeps its exact error and the first interior zero's position.
  The local `&CStr` supports `is_empty()`,
  `count_bytes()`, `to_bytes()`, `to_bytes_with_nul()` and `to_str()`.
  Only `to_bytes_with_nul()` includes the terminator. For example,
  `b"x\0\xff"` gives the string `"x"` because `to_str()` validates
  only the prefix. Include the linked code for any conversion that
  rustc leaves out of line.
- Native Rust functions can take and return `&CStr` and
  `Option<&CStr>`. The two words are the pointer and the byte length
  **including** the final zero. Results use `r0` and `r1`. For example,
  returning `c"cat"` gives a length of four. For `None`, only the null
  pointer is observable. A present input must span one allocation,
  fit in `isize::MAX` bytes and contain exactly one zero at the end.
  Two inputs can share a suffix. The verifier applies these byte
  requirements to the initial memory as the function reads it.
  For an optional UI label, `text.map_or(core::ptr::null(), CStr::as_ptr)`
  passes the data pointer or a null pointer. Passing the two-word
  references themselves through the C ABI remains unsupported.
- The methods `make_ascii_uppercase` and `make_ascii_lowercase` modify
  a mutable string, byte slice, byte array, `u8` or `char` in place.
  They leave non-ASCII values unchanged. For example, uppercasing
  `"café"` gives `"CAFé"` and preserves the original UTF-8 length.
  Size-optimized builds may require the code of a separate ASCII helper.
  A `match` can select string and byte string literals.
  If rustc introduces a `memcmp` call, the verifier
  needs the corresponding library contract. Slicing a string requires
  proof that both endpoints are UTF-8 character boundaries. The checker
  considers arbitrary input bytes. For a Rust `str`, it reports when a
  proof relies on either of two UTF-8 properties. A nonempty string
  starts with a leading byte, and a scalar has at most three continuation
  bytes. This lets a loop scanning forward or backward with
  `is_char_boundary` find a boundary within three steps. The checker
  uses this bound only for adjacent bytes of the same string in the
  same memory state. Byte slices have no such restriction.
  The `get` method can return `None` for an invalid range. A `split_at` call
  requires a valid character boundary even when one half goes unused.
- **Standalone files default to `-C overflow-checks=off`.** Use
  `--rust-overflow-checks` for a checked build, or supply Cargo messages
  to use each crate's own profile. With checks off, results relying on
  wrapping arithmetic name that assumption. Sums, differences, products and negations
  wrap, and shifts mask the count to the operand width. Explicit
  `wrapping_add`, `wrapping_sub`, `wrapping_mul`, `wrapping_neg`,
  `wrapping_shl` and `wrapping_shr` need no such assumption. Rust division
  and remainder require a proof that the divisor cannot be zero and signed
  `MIN / -1` and `MIN % -1` cannot occur. Checks on ordinary arithmetic
  and shifts likewise require proof when enabled. The optional
  [panic check](#checking-panic-paths) can compare failures in aborting builds.
  Unwinding remains unsupported.
  When Cargo profiles differ across crates, the verifier checks a body
  with the settings of the crate that defines it. In a build where a
  dependency enables overflow checks and its caller disables them,
  rustc can omit checks from an inlined copy while keeping them in a
  shared instance of the same generic. This can produce a mismatch even
  on an unmodified build. Compare the profiles in the report before
  interpreting a difference on an overflow path.
- Integer methods `strict_add`, `strict_sub`, `strict_mul`, `strict_div`,
  `strict_rem`, `strict_neg`, `strict_shl`, `strict_shr` and signed `strict_abs`
  always check for overflow, even with `-C overflow-checks=off`. This
  includes 128-bit integers. Shifts require a count below the bit width
  and can discard bits of the shifted value. Through 64 bits, the same
  checks apply to `strict_div_euclid` and `strict_rem_euclid`.
  Unsigned integers can take a signed operand of the same width with
  `strict_add_signed` and `strict_sub_signed`. Signed integers accept
  `strict_add_unsigned` and `strict_sub_unsigned`. The corresponding
  `checked_*` and `overflowing_*` methods also work through 64 bits.
- Integer powers through 64 bits take a `u32` exponent. A zero exponent
  gives one, including for a zero base. The ordinary `pow` method follows
  the build's overflow setting. Explicit methods include `strict_pow`,
  `checked_pow`, `wrapping_pow`, `overflowing_pow` and `saturating_pow`.
  For example, `(-3i8).saturating_pow(5)` gives `i8::MIN`, and raising
  the same base to the sixth power gives `i8::MAX`. Large or variable
  exponents can exceed the verifier's time or path limits.
- Integers, booleans, characters, supported `NonZero` types and their
  `Option` forms support `min`, `max` and `clamp`.
  This includes `core::cmp::min`, `core::cmp::max` and explicit
  `core::cmp::Ord` calls. Both bounds are evaluated in order. Reversed
  bounds in `clamp` are a panic, even when the result is unused.
- Integer methods include `rotate_left`, `rotate_right`, `swap_bytes`,
  `to_le`, `to_be`, `from_le`, `from_be`, bit counts, `reverse_bits`, signed absolute values,
  `abs_diff` and saturating addition, subtraction and multiplication.
  Through 128 bits, `midpoint` rounds toward zero without overflow.
  `abs_diff` returns the unsigned distance at the same width. For example,
  `i128::MIN.midpoint(i128::MAX)` is zero and
  `i128::MIN.abs_diff(i128::MAX)` is `u128::MAX`.
  `saturating_div` maps signed `MIN / -1` to `MAX`. The Euclidean
  operations `div_euclid` and `rem_euclid` include checked, wrapping and
  overflowing forms. Unsigned `div_ceil` rounds upward. A zero divisor
  still panics except for checked methods, which return `None`.
  For unsigned integers, `is_multiple_of(0)` is true only at zero.
  `next_multiple_of` and `next_power_of_two` follow the build's
  overflow settings. Their checked forms return `None` on overflow,
  and `checked_next_multiple_of` also returns `None` for a zero divisor.
  Integer `ilog2` and `ilog10` require positive inputs. Their checked
  forms return `Option<u32>` for signed and unsigned inputs.
  Unsigned types through 64 bits also support `carrying_add` and
  `borrowing_sub` with a boolean flag, and `carrying_mul` and
  `carrying_mul_add` with full-width addends. Multiplication returns
  the low word first, followed by the high word.
  Calls on integer and floating-point references such as `x.to_be()`
  and `x.to_bits()` can dereference the number when no competing trait
  could supply the method on the reference.
  The target is little-endian. Checked and overflowing integer operations
  can produce local `Option` and tuple values. An `unwrap()` requires proof
  that the value is present. The argument to `unwrap_or` is evaluated even
  when the value is present. If rustc emits a separate core method
  for `unwrap_or` or the `Try` and `FromResidual` operations behind
  `?`, the verifier can follow its linked instructions for supported
  `Option` and `Result` payloads.
- Integers, including `i128` and `u128`, and both floating types
  support `to_le_bytes`, `to_be_bytes`, `to_ne_bytes` and the corresponding
  `from_*` functions. For example, `u32::from_be_bytes(*packet)` reads a
  `&[u8; 4]` in big-endian order. Float conversions preserve every bit,
  including NaN payloads. A later conversion can supply the element
  type of a local array, including in `let mut a = [0; 4]; a[2] = x;`
  followed by `u32::from_le_bytes(a)`. You can call `a.len()` and
  `a.is_empty()` before the conversion. A typed slice passed to
  `copy_from_slice`, `clone_from_slice` or `swap_with_slice` can also
  determine the element type of a destination such as `a[2..]`.
  A typed numeric value passed to `fill` or produced by the closure
  in `fill_with` can do the same. For example, `a[1..].fill_with(|| 7u16)`
  fixes the element type of `let mut a = [0; 4];` as `u16`.
  An earlier read of an element can still require an annotation such
  as `[0u8; 4]`.
- Integer conversions such as `u16::try_from(count).expect("too large")`
  and `let n: u32 = count.try_into().unwrap();` check the source range
  before narrowing or changing signedness. The target may be explicit
  or supplied by the enclosing expression. The verifier evaluates the
  argument once and checks the effects of an `expect` message even on
  success. A possible panic keeps the call unsupported.
- A slice of scalar elements, including `i128` and `u128`, can supply an
  array or an array reference when the expected type fixes the length. For example,
  `u32::from_be_bytes(buf[..4].try_into().unwrap())` requires a proof
  that `buf` has at least four bytes. Converting `buf` directly with
  `try_into().unwrap()` requires exactly four bytes. The verifier also
  handles `expect(message)`, `unwrap_or(default)` and `ok()?` in this
  position. It copies an owned array before evaluating an eager argument
  and preserves the original storage for borrowed arrays. The target can
  also be explicit, as in `<[u8; 4]>::try_from(buf).is_ok()` or
  `<&mut [u8; 4]>::try_from(buf).unwrap()`. A type alias can name the
  array. These conversions require a directly consumed result and
  unambiguous standard methods.
- `f32` and `f64` support arithmetic, comparisons, conversions, bit
  reinterpretation and classification methods. Rust float-to-integer casts
  saturate and map NaN to zero. Floating-point calculations share the
  [target model and its limits](limits.md), including NaN handling.
  Soft-float helpers must be available to the verifier.
- Use `cmp` or `partial_cmp` to compare integers, booleans, characters
  and supported nonzero values. Comparison methods include `eq`, `ne`,
  `lt`, `le`, `gt` and `ge`. These work with dot syntax, as in
  `x.gt(&y)`, and with explicit calls such as `PartialEq::eq(&x, &y)`
  and `<u32 as Ord>::cmp(&x, &y)`. When two references to supported
  scalars are compared, the verifier compares the values they point to.
- The verifier recognizes
  `core::cmp::Ordering` in signatures, comparisons, integer casts and
  patterns. It checks `Less`, `Equal` and `Greater` as the signed byte
  values −1, 0 and 1. A module can bring all three variants into scope
  with `use core::cmp::Ordering::*;`. Predicates such as `is_lt()`, `reverse()` and
  chained comparisons are supported. In `a.cmp(&b).then_with(|| c.cmp(&d))`
  the second comparison runs only on a tie. With `then`, the argument
  runs even when the first comparison decides the result.
- Floating-point methods include `next_up`, `next_down`, `to_degrees`,
  `to_radians`, `partial_cmp` and `total_cmp`. A partial comparison
  returns `None` for a NaN operand and treats both signed zeros as equal.
  Its `Option<Ordering>` result can be used locally. A total comparison
  distinguishes signed zeros and NaN payloads. A `clamp` call requires
  proof that its bounds are ordered and neither is a NaN.
- The report records the assumed behavior for ambiguous bit patterns.
  Floating-point `min` and `max` choose the second operand for a pair of
  zeros or a pair of NaNs. A single NaN loses to the numeric operand.
  The verifier assumes `signum` maps NaNs to the canonical positive quiet
  NaN. Soft-float calls to `fminimum_num`, `fmaximum_num` and their
  single-precision variants remain unsupported.
- Bindings, shadowing, assignments, early returns, block and tail expressions,
  `if`/`else`, `while`, `loop`, `break` and `continue` are supported.
  Unit expressions `()` can be bound to a name, discarded with a unit
  pattern, passed to a closure or returned explicitly. Initializers
  still run even though the unit value needs no storage.
  An expression block can contain loops, early returns, `break` and
  `continue`. An `if` or `match` arm can leave the function or loop
  while another arm provides the expression's value. A `loop` can yield
  a value through `break expr`. Labels can select the enclosing loop
  for `break` or `continue`, including an outer `for` or `while` loop.
  A labelled block can also provide a value with `break 'label expr`.
  For calls within a
  crate, use paths relative to the current module,
  `crate`, `self`, `super` or named imports including aliases and groups.
  A `for` loop can iterate over half-open and inclusive ranges such as
  `0..n` and `1..=n`. Integer and character ranges support adapters
  such as `(0..a.len()).rev()` when their length provably fits in a
  32-bit `usize`. Range adapters may need an explicit type for the
  bounds. Arrays and borrowed slices support direct iteration,
  `iter` and `iter_mut`. Borrowed collections also support `into_iter()`.
  On an array itself `into_iter()` is read by the edition: it gives the
  elements from Rust 2021 on, and before borrows the array as `iter()`
  does (see [what else the edition changes](#what-else-the-edition-changes)).
  `windows` yields overlapping slices. On numeric arrays and slices,
  `array_windows::<N>()` yields overlapping `&[T; N]` references to the
  input. Specify a constant width from 1 through 16,384. Shorter inputs
  yield no windows. In a loop, `for [x, y] in a.array_windows::<2>()`
  borrows the two elements, while `for &[x, y] in a.array_windows::<2>()`
  copies them.
  `chunks` and `rchunks` divide a slice from either end, including the
  final partial group. Their `_exact` forms omit a partial group.
  All four support `_mut` forms.
  Each group width must be provably nonzero.
  A string can supply bytes through `bytes()`. Method chains may use
  `rev`, `skip`, `take`, `step_by`, `copied`, `cloned` and a single
  `enumerate` or `zip`. A step must be provably nonzero, even for an
  empty iterator. A zipped pair stops at the shorter input, even when the pair
  iterator runs in reverse. Adapter order matters for numbering too.
  `a.iter().enumerate().rev()` retains the original indices while
  `a.iter().rev().enumerate()` counts from zero at the last element.
  A loop can bind the right input as another pair, as in
  `for (x, (i, j)) in a.iter().zip(indices(n))`.
  The pair can come from a second `zip` or
  `enumerate`, or from a helper in the same module with one `usize`
  parameter and return type `impl Iterator<Item = (usize, usize)>`.
  For the helper, cverif reads the single expression that zips two
  ranges ending at that parameter. The ranges may use `rev`, `skip`,
  `take` and `step_by` with literal counts. This checks the inlined
  expression and leaves the opaque iterator ABI unsupported.
  A forward zip that assigns `*dst = *src` between numeric slices can
  match a linked `memcpy`. Either input can supply the destination.
  An integer cast of the same width, such as `*dst = *src as u8` for
  an `i8` input, also preserves every bit. The verifier also handles conversions
  between single numbers and `chunks_exact` or `chunks_exact_mut` of bytes with
  native or little-endian byte order. The group width must equal the
  numeric width. The verifier checks the shorter length, non-overlap
  and the helper's contract. Other loop bodies keep the usual loop checks.
  Cloning requires a built-in scalar type. The usual loop proof and
  unrolling limits apply.
- Arrays and slices support `contains` for scalar elements, and
  `binary_search`, `binary_search_by`, `binary_search_by_key` and
  `partition_point`. A search returns `Ok(index)` on a match and
  `Err(insertion_index)` on a miss. A partition point is the first
  index after the matching prefix. For example, on a sorted slice,
  `a.partition_point(|&x| x < key)` finds the first element greater
  than or equal to `key`, or the length when all elements are smaller.
  The verifier follows the probe order of Rust 1.95 and 1.100,
  including the final comparison and the index selected among equal
  elements. Rust allows that choice to change between releases.
  An empty slice still evaluates the target argument and makes no
  callback calls. Comparators return `Ordering` and key selectors
  return a typed integer, boolean or character.
- Array, slice, string byte and range iterators with single items can end
  in `count`, an integer `sum` or `product`, or a closure call through
  `fold`, `rfold`, `any`, `all` or `for_each`. A fold needs a typed
  scalar initializer. Predicates stop at the first decisive item.
  `position` and `rposition` return an optional index. For scalar or
  reference items, `next`, `next_back`, `last`, `nth`, `nth_back`, `find`,
  `rfind` and `find_map` return an optional item. An absent item is never
  loaded. A lookup through a callback chain still visits skipped items.
  For integers, booleans and characters, `min` chooses the first tied
  value and `max` chooses the last, including when iterating by reference.
  The same rule applies to `min_by_key` and `max_by_key`. They evaluate
  the closure once per item to get an integer, boolean or character key.
  With `min_by` and `max_by`, a local comparator returns `Ordering` and
  receives references to the running selection and the next item, in
  that order. For example, `a.iter().copied().max_by(|x, y| y.cmp(x))`
  selects the last minimum. Empty and single-item streams never call
  the comparator.
  `reduce` uses the first item as its accumulator and calls the reducer
  for each remaining item. An empty input returns `None`.
  `try_fold`, `try_rfold` and `try_for_each` stop at the first `None`
  or `Err` and preserve the error payload. An empty input succeeds with
  the initial accumulator, or `()` for `try_for_each`. Fallible folds
  need a typed scalar or unit initializer. A closure can specify its
  result explicitly, as in `|n, &x| -> Result<u32, ()> { Ok(n ^ x) }`.
  A size-optimized build can emit separate helper functions for these
  operations. For recognized iterator helpers, reductions, reverse
  traversal and slice searches, cverif follows the instructions at the
  call target. This includes the helpers for
  `src.iter().zip(dst.chunks_exact_mut(4))`. If the loop copies a
  temporary array into each chunk and rustc leaves `copy_from_slice_impl`
  and `__aeabi_memcpy` out of line, supply the linked code for both.
  A name alone supplies no proof. An unrecognized or missing helper can
  prevent a proof.
- Arrays, slices and iterators support `is_sorted`, `is_sorted_by` and
  `is_sorted_by_key` for scalar items or references. Empty and single-item
  inputs are sorted. A key closure runs once per visited item. A comparison
  closure tests adjacent items in traversal order and stops the scan on
  the first `false`. For a slice `a: &[u32]`, `a.is_sorted_by(|x, y| x < y)`
  passes the actual element addresses. Using `a.iter().is_sorted_by`
  instead gives the closure two `&&u32` arguments. When a size-optimized
  build keeps a separate `Iterator::is_sorted_by` helper for a mapped
  slice iterator, cverif needs the helper's machine code.
- Before entering a loop or reducing a sequence of single items, a chain
  can apply `map`, `filter`, `filter_map` and `inspect` with local
  closures. A rejected item skips all following callbacks. For example,
  `a.iter().filter(|&&x| x != 0).copied().sum::<u32>()` sums the nonzero
  words. Forward traversal also supports `take_while`, `skip_while`,
  `map_while` and applying `take`, `skip` or `step_by` after a callback.
  The verifier models `step_by` by pulling one item, then skipping
  `step - 1` items before pulling each following item. Earlier callbacks
  also run on skipped items. An exhausted `take` stops further pulls.
  A `for` loop can apply `enumerate` after those callbacks. A filter
  discards items before numbering, while a later `skip` preserves the
  numbers of the remaining items. Reversing an enumerated, mapped
  sequence preserves its indices when the item count is known.
  A callback can consume a pair of scalar values or references from
  `enumerate` or `zip`, as in `a.iter().zip(b).map(|(&x, &y)| x ^ y)`.
  Predicates that borrow the pair need an explicit pattern such as
  `filter(|&(i, &x)| x > i as u32)`. As in a `for` loop, the right input
  can itself supply a pair. For example,
  `a.iter().zip(b.iter().zip(c)).map(|(&x, (&y, &z))| x ^ y ^ z)`
  visits the common prefix of the three inputs. All three streams can
  use `map` or `inspect`. An inner pair can also be mapped to a single
  value before the outer zip. Deeper nesting and returning the nested
  pair from a lookup such as `next()` remain unsupported.
- Either input to a `zip` can use `map` or `inspect`, as in
  `a.iter().map(|&x| x + 1).zip(b.iter().copied())`. For each pair,
  callbacks run on the left input first. Unequal lengths work when
  discarding the extra items has no observable effects. For example,
  Rust 1.89 can call a left mapper one extra time when a shorter right
  input ends, while Rust 1.95 and 1.100 stop at the shorter length for
  mapped slice iterators. If a left callback could panic or change state,
  the verifier requires proof that the left input is no longer than the
  right. Reverse traversal can also discard extra items on the right,
  so a right callback with effects requires proof that the right input
  is no longer than the left. Each nested zip checks this condition in
  its own traversal direction. Discarding a whole inner pair must also
  preserve the effects of its callbacks.
  A zip input can end in `take` and `skip` after a callback, as in
  `a.iter().map(|&x| x ^ 3).take(5).skip(1).zip(b)`. Each count is
  evaluated once. A forward traversal can run callbacks on a skipped
  prefix. Traversing the zip backwards can also run them on the suffix
  excluded by `take`. If these calls could have effects, the verifier
  requires proof that the corresponding items were never excluded.
  Filters and `step_by` after a callback and before `zip` remain unsupported.
- `next`, `nth`, `last` and `find` can return a local optional pair
  from `enumerate` or `zip`. Double-ended iterators also support
  `next_back`, `nth_back` and `rfind`. For example, match
  `a.iter().enumerate().find(|&(_, &word)| word == key)` with
  `Some((i, &word))` and `None`. A `find_map` callback can return a pair
  of scalars or references. A lookup skips both fields when the pair is
  absent. With callbacks, `nth` visits skipped items and `last` visits
  the entire sequence in iterator order.
  Rust 1.101 skips items from the back through a helper of its own,
  `spec_advance_back_by`, as earlier releases do from the front with
  `spec_advance_by`. cverif follows the instructions of both. At
  `opt-level=z` the new helper calls `next_back` once per skipped item.
  For `a.iter().zip(b).nth_back(n)` over two slices, nothing bounds that
  loop and the source's lookup has none to compare it with: the function
  is explored to the loop bound and reported `BOUNDED`. Rust 1.100
  counts in registers there, which is proved (see
  [Loops and recursion](how-it-works.md#loops-and-recursion)). With
  arrays, or slices whose length the function bounds, the loop has few
  paths and the lookup is proved with either compiler.
- A `let` declaration can destructure nested tuples, fixed arrays and
  named or tuple structs, including `_`, `..`, field renames and `mut`.
  For example, `let [first, .., last] = a;` borrows both elements if
  `a` is a reference to an array. A rest binding such as `mid @ ..`
  captures the intervening fixed array, including an empty one, by
  value or by reference. With a known layout, `ref` and `ref mut`
  bind the original place, including an indexed place. The initializer
  runs once before any binding shadows a name.
- Tuple patterns work in `match`, `matches!`, `if let`, `while let`
  and `let … else`. Fields can be scalars, nested tuples and data enums
  with known representations. For example,
  `let (sum, false) = x.overflowing_add(y) else { return 0 };`
  binds `sum` only if the addition succeeds without overflow. The
  failure block sees the previous bindings and must leave the current
  control path, for example with `return`, `break` or `continue`.
  The same scalar patterns work in tuple variants. A single `..` can
  skip fields at any position in a tuple or tuple variant. Tuple
  expressions evaluate their elements once in order. When matching
  an existing local tuple, changes made by a guard that returns false
  are visible to later arms. Tuple patterns support up to 96 fields
  across 32 levels of nested tuples.
- Local tuple patterns can borrow fields explicitly, as in
  `let (ref a, ref mut b) = pair;`, or implicitly with
  `let (a, b) = &mut pair;`. Updating `*b` changes `pair.1`. A tuple
  produced by a block, call or conditional has its own temporary storage.
  The verifier assumes declaration order with natural alignment for
  pairs of primitive integers, floats and booleans, and for larger
  tuples of those types with uniform widths. The verdict lists the
  assumed field offsets, size and alignment. Tuple references in
  function signatures, tuple layout queries, potentially promoted tuple
  constants and edition-dependent binding modes remain unsupported.
- Scalar `const` items, byte literals, tuple bindings, and fieldless enums
  with an explicit integer representation are supported. Enum input values
  are assumed to have a declared discriminant. The verdict lists this
  assumption. On these fieldless enums, derived `PartialEq` enables
  `==` and `!=`, and derived `PartialOrd` enables `<`, `<=`, `>`, `>=`
  and `partial_cmp`. Deriving both `PartialOrd` and `Ord` enables `cmp`.
  Comparisons use the numeric discriminants with their declared width
  and signedness, even when the declaration lists them out of order.
  This covers type aliases, references to the enum and derived equality
  on records containing such fields. Handwritten comparison traits
  remain unsupported for these operators.
  A `match` expression can use literals, byte ranges, constants,
  alternatives such as `2 | 3`, bindings, guards and a wildcard. Boolean and
  enum cases can list all values explicitly.
- Data enums can have unit, tuple and named variants. Fields may be
  scalars, nonempty fixed arrays of scalars, or nested `repr(C)` and
  `repr(transparent)` structs made of these types. Packed fields and
  struct alignments up to eight bytes are supported. A variant field
  can itself be a data enum with a known representation. A `match` or
  `if let` can bind the inner enum or inspect it directly with a pattern
  such as `Outer::Item(Inner::Value(n))`. This works for tuple and named
  fields, including borrowed values. Scalar fields can match literals,
  named constants, fieldless enum variants and alternatives such as
  `Command(RESET | b'A'..=b'Z')`. Integer and character ranges may omit
  either bound. A pattern such as `Reading::Level(n @ -10..=7)` tests
  the range and binds the value for use in the guard and body.
  A `match` must cover every combination of sibling fields, either
  explicitly or with wildcards. Arms with guards do not count toward
  coverage. The verifier checks each inner value only when all
  enclosing variants are active.
  Pointer fields, nested destructors and structs with unspecified
  layouts remain unsupported.
  Expansion is limited to 16,384 fields, array elements and nested
  alternatives, with up to 96 alternatives along a nesting path.
- With an explicit integer tag such as `#[repr(u8)]` or `#[repr(C, i16)]`,
  cverif supports size and alignment queries and passing the enum by
  reference or by value. An integer representation lays out each
  variant with its own tag and fields. Adding `C` places a single
  payload union after the tag. For a plain `#[repr(C)]` data enum
  with implicit discriminants, the bare-metal ARM EABI short-enum
  convention gives these variants a one-byte tag before the same
  payload union. Supply `target_arch="arm"`, `target_os="none"` and
  `target_abi="eabi"` or `target_abi="eabihf"` through the Rust
  [build configuration](#conditional-compilation). Conflicting target
  settings or `-fno-short-enums` disable this assumption. Without
  a supported representation, a data enum stays local to a function.
- Patterns on `&E` and `&mut E` bind
  references to the active fields, including for updates through a
  mutable reference. Matching `*e` or using an explicit `&` or `&mut`
  pattern binds fields by value unless `ref` or `ref mut` borrows
  the original field. Assignment through `&mut E` can also replace
  the whole enum, as in `*e = Event::Word(n);`. The verifier compares the
  new tag and all active fields, including every array element.
  Padding within nested records and inactive payload bytes may be
  overwritten or left unchanged.
- `Option` and `Result` support constructors, `if let`, `while let`,
  `let … else`, `match` and selected methods. An expression can use `?`
  to return early for `None` or `Err`, including in a short-circuited
  operand. On the error path, `?` applies the supported `From` conversion
  to the enclosing function or closure's error type. An explicit `Err`
  still requires a value of the destination error type.
  For `unwrap`, `expect` and their `_err` variants, cverif must prove
  the receiver has the required variant. It evaluates an `expect`
  message after the receiver, including on successful paths.
  Scalar results can use `unwrap_or_default`.
  A boolean can produce an option with `then` or `then_some`.
  The closure passed to `then` runs only on true. The argument to
  `then_some` is evaluated for both boolean values.
  `Option::ok_or` evaluates its error argument on both paths.
  `ok_or_else` calls the error closure only for `None`. These conversions
  can feed `?` when the error type is known.
  Both `Option` and `Result` support `and` and `or`. An `Option` also
  supports `xor`. Each evaluates its second operand after the receiver,
  even when the first variant determines the result. Use a typed second
  operand when the call changes the success or error type.
- A local `Option<Option<T>>` can distinguish `None`, `Some(None)`
  and `Some(Some(value))` or combine the first two with `flatten()`.
  The inner value can be a scalar or unit. Local options also support
  tuples containing scalars or borrowed slices. An irrefutable tuple
  pattern inside `Some` can bind multiple fields, including through a
  reference as in `Some((&first, rest))`. `a.zip(b)` evaluates both options and produces
  a pair only when both are present. `unzip()` splits an optional pair
  into two options. These local representations do not establish a
  calling convention for nested options or optional tuples.
- On a local option, `slot.take()` returns the previous value and leaves
  `None` behind. `slot.replace(x)` evaluates `x` once, installs `Some(x)`
  and returns the previous option. The replacement can read the old slot.
  These methods require a local binding. Guard payloads have additional
  ownership restrictions described below.
- On a local option holding a borrowable scalar, `as_ref()` and `as_mut()`
  lend the payload only when present. `take_if(|n| { *n ^= 1; *n < 10 })`
  calls the predicate only for `Some`. If the predicate returns true, the
  updated payload moves to the result and the slot becomes empty. Otherwise
  the updated payload stays in the slot.
  `insert(x)` always installs `x`. The methods `get_or_insert(x)`,
  `get_or_insert_with(|| x)` and `get_or_insert_default()` fill only an
  empty slot. The first evaluates its argument even for a full slot.
  All four return a mutable reference to the value in the slot.
  These borrows exclude nested references and guards.
- Patterns inside `Some`, `Ok`, `Err` and `Poll::Ready` can test scalar
  literals, named constants, fieldless enum variants and integer or
  character ranges. For example, `Some(Ordering::Less | Ordering::Equal)`
  matches two outcomes of `partial_cmp`. A pattern such as
  `Ok(n @ 1..=8)` binds the matched value. These tests also work in
  `if let`, `while let` and `let … else`. Each variant of a `match` needs
  complete coverage from unguarded arms. If several alternatives in an
  arm match, a failed guard runs again on the next matching alternative.
  Alternatives with bindings or a control transfer in the guard are
  unsupported.
- A local `core::task::Poll<T>` or `std::task::Poll<T>` supports `Ready`,
  `Pending`, guarded matches, `if let`, `let … else`, `is_ready`, `is_pending`
  and `map`. Outputs include scalar values, unit, slices, numeric tuples,
  `Option` and `Result`. A pattern such as `Poll::Ready(Ok(n))` tests both
  tags before using the inner value. In a polling closure,
  `core::task::ready!(p)` returns early on `Pending`. Applying `?` to a
  `Poll<Result<T, E>>` continues with a `Poll<T>`, including on `Pending`.
  Only `Ready(Err(e))` returns early. Annotate a polling closure with
  `-> Poll<Result<T, E>>` to specify the destination error type.
  A `Poll<Option<Result<T, E>>>` can also use `?`. Both `Pending` and
  `Ready(None)` continue, and `Ready(Some(Err(e)))` returns early.
  Both forms support `map_ok` and `map_err`. The callback runs only
  on the matching result. A match can distinguish all four outcomes,
  including with guarded arms such as `Ready(Some(Ok(n))) if n == 0`.
  The tag and value have private storage.
  Only unit and the [native integer payloads](#function-names-and-calling-conventions) described
  above can cross a native function boundary. Borrowing a `Poll` or
  using it in a C signature stays unsupported.
- A synchronous wrapper can pin a local `async` or `async move` block, a
  call to a free async function in the same crate, `ready(x)` or
  `pending::<T>()` with `core::pin::pin!`. Generic async functions use
  the same type and const arguments as ordinary generic functions.
  For example, `select::<_, true>(x, y)` infers the type from the
  arguments and sets a boolean const parameter. Nested awaits keep
  each function's bindings and its own module scope. The wrapper can pin at
  construction or move an existing local into the pin. Construction
  evaluates the arguments and move captures once. Poll with a local
  `Context::from_waker(Waker::noop())` using `f.poll(&mut cx)` or
  `f.as_mut().poll(&mut cx)`. The method call is `Future::poll` where
  `Future` is in scope: by an import, or by the prelude from Rust 2024
  on. Elsewhere rustc calls a `poll` of the future's own type, and the
  function is unsupported. The equivalent `Future::poll` call with
  an imported or qualified trait can also take a temporary pin or
  context. A wrapper that takes `cx: &mut Context<'_>`
  can also call `pin!(future).poll(cx)`. Only the opaque pointer crosses
  that boundary. Polling runs the body and returns a local `Poll`.
  For a local `ready`, `pending` or `poll_fn` future,
  `Pin::new(&mut future)` borrows its existing state. Borrowing it again
  resumes that same state. Async blocks and async functions need `pin!`.
  Awaiting another such function, block, `ready`, `pending`, or
  `poll_fn(|_| …)` can suspend the outer computation. The next poll
  resumes at that await point and preserves the callback's state.
  A future stored in a local can be consumed by a later `.await` in the
  same async body. Local argument values are saved when it is built.
  The verifier follows the machine code for v0 closures and separately
  emitted `core::future::Ready<T>::poll` helpers in the caller. It checks
  that completed async blocks and `ready` futures are never polled again.
  A directly pinned `poll_fn` calls its closure on every poll.
  [Separate constructors](#checking-an-async-constructor) need explicit
  build facts. Escaping local futures, cancellation with destructors
  and custom wakers are unsupported.
- A local struct can implement `core::future::Future` with a concrete
  `type Output`. The method can use `Pin<&mut Self>` and `Poll<Self::Output>`
  or spell out the matching types, for example `Pin<&mut Once>` and
  `Poll<u32>`. Pin a direct constructor or an existing local, or consume
  one with `.await`.
  With a known layout, `Pin::new(&mut work)` borrows a local and
  `Pin::new(work)` takes an existing mutable reference. The caller sees
  writes through either pin, including on a poll returning `Pending`.
  Inside an async body, `(&mut work).await` and `Pin::new(&mut work).await`
  can borrow the same concrete future in successive awaits. For a mutable
  reference `p`, use `(&mut *p).await` or `Pin::new(&mut *p).await`.
  The explicit mutable borrow distinguishes these calls from a shared
  pin with a custom `IntoFuture` implementation. A local such as
  `let saved = Pin::new(&mut work);` keeps the borrow across other
  suspensions. Polling starts at `saved.await`, which consumes that pin.
  The verifier executes the method in the scope of its implementation.
  Each poll starts the method again with the same pinned fields, including
  after `Ready` if the caller polls again. The body can access `self.field`
  and update it through `mut self: Pin<&mut Self>`. Using `self.get_mut()`
  or `self.as_mut().get_mut()` needs a known record layout. The context
  stays opaque. For generic implementations, the verifier specializes
  each owner named with concrete primitive types and `usize` const
  arguments. For example, `pin!(Delay::<u32, 1> { value: x, tick: 0 })`
  and `Delay::<u16, 2> { value: y, tick: 0 }.await` can use the same
  implementation with different output types and suspension counts.
  Calls on a type parameter and futures with destructors are unsupported.
  If rustc emits a separate `poll` method, its symbol must name the
  owner and `core::future::future::Future`. A legacy symbol for a generic
  owner also needs the caller evidence described above. Checking that
  entry point requires a known owner layout and a supported native
  `Poll` return type. The verifier assumes two pointer arguments for the
  pinned receiver and the context. It checks the return value and changes
  to the receiver for every valid input state, including states the
  wrapper never reaches.
- Local closures can use their definition scope or capture scalar values
  with `move`. Mutations of captured state persist across direct calls.
  A closure passed through a macro's `expr` capture can be called
  directly, bound to a local or passed to a supported combinator.
  In `(move |v| x + v)(arg)`, the closure saves `x` before evaluating
  `arg`.
  An assignment can be the final expression of a block or closure.
  For example, `|n| total += n` updates `total` and returns `()`.
  Passing a named `move` closure by value to an iterator or `Option`
  method copies its current scalar state.
  Parameters can copy a borrowed scalar with a pattern such as `|&v|`
  or destructure a tuple of scalars and references with `|(i, &word)|`.
  The verifier evaluates all arguments before binding the fields.
  Explicit returns and `?` leave only that invocation. A closure can get
  its result type from the tail or the caller. When inference is
  insufficient, use an annotation such as `|| -> Option<u32> { Some(input?) }`.
  The verifier models lazy callbacks for `Option::map`,
  `and_then`, `or_else`, `unwrap_or_else`, `is_some_and` and `is_none_or`.
  `Option::and_then` also accepts a direct path to a non-generic function
  or method. The callback must accept the payload as its sole argument
  and return an `Option`. For example, if `q` has type `Option<&Queue>`,
  `q.and_then(Queue::peek)` calls `peek(&self)` once on `Some` and skips
  it on `None`.
  For `Result`, it handles `map`, `map_err`, `and_then`, `or_else`,
  `unwrap_or_else`, `is_ok_and` and `is_err_and`. Both types support
  `map_or` and `map_or_else`. The former evaluates its default before
  calling the mapping closure, even on success. The latter only invokes
  the default callback on failure. For scalar payloads, `Option::filter`
  and `Option::inspect` borrow the value only for `Some`. Likewise,
  `Result::inspect` runs only for `Ok` and `inspect_err` only for `Err`.
  Escaping closures and the layout of
  a closure environment remain unsupported.
- Literal types can come from later uses of a local or range variable.
  An annotation, parameter, return type or slice copy can also supply
  the element type of an array literal, including a borrowed literal
  such as `let words: &[u16] = &[1, 2];`.
  If inference fails, give a suffix or annotation such as `let mut n = 0u32;`.
  Operands and call arguments are evaluated left to right. Built-in
  assignments evaluate the right side before the destination. That is the
  only order the verifier runs a Rust function in: the other orders it
  tries for a C function are C's, where the standard leaves the order
  open. Nor does it take two stores of one expression to be apart, as it
  does where C makes them undefined on one object. In
  `*p = { *q += 1; 5 }` with two raw pointers, the binary must store
  through `q` first, also where `p == q`.
- A thin reference can supply a raw pointer to the same type, for
  example when a Rust wrapper returns `&FONT` as `*const Font` or
  passes `&mut width` to a C function expecting `*mut u16`.
  Thin raw pointers support casts, address comparisons, offsets, wrapping
  arithmetic and distances. A raw pointer cast can take its target from
  a return type, an annotation or a later use of a local. For example,
  `let q: *const u32 = p.cast();` preserves the address of `p` and
  gives `q` a four-byte stride. `map_addr` applies a closure once to the byte
  address, after evaluating the pointer. `align_offset` returns the number
  of elements to the next aligned address or `usize::MAX` if no such
  offset exists. The requested alignment must be a power of two on
  every path that reaches the call. Alignment alone does not establish
  that an address is valid to access. When rustc emits
  `core::ptr::align_offset::mod_inv` out of line, supply the linked
  image so the verifier can execute its instructions.
  The `core::ptr::addr_of!` and `addr_of_mut!` macros work like
  `&raw const` and `&raw mut` for scalar and fixed numeric array
  places. They evaluate the place without loading its value. Forming
  `&raw const *p` does not require `p` to be aligned or non-null.
  Projecting a field or array element still requires an in-bounds offset.
  Raw pointer reads and writes can also be unaligned.
  An aligned volatile `f32` read or write is a single four-byte event.
  The verifier checks the bits exactly, including NaN payloads. Volatile
  operations also support integers up to 64 bits. Volatile `f64` and
  128-bit integer accesses remain unsupported.
  Pointers to nonempty fixed arrays of integers and floats
  support casts and ordinary aligned reads and writes, including
  `p.cast::<[u8; 4]>().read()`. A borrow such as `&x.to_be()` saves
  the computed number in a temporary. Numeric constants that may be
  promoted to static storage remain unsupported here.
  Each access must satisfy the validity and alignment rules of
  the corresponding Rust operation. A raw
  dereference disables C type-based alias assumptions for the Rust code of
  the program (every Rust unit), including a Rust body followed from a C
  function. Rust borrows also disable them there. The C units keep the
  rule their own options give them
  (see [how it works](how-it-works.md#strict-aliasing)), and the run's
  `aliasing:` line names the units held to none. Raw pointers and shared references can access
  partially overlapping ranges. For example, `p.write(q.read())` with
  `u128` pointers copies the full value even when the two addresses
  differ by only eight bytes. Mutable slice parameters have the separate
  entry requirement described above.
- Operations resolved through `core::ptr`, `core::slice`, `core::mem` or
  their `std` re-exports assume those paths refer to the standard core
  library. A local declaration, import or dependency that shadows the
  root prevents this lookup. These operations include
  constructing slices from raw parts, copies, swaps and replacements.
  For `u128` and `i128`, raw pointer copies, `write_bytes`, `swap` and
  `replace` cover all 16 bytes per element. If two inputs to
  `ptr::swap` partly overlap, the overlapping bytes take their final
  values from the first input. The explicitly nonoverlapping operations
  require disjoint ranges. A compiler-generated call to a memory routine
  such as `__aeabi_memmove8` needs its implementation in the image.
  Size and alignment queries require known layouts. The verifier
  recognizes the unshadowed prelude names `size_of`, `align_of`,
  `size_of_val` and `align_of_val`, including the unit type `()` in
  type queries and explicit slice or `str` types in value queries.
  `core::mem::offset_of!` supports fields of `#[repr(C)]` and
  `#[repr(transparent)]` structs. Field paths may include nested
  named and tuple struct fields such as `header.1.word`.
  `core::mem::transmute` and `transmute_copy` can reinterpret equal-sized
  integers, floats and fixed numeric arrays. The destination type can
  come from the call, a type annotation or a return type. Both layouts
  must have no padding and accept every bit pattern. Pointers, booleans,
  characters and conversions that change the size remain unsupported.
- The verifier recognizes `AtomicBool` and integer atomics from
  `core::sync::atomic` through borrows and in statics initialized by
  `new`. An atomic static can change even without `static mut`.
  Integer atomics support 8-, 16- and
  32-bit loads, stores, swaps, strong `compare_exchange` and selected
  fetch operations, including `fetch_min` and `fetch_max`, with constant
  orderings. Compare-exchange checks the previous value on both outcomes,
  the success-only write and the barriers required by each ordering. The model also handles `fence` and `compiler_fence`. As for
  C atomic built-ins, the single-threaded check compares observable reads,
  writes and required memory barriers. A read-modify-write counts as a
  read and a write. This cannot establish indivisibility, race freedom
  or correctness under concurrent interference.
- Shared and mutable references, fixed scalar arrays and borrowed scalar
  slices support loads and stores. By default safe indexing requires a
  proof of the bounds check on every path. Array copies have independent storage.
  Subranges and `split_at` or `split_at_mut` retain the original storage.
  A range passed to `get` or `get_mut` yields an optional slice. For example,
  `let header = buf.get(..4)?;` returns `None` if fewer than four elements
  are available. An inclusive upper bound of `usize::MAX` also gives
  `None`. Each endpoint is evaluated once, in source order.
  `split_at_checked` and `split_at_mut_checked` return `None` for a
  midpoint past the end. On `str`, `split_at_checked` also checks the
  UTF-8 boundary. `split_first` and `split_last` pair a borrowed element
  with the rest of the slice. Use `first_chunk::<N>()`, `last_chunk::<N>()`
  or the corresponding `split_first_chunk` and `split_last_chunk` methods
  to borrow a fixed-size array. The mutable variants retain the same
  storage. A zero-length chunk succeeds even on an empty slice.
- For integer and floating-point elements, `as_chunks::<N>()` partitions
  a slice into a slice of complete arrays and a shorter remainder. For
  example, `let (pairs, tail) = a.as_chunks::<2>();` on five elements gives
  two pairs and a one-element tail. `as_rchunks::<N>()` puts the remainder
  first and keeps the complete arrays in their original order. Both
  support mutable views through `as_chunks_mut` and `as_rchunks_mut`.
  The verifier accepts widths from 1 through 16,384. A borrowed array
  slice such as `&[[u16; 3]]` can also be a parameter or a native Rust
  result. `as_flattened` and `as_flattened_mut` expose the individual
  elements of these arrays without copying them.
- `rotate_left(n)` and `rotate_right(n)` move whole elements in place.
  The count must be at most the slice length. Both zero and the length
  leave the slice unchanged, including for an empty slice. Other rotations
  can cover up to 1,024 bytes with a known length and count. For a
  variable length or count the verifier can explore up to 16 elements.
  Size-optimized builds can use a separate rotation helper with calls to
  `memcpy` and `memmove`. Supply the linked code for these calls.
  The helper is `core::slice::rotate::ptr_rotate` up to Rust 1.100. Rust
  1.101 splits it: `ptr_rotate_dispatch` chooses the algorithm and
  `ptr_rotate_memmove` moves the shorter side through a buffer, and
  either can stay out of line. cverif follows the instructions of all
  three for elements of a scalar type.
- On arrays and slices of numbers, booleans and characters, `fill_with`
  takes a local closure with no arguments. For example,
  `dst.fill_with(|| { n = n.wrapping_add(1); n })` writes successive
  values in order and leaves `n` unchanged for an empty slice. The
  receiver is evaluated once, before the closure captures its inputs.
  The verifier follows the loop even when rustc puts it in a separate
  helper. Long stateful fills may reach the loop bound. A repeated
  byte can also use a linked `memset` helper. This includes a literal
  such as `dst.fill_with(|| 0x5a)` and a captured byte that stays
  unchanged throughout the loop.
- Swaps and reversals need provable bounds and small lengths.
  If rustc emits a separate scalar slice method for `copy_within`,
  `swap_with_slice`, `copy_from_slice` or `clone_from_slice`, the verifier
  follows its machine code, including the range calculation for
  `copy_within`. Even a short copy can then require a linked `memmove`.
  For a short copy or rotation, the verifier can follow a local Arm
  wrapper into `compiler_builtins::mem::memcpy` or
  `compiler_builtins::mem::memmove`. It checks the actual instructions
  for the lengths used by the caller. A separate proof of the routine
  for all lengths can still reach a bound.
  Short copies are checked byte by byte. For longer or variable-length
  `copy_from_slice`, `clone_from_slice` and `copy_within` operations,
  the verifier can compare the source and destination addresses and byte
  count with a linked `memcpy` or `memmove` call, including the Arm runtime
  equivalents. The byte ranges must fit without wrapping and `memcpy`
  requires proof of non-overlap. Long fills and `write_bytes` can use
  `memset`, `__aeabi_memset` or `__aeabi_memclr` and their aligned variants.
  For `fill`, each byte of the element must be identical, including all
  16 bytes of a `u128`. Other fills still need a short bounded length.
  The helper's code must pass its contract for the caller to be proved.
  This includes unrolled Thumbv6-M and Thumbv7E-M `compiler_builtins` copies
  through a linked `__aeabi_memcpy` wrapper, even when rust-lld makes that
  wrapper local.
  Use the final ELF for a weak helper that the linker can still replace.
  An unresolved helper stays unsupported.
  Array and iterator methods tolerate unrelated local traits with known
  method names, including simple local supertraits. An attribute like
  `#[inline]` or a macro inside a method body leaves the declared method
  names intact. An unexpanded macro in place of a trait item can add
  methods and prevents this check. A competing name anywhere in a chain
  or a trait whose methods cannot be determined, including an unresolved
  import, can still make the call unsupported. Imports and incomplete trait
  declarations in other modules do not by themselves affect lookup.
  An unparsed trait whose scope is unknown still blocks the call.
- A directly constructed local guard of a known-layout struct can have
  a `Drop` implementation. For generic guards, every concrete layout in
  the crate must have a matching destructor. This includes guards with
  primitive type parameters or `usize` const parameters. Lifetime-only
  records such as `#[repr(C)] struct Guard<'a> { out: &'a mut u32, len: usize }`
  keep one type identity for `Guard<'_>` and `Guard<'a>`. A guard with
  unspecified field order needs [explicit build facts](#borrowed-struct-layouts)
  for both the destructor and a caller that constructs the guard.
  When rustc emits a separate destructor, the v0 symbol must identify
  the guard and the complete `core::ops::drop::Drop::drop` path.
  The verifier runs destructors in reverse binding order on scope exit,
  including early returns and loop exits. It saves the return value
  before running these destructors.
  The trait is written `Drop` or `core::ops::Drop`. A module can import
  the name from the library first, as in `pub use core::ops::Drop;`; an
  import of the name from anywhere else, or the trait under another
  name, prevents reading the crate. An impl is one of `Drop` by its
  `fn drop`: the name `Drop` among the bounds of another impl, as in
  `impl<T: Drop> Index<usize> for Probe<T>`, changes nothing, and a
  method written `fn r#drop` prevents reading the crate.
  A `Drop` implementation for a struct or an enum that the front end
  has no type for (one with a field of a type that is not read, such as
  a `Cell` or a record of another crate) is passed over, and the rest of
  the crate is read. Every function that could run that destructor
  holds, names or receives a value of the type, and is unsupported for
  it ("unsupported Rust type 'Counter'", "unsupported Rust callee
  'make'"). The type has to be declared once by the crate itself, under
  its own name and without parameters: an alias, an import or a name
  under a condition could stand for a type that is modelled, and the
  crate is then not read.
  A unit guard such as `struct Active;` with a destructor also stays
  unsupported. Its value occupies no storage, but a call to its destructor
  can still change program state. A guard declared inside a method with
  its own local `Drop` impl adds no method to the enclosing trait.
- A whole guard can move to another local binding, including on just
  one branch. A moved guard can be reinitialized. In `g = replacement;`,
  the replacement is evaluated before the old value is dropped. The
  new value keeps `g`'s original place in the destruction order. After
  a branch, a guard can be read only if it is live on every path that
  reaches the read. A loop can replace a live outer guard and move
  guards declared within the iteration. Moving an outer guard across
  a loop boundary and unwinding remain unsupported.
- A block can supply a guard to a binding, an assignment, a constructor,
  `drop` or `core::mem::forget`. For example, in
  `let out = { let g = first; let other = second; g };`, the result
  moves out before `other` is destroyed. The result now belongs to
  `out`. Conditional expressions can move a different guard out of
  each arm. In `let _ = { g };`, the block moves `g` and the statement
  drops the result. Loops and jumps inside these expressions remain
  unsupported.
- A direct `drop(g);` or `core::mem::drop(g);` statement consumes the
  guard and runs its cleanup immediately. `core::mem::forget(g);`
  consumes it without running cleanup. Both evaluate the argument once,
  including when it constructs a temporary guard. Passing a reference
  such as `drop(&g);` leaves the guard live. The corresponding `std`
  paths and import aliases also work. A local definition of `drop`
  takes precedence over the prelude.
- A struct with a known layout can own other guards, including via
  `repr(transparent)` wrappers. Its own `Drop` method runs first, then
  fields are destroyed recursively in declaration order. This also
  applies to structs without their own destructor. A whole field of
  a live local can be replaced. A discarded constructor such as
  `let _ = Guard { value, ptr };` is dropped at the end of the statement.
- Nonempty fixed arrays of guards or owning structs are destroyed in
  increasing index order. Each element finishes its own cleanup before
  the next one begins. Arrays can be local bindings or fields of
  another owner. A whole array can move, be replaced, or be consumed by
  `drop` or `core::mem::forget`. A constant index can select a live
  element for a borrow, field access or replacement. For example,
  `guards[1] = next;` drops the old element after evaluating `next`.
  Initialize each element explicitly. A repetition such as `[guard; 1]`
  works only for length one. Dynamic indices, slice views, partial
  construction and partial moves of these arrays remain unsupported.
- A local `Option<Guard>` can hold a known-layout guard or a struct
  that owns guards. Use `Some(g)`, `None` or an explicit constructor such
  as `Some::<Guard>(g)` or `Option::<Guard>::None`. The whole option
  can move to another local. At scope exit, on `drop` and on assignment,
  only a live `Some` runs the payload's cleanup. For example, `slot = None;`
  drops the old guard if present. The replacement is evaluated before
  cleanup. Passing the option to `core::mem::forget` suppresses cleanup.
  A live binding supports `is_some()` and `is_none()`. Its tag is private
  to the verifier. Borrowing the option and inspecting its layout
  remain unsupported.
- On a live local `Option<Guard>`, `slot.take()` moves out the old
  option and leaves `None`. The call `slot.replace(next)` moves `next`
  into the slot as `Some(next)` and returns the previous option.
  The argument can supply the guard type for `let mut slot = None;`.
  Both methods leave the slot live and transfer responsibility for
  the old guard to the result. Save that result in a local, assign it
  to another slot, pass it to `drop` or `core::mem::forget`, or discard
  it to run cleanup at the end of the statement. Bind the result to
  a local before testing its tag with `is_some()` or `is_none()`.
- A statement such as `if let Some(mut guard) = slot { ... }` moves
  the whole payload into the successful arm. Cleanup runs at the end
  of that arm unless the guard has moved again. With
  `let Some(guard) = slot else { return; };` the binding instead lives
  in the enclosing block. Both forms can extract the result of
  `slot.take()` or `slot.replace(next)` in one evaluation. The patterns
  `Some(_)` and `None` can test a local without moving its contents.
  `slot.unwrap()` consumes the option and requires proof that the tag
  is `Some` on every path reaching the call. A possible panic gives
  `UNSUPPORTED`. Borrowed patterns, partial payload moves and new guard
  bindings inside expressions remain unsupported.
- A statement `match slot { Some(guard) => drop(guard), None => () }`
  moves the guard only on the `Some` arm. A named catch-all such as
  `other => drop(other)` moves the whole option. The patterns `Some(_)`,
  `None` and `_` leave a local in place. With `match slot.take()` or
  `match { slot }`, the temporary option owns any guard left after
  the selected arm and drops it at the end of the match. Arms can
  also supply the function's return value in a final `match`. Where
  such a `match` is the last expression of its block and an arm leaves
  the guard in the temporary, Rust 2024 drops it before the variables
  of the block and earlier editions after them: the function is read
  with Rust 2024, and in another edition, or without one, only where no
  variable with a destructor is declared between the two places.
  Use exhaustive arms without `if` guards. Nested match expressions
  that bind owners remain unsupported.
- A semicolon after a block, an `if` with an `else`, or an `Option<Guard>`
  match can discard a guard or a whole option. In
  `{ let later = second; first };`, Rust moves `first` out of the
  block and drops `later` before `first`. With a semicolon on the
  final expression, `{ let later = second; first; };` drops `first`
  before `later`. A match arm also drops any unmoved pattern binding
  before the discarded result. In
  `match slot.take() { Some(_) => a, None => b };`, the selected
  result drops before the temporary option and any guard it still holds.
  Use a direct tail value in each block or arm. Spell an empty option
  as `Option::<Guard>::None` since these arms are checked independently.
  Loops and jumps within a block that moves out a guard remain unsupported.
- In `while let Some(guard) = slot.take() { ... }`, each test takes
  the current option and leaves the slot empty. A successful iteration
  owns its guard until the end of the body, including `break` and
  `continue`, unless it moves the guard elsewhere. For example,
  `slot = Some(guard);` returns it to the slot for the next iteration.
  Moving an outer option directly into a loop remains unsupported.
- Misaligned owner fields, guard payloads of user-defined enums,
  closure captures of guards, partial moves and passing owners by
  value across a function boundary remain unsupported.
  Even an unused closure can change when a guard is dropped. The check
  includes raw identifiers and conservatively refuses a macro that may
  hide a capture, including a format string in a move closure.
  An inner `move` closure or `async move` block can force the outer
  closure to take ownership too. The verifier conservatively rejects
  a possible guard or vector move even if the outer closure never runs.
  A cleanup can visit up to 128 owners across 32 levels of nesting.
  The array itself and each element count toward that limit.
- General generic instantiation, arbitrary enum layouts and procedural
  macros remain outside this subset.
  Unsupported bodies with known symbols get `UNSUPPORTED`. This includes
  native functions marked `#[target_feature]` when
  their mangled names match. When an item may change the interpretation of
  other items, for example by shadowing a primitive type, the whole file can
  be rejected. The CLI reports skipped files. When only Rust sources are
  supplied and there is neither a readable function nor static data
  to compare, the CLI exits with an input error. Unmatched code remains outside
  proved binary coverage. Check `-v` and both coverage figures, especially for
  a source tree with generated code or nested modules.
